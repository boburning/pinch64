// SPDX-License-Identifier: GPL-3.0-or-later

//! Readers and writers for private artifacts. Diagnostics identify a role
//! without printing a file name, guest data, checksum or parser excerpt.

pub mod cartridge;
pub mod process;
pub mod timing;

use anyhow::{Result, anyhow, ensure};
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

pub fn digest(bytes: &[u8]) -> String {
    hash_hex(Sha256::digest(bytes))
}

/// SHA-256 of one input without retaining its full contents in memory.
pub fn digest_reader(mut source: impl Read) -> std::io::Result<String> {
    let mut sum = Sha256::new();
    let mut bytes = [0; 64 * 1024];
    loop {
        let n = source.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        sum.update(&bytes[..n]);
    }
    Ok(hash_hex(sum.finalize()))
}

pub fn hash_hex(hash: impl IntoIterator<Item = u8>) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for b in hash {
        write!(hex, "{b:02x}").unwrap();
    }
    hex
}

pub fn is_sha(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.len() == 64 && lower_hex(s))
}

pub fn lower_hex(s: &str) -> bool {
    s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// Create one new directory. Limit access at creation on Unix. On
/// Windows the surrounding directory supplies the inherited ACL.
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    std::fs::create_dir(path)
}

/// Temporary working directory for private replays and survey outputs.
/// Set the mode at creation. Windows inherits the parent directory's ACL.
pub fn private_tempdir() -> std::io::Result<tempfile::TempDir> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
    }
    #[cfg(not(unix))]
    tempfile::tempdir()
}

/// A checkpoint cache may already exist, but must be a directory itself.
/// Callers with stronger ownership requirements verify them separately.
pub fn cache_directory(path: &Path) -> Result<()> {
    match create_private_dir(path) {
        Ok(()) => Ok(()),
        Err(error)
            if error.kind() == std::io::ErrorKind::AlreadyExists
                && path
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_dir()) =>
        {
            Ok(())
        }
        Err(_) => Err(anyhow!("could not create the private directory")),
    }
}

/// Read at most `limit` bytes even if the input grows while being read.
pub fn read_input(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let info = path
        .metadata()
        .ok()
        .filter(std::fs::Metadata::is_file)
        .ok_or_else(|| anyhow!("expected a regular file"))?;
    ensure!(info.len() <= limit as u64, "larger than {limit} bytes");
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| {
            file.take((limit as u64).saturating_add(1))
                .read_to_end(&mut bytes)
        })
        .map_err(|_| anyhow!("could not read the file"))?;
    ensure!(bytes.len() <= limit, "larger than {limit} bytes");
    Ok(bytes)
}

/// Publish completed bytes in their destination directory. A racing writer,
/// existing path or dangling symlink must never be replaced.
pub fn write_new(path: &Path, data: &[u8], role: &str) -> Result<()> {
    write_new_checked(path, data, role, || Ok(()))
}

/// Allow a cancellation check after staging and immediately before the
/// no-clobber publication. Failure discards only the temporary file.
pub fn write_new_checked(
    path: &Path,
    data: &[u8],
    role: &str,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let create = || anyhow!("could not create the {role}");
    let mut out =
        tempfile::NamedTempFile::new_in(path.parent().ok_or_else(create)?).map_err(|_| create())?;
    out.write_all(data)
        .and_then(|()| out.flush())
        .map_err(|_| anyhow!("could not write the {role}"))?;
    before_commit()?;
    out.persist_noclobber(path).map_err(|_| create())?;
    Ok(())
}

/// JSON objects cannot have competing definitions, at any depth. Serde's
/// normal Value visitor would take the last one, including in an evidence
/// field that the report's producer and consumer could then read differently.
pub fn parse_json(bytes: &[u8]) -> Result<Value> {
    let Unique(value) = serde_json::from_slice(bytes).map_err(json_error)?;
    check_integers(bytes)?;
    Ok(value)
}

/// Parse a sequence of complete JSON documents, e.g. a paginated CLI stream.
/// The caller owns the expected page shape and minimum document count.
pub fn parse_json_stream(bytes: &[u8]) -> Result<Vec<Value>> {
    let values = serde_json::Deserializer::from_slice(bytes)
        .into_iter::<Unique>()
        .map(|doc| doc.map(|Unique(value)| value).map_err(json_error))
        .collect::<Result<_>>()?;
    check_integers(bytes)?;
    Ok(values)
}

// Serde JSON falls back to f64 on integer overflow. Two different guest
// observations can then compare equal. Check only the integral literals in
// the already validated source. Leave decimal and exponent forms to serde.
fn check_integers(bytes: &[u8]) -> Result<()> {
    let mut quoted = false;
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        let start = i;
        i += 1;
        match byte {
            b'"' => quoted = !quoted,
            b'\\' if quoted => i += 1,
            b'-' | b'0'..=b'9' if !quoted => {
                while matches!(
                    bytes.get(i),
                    Some(b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')
                ) {
                    i += 1;
                }
                let literal = &bytes[start..i];
                if literal.len() >= 19 && !literal.iter().any(|c| matches!(c, b'.' | b'e' | b'E')) {
                    let number = std::str::from_utf8(literal)?.parse::<i128>().ok();
                    ensure!(
                        number.is_some_and(
                            |n| (i128::from(i64::MIN)..=i128::from(u64::MAX)).contains(&n)
                        ),
                        "JSON integer outside the supported 64-bit range"
                    );
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn json_error(error: serde_json::Error) -> anyhow::Error {
    if error.classify() == serde_json::error::Category::Data
        && error.to_string().starts_with("duplicate member")
    {
        anyhow!("a member is given twice")
    } else {
        anyhow!("not one valid JSON document in UTF-8")
    }
}

struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(UniqueVisitor).map(Self)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JSON")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut entries: M) -> Result<Value, M::Error> {
        let mut map = Map::new();
        while let Some(key) = entries.next_key::<String>()? {
            if map.contains_key(&key) {
                return Err(M::Error::custom("duplicate member"));
            }
            map.insert(key, entries.next_value::<Unique>()?.0);
        }
        Ok(Value::Object(map))
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut rows: S) -> Result<Value, S::Error> {
        let mut items = Vec::new();
        while let Some(Unique(value)) = rows.next_element()? {
            items.push(value);
        }
        Ok(Value::Array(items))
    }
    fn visit_str<E>(self, s: &str) -> Result<Value, E> {
        Ok(s.into())
    }
    fn visit_string<E>(self, s: String) -> Result<Value, E> {
        Ok(s.into())
    }
    fn visit_i64<E>(self, n: i64) -> Result<Value, E> {
        Ok(n.into())
    }
    fn visit_u64<E>(self, n: u64) -> Result<Value, E> {
        Ok(n.into())
    }
    fn visit_f64<E>(self, n: f64) -> Result<Value, E> {
        Ok(n.into())
    }
    fn visit_bool<E>(self, b: bool) -> Result<Value, E> {
        Ok(b.into())
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

pub fn fields(value: &Value, keys: &[&str], what: &str) -> Result<()> {
    ensure!(
        value.as_object().is_some_and(
            |map| map.len() == keys.len() && keys.iter().all(|key| map.contains_key(*key))
        ),
        "invalid {what} fields"
    );
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "../../pinch64-core/tests/support/reader_cases.rs"]
mod reader_cases;
