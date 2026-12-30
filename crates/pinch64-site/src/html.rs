// SPDX-License-Identifier: GPL-3.0-or-later

//! Templates and static fragments are trusted. Escape every input at its
//! insertion site, including attribute values and serialized lookup data.

use anyhow::{Result, ensure};
use regex::Regex;
use std::collections::BTreeSet;

pub fn escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn link(url: &str, label: &str, class: &str) -> String {
    let class = if class.is_empty() {
        String::new()
    } else {
        format!(r#" class="{}""#, escape(class))
    };
    format!(r#"<a href="{}"{class}>{}</a>"#, escape(url), escape(label))
}

pub fn count(number: impl ToString) -> String {
    let text = number.to_string();
    let mut out = String::new();
    for (index, ch) in text.char_indices() {
        if index > 0 && (text.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn plural(total: usize, one: &str, many: &str) -> String {
    format!("{total} {}", if total == 1 { one } else { many })
}

pub fn series(values: &[String]) -> String {
    match values.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// Interpolate once only. Evidence containing token-like text stays literal.
pub fn template(template: &str, fields: &[(&str, &str)]) -> Result<String> {
    let tokens = Regex::new("@@[A-Z_]+@@")?;
    let mut remaining = fields
        .iter()
        .map(|(name, _)| *name)
        .collect::<BTreeSet<_>>();
    let mut result = String::new();
    let mut start = 0;
    for token in tokens.find_iter(template) {
        let key = token.as_str();
        let Some((_, value)) = fields.iter().find(|(k, _)| *k == key) else {
            anyhow::bail!("unknown site template token: {key}");
        };
        result.push_str(&template[start..token.start()]);
        result.push_str(value);
        start = token.end();
        remaining.remove(key);
    }
    ensure!(
        remaining.is_empty(),
        "site template is missing {remaining:?}"
    );
    result.push_str(&template[start..]);
    Ok(result)
}
