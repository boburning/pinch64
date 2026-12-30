// SPDX-License-Identifier: GPL-3.0-or-later

//! Input rules shared by reviewed records and the release snapshot. Retain
//! unknown fields in the reviewed inventory for compatibility fingerprints.

use anyhow::{Context, Result, ensure};
use icu_normalizer::{DecomposingNormalizer, properties::CanonicalCombiningClassMap};
use pinch64_artifacts::{lower_hex, parse_json};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;
use std::{fs, path::Path};
use time::{
    Date, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339,
    macros::format_description,
};
use unicase::UniCase;
use url::Url;

pub const REPO: &str = "https://github.com/boburning/pinch64";

pub fn read_json(path: &Path) -> Result<Value> {
    parse_json(&fs::read(path)?).with_context(|| format!("Invalid JSON in {}", path.display()))
}

pub fn sequence<'a>(value: &'a Value, field: &str) -> Result<&'a [Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .with_context(|| format!("{field} must be an array"))
}

pub fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("{field} must be a nonempty string"))
}

pub fn member<'a>(record: &'a Value, key: &str) -> Result<&'a Value> {
    record.get(key).with_context(|| format!("{key} is missing"))
}

/// Convenient reads for optional fields after type and presence checks.
pub trait Fields {
    fn s(&self, key: &str) -> &str;
    fn list(&self, key: &str) -> &[Value];
    fn has(&self, key: &str) -> bool;
}
impl Fields for Value {
    fn s(&self, key: &str) -> &str {
        self[key].as_str().unwrap_or_default()
    }
    fn list(&self, key: &str) -> &[Value] {
        self[key].as_array().map_or(&[], Vec::as_slice)
    }
    fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
}

pub fn commit(value: &str) -> bool {
    value.len() == 40 && lower_hex(value)
}

pub fn https_url<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    let raw = text(value, field)?;
    ensure!(
        !raw.chars()
            .any(|c| c.is_whitespace() || c.is_ascii_control() || c == '\\'),
        "{field} must be an HTTPS URL without whitespace or backslashes"
    );
    let url = Url::parse(raw).with_context(|| format!("invalid URL in {field}"))?;
    // The browser URL parser normalizes malformed separators and empty
    // credentials. Refuse those spellings in the reviewed source as well.
    ensure!(
        raw.split_once("://")
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("https"))
            .and_then(|(_, body)| body.split(['/', '?', '#']).next())
            .is_some_and(|host| !host.is_empty() && !host.contains('@'))
            && url.scheme() == "https"
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none(),
        "{field} must be an HTTPS URL without credentials"
    );
    Ok(raw)
}

pub fn timestamp(value: &str) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(value, &Rfc3339)
        .ok()
        .and_then(|v| v.checked_to_offset(UtcOffset::UTC))
        .filter(|v| v.year() > 0)
        .context("expected an ISO timestamp with a timezone")
}

/// A date-only check does not establish a time of day.
#[derive(Clone, Copy)]
pub enum Tested {
    Day(Date),
    Time(OffsetDateTime),
}
impl Tested {
    pub fn parse(value: &str) -> Result<Self> {
        if value.len() == 10 {
            let date = Date::parse(value, format_description!("[year]-[month]-[day]"))?;
            ensure!(date.year() > 0, "invalid test date");
            Ok(Self::Day(date))
        } else {
            Ok(Self::Time(timestamp(value)?))
        }
    }
    pub fn date(self) -> Date {
        match self {
            Self::Day(day) => day,
            Self::Time(time) => time.date(),
        }
    }
    pub fn before(self, other: Self) -> bool {
        match (self, other) {
            (Self::Time(a), Self::Time(b)) => a < b,
            _ => self.date() < other.date(),
        }
    }
}

/// Every observation's date has been parsed while validating its source.
pub fn tested(item: &Value) -> Option<Tested> {
    item["tested_at"]
        .as_str()
        .map(|s| Tested::parse(s).expect("validated test date"))
}

pub fn fold(value: &str) -> String {
    let combining = CanonicalCombiningClassMap::new();
    let plain: String = DecomposingNormalizer::new_nfkd()
        .normalize_iter(value.chars().filter(|c| !matches!(c, '’' | '\'')))
        .filter(|c| combining.get_u8(*c) == 0)
        .collect();
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").unwrap());
    WORD.find_iter(&UniCase::new(plain).to_folded_case())
        .map(|word| word.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn slug(value: &str) -> String {
    let name = fold(value).replace(' ', "-");
    if name.is_empty() {
        "title".to_owned()
    } else {
        name
    }
}

pub fn record_id(revision: &Value) -> String {
    let version = revision.s("revision");
    let hash = revision.s("sha256").get(..8).unwrap_or("");
    let r = if version.is_empty() { "" } else { "r" };
    format!(
        "record-{}",
        slug(&format!(
            "{} {} {r}{version} {hash}",
            revision.s("title"),
            revision.s("region")
        ))
    )
}
