// SPDX-License-Identifier: GPL-3.0-or-later

//! Case manifest format `pinch64-case` version 1. See `cases/README.md`.

use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const CASE_FORMAT: &str = "pinch64-case";
pub const CASE_VERSION: u64 = 1;

/// Host read bounds of this command, not limits of the case format. Inputs are
/// rejected before decoding or hashing when they exceed them. The guest loader
/// separately rejects a program that does not fit its environment.
pub const MANIFEST_READ_LIMIT: u64 = 1 << 20;
pub const PROGRAM_READ_LIMIT: u64 = 1 << 20;

/// A validated case ready to run. Paths are resolved against the manifest.
#[derive(Debug)]
pub struct Case {
    pub id: String,
    pub expectation_basis: ExpectationBasis,
    pub program_path: PathBuf,
    pub program_sha256: String,
    pub environment: Environment,
    pub load_physical: u32,
    pub entry_pc: u64,
    pub backend: String,
    pub capabilities: Vec<String>,
    pub stop_at_pc: u64,
    pub instruction_budget: u64,
    pub expected: Expected,
}

#[derive(Debug, Default)]
pub struct Expected {
    pub retired: Option<u64>,
    pub registers: Vec<(u8, u64)>,
    pub memory: Vec<(u32, Vec<u8>)>,
}

impl Expected {
    pub fn count(&self) -> usize {
        usize::from(self.retired.is_some()) + self.registers.len() + self.memory.len()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(try_from = "String")]
pub enum ExpectationBasis {
    HardwareMeasured,
    DocumentationDerived,
    IndependentlyCrossChecked,
    Inferred,
    RegressionOnly,
}

impl ExpectationBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HardwareMeasured => "hardware-measured",
            Self::DocumentationDerived => "documentation-derived",
            Self::IndependentlyCrossChecked => "independently-cross-checked",
            Self::Inferred => "inferred",
            Self::RegressionOnly => "regression-only",
        }
    }
}

impl TryFrom<String> for ExpectationBasis {
    type Error = String;
    fn try_from(name: String) -> Result<Self, String> {
        named(
            &name,
            [
                Self::HardwareMeasured,
                Self::DocumentationDerived,
                Self::IndependentlyCrossChecked,
                Self::Inferred,
                Self::RegressionOnly,
            ],
            Self::as_str,
            "expectation basis",
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(try_from = "String")]
pub enum Environment {
    /// `Machine::load_test_program`: direct load, not cartridge boot.
    M0DirectTestLoad,
    M1DirectTestLoad,
}

impl Environment {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::M0DirectTestLoad => "m0-direct-test-load",
            Self::M1DirectTestLoad => "m1-direct-test-load",
        }
    }
}

impl TryFrom<String> for Environment {
    type Error = String;
    fn try_from(name: String) -> Result<Self, String> {
        named(
            &name,
            [Self::M0DirectTestLoad, Self::M1DirectTestLoad],
            Self::as_str,
            "environment",
        )
    }
}

/// Enumerations are JSON strings only. Serde's default enum form would also
/// accept a single-member object such as `{"exact": null}`.
fn named<T: Copy, const N: usize>(
    name: &str,
    variants: [T; N],
    as_str: fn(T) -> &'static str,
    what: &str,
) -> Result<T, String> {
    variants
        .into_iter()
        .find(|&variant| as_str(variant) == name)
        .ok_or_else(|| format!("unknown {what} {name:?}"))
}

/// A present optional count must be a number; `null` is not an absent field.
fn present_u64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    u64::deserialize(deserializer).map(Some)
}

/// Why a manifest could not become a runnable case. Always an `error` outcome.
#[derive(Debug)]
pub struct CaseError(pub String);

impl fmt::Display for CaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn invalid(message: impl Into<String>) -> CaseError {
    CaseError(message.into())
}

// Version 1 rejects unknown fields: it declares no ignorable extensions.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestV1 {
    #[allow(dead_code)]
    format: String,
    #[allow(dead_code)]
    version: u64,
    id: String,
    #[allow(dead_code)]
    description: String,
    origin: Origin,
    content: Content,
    initial_state: InitialState,
    requires: Requires,
    completion: Completion,
    expected: ExpectedV1,
    comparison: Comparison,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Origin {
    #[allow(dead_code)]
    source: String,
    #[allow(dead_code)]
    license: String,
    #[allow(dead_code)]
    provenance: String,
    expectation_basis: ExpectationBasis,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Content {
    program: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InitialState {
    environment: Environment,
    load_physical: Hex<u32>,
    entry_pc: Hex<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Requires {
    backend: String,
    capabilities: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    stop_at_pc: Hex<u64>,
    instruction_budget: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedV1 {
    #[serde(default, deserialize_with = "present_u64")]
    retired: Option<u64>,
    #[serde(default)]
    registers: Vec<RegisterV1>,
    #[serde(default)]
    memory: Vec<MemoryV1>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterV1 {
    gpr: u8,
    value: Hex<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MemoryV1 {
    physical: Hex<u32>,
    bytes: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(try_from = "String")]
enum Comparison {
    /// Every declared observation must equal its expectation exactly.
    Exact,
}

impl TryFrom<String> for Comparison {
    type Error = String;
    fn try_from(name: String) -> Result<Self, String> {
        named(&name, [Self::Exact], |_| "exact", "comparison policy")
    }
}

/// A `0x`-prefixed hexadecimal string. JSON numbers cannot carry all 64-bit values.
struct Hex<T>(T);

impl<'de> Deserialize<'de> for Hex<u64> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse_hex(&text, 16).map(Hex).ok_or_else(|| {
            de::Error::custom(format!("expected 0x-prefixed 64-bit hex, got {text:?}"))
        })
    }
}

impl<'de> Deserialize<'de> for Hex<u32> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse_hex(&text, 8)
            .and_then(|value| u32::try_from(value).ok())
            .map(Hex)
            .ok_or_else(|| {
                de::Error::custom(format!("expected 0x-prefixed 32-bit hex, got {text:?}"))
            })
    }
}

/// `0x` followed by hexadecimal digits; a `_` may only separate two digits.
fn parse_hex(text: &str, max_digits: usize) -> Option<u64> {
    let body = text.strip_prefix("0x")?;
    if body.split('_').any(str::is_empty) {
        return None;
    }
    let digits = body.replace('_', "");
    if digits.is_empty()
        || digits.len() > max_digits
        || !digits.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    u64::from_str_radix(&digits, 16).ok()
}

/// Hex byte pairs, optionally separated by spaces, in ascending address order.
fn parse_bytes(text: &str) -> Option<Vec<u8>> {
    if text
        .split_whitespace()
        .any(|token| token.len() % 2 != 0 || !token.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    let digits: String = text.split_whitespace().collect();
    if digits.is_empty() {
        return None;
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Read and validate a manifest. Format identity and version are checked before
/// the version-specific fields, so a newer manifest is reported as such.
pub fn load(manifest: &Path) -> Result<Case, CaseError> {
    let bytes = read_bounded(manifest, MANIFEST_READ_LIMIT, "manifest")?;
    let StrictValue(value) = serde_json::from_slice(&bytes)
        .map_err(|error| invalid(format!("malformed manifest JSON: {error}")))?;
    match value.get("format").and_then(|f| f.as_str()) {
        Some(CASE_FORMAT) => {}
        Some(other) => {
            return Err(invalid(format!(
                "unknown case format {other:?}; expected {CASE_FORMAT:?}"
            )));
        }
        None => return Err(invalid("manifest has no string \"format\" field")),
    }
    match value.get("version").and_then(|v| v.as_u64()) {
        Some(CASE_VERSION) => {}
        Some(other) => {
            return Err(invalid(format!(
                "unsupported {CASE_FORMAT} version {other}; this build reads version {CASE_VERSION}"
            )));
        }
        None => return Err(invalid("manifest has no integer \"version\" field")),
    }
    require_v1_objects(&value)?;
    let parsed: ManifestV1 = serde_json::from_value(value)
        .map_err(|error| invalid(format!("invalid {CASE_FORMAT} v1 manifest: {error}")))?;
    validate(manifest, parsed)
}

/// Read a whole input only if it fits the host bound; one byte over is an error.
pub fn read_bounded(path: &Path, limit: u64, what: &str) -> Result<Vec<u8>, CaseError> {
    let file = std::fs::File::open(path)
        .map_err(|error| invalid(format!("cannot read {what} {}: {error}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| invalid(format!("cannot read {what} {}: {error}", path.display())))?;
    if bytes.len() as u64 > limit {
        return Err(invalid(format!(
            "{what} {} exceeds this command's {limit}-byte read limit",
            path.display()
        )));
    }
    Ok(bytes)
}

/// Version 1 declares every structure as a JSON object. Serde would also accept
/// an array in field order, which the format does not permit.
fn require_v1_objects(root: &Value) -> Result<(), CaseError> {
    fn object<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>, CaseError> {
        value
            .as_object()
            .ok_or_else(|| invalid(format!("{path} must be a JSON object")))
    }
    let root = object(root, "the manifest")?;
    for key in [
        "origin",
        "content",
        "initial_state",
        "requires",
        "completion",
        "expected",
    ] {
        if let Some(value) = root.get(key) {
            object(value, key)?;
        }
    }
    if let Some(expected) = root.get("expected").and_then(Value::as_object) {
        for list in ["registers", "memory"] {
            if let Some(entries) = expected.get(list).and_then(Value::as_array) {
                for (index, entry) in entries.iter().enumerate() {
                    object(entry, &format!("expected.{list}[{index}]"))?;
                }
            }
        }
    }
    Ok(())
}

/// A JSON value that rejects duplicate object members at any depth. A later
/// duplicate must not silently replace a declaration that a reader may have seen.
struct StrictValue(Value);

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictVisitor).map(StrictValue)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }
    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }
    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }
    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number))
    }
    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_owned()))
    }
    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(StrictValue(value)) = seq.next_element()? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut members = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let StrictValue(value) = map.next_value()?;
            if members.contains_key(&key) {
                return Err(de::Error::custom(format!("duplicate member {key:?}")));
            }
            members.insert(key, value);
        }
        Ok(Value::Object(members))
    }
}

fn validate(manifest: &Path, m: ManifestV1) -> Result<Case, CaseError> {
    if m.id.is_empty() {
        return Err(invalid("case id is empty"));
    }
    let relative = Path::new(&m.content.program);
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(invalid(
            "content.program must be a relative path inside the manifest directory",
        ));
    }
    let digest = m.content.sha256.to_ascii_lowercase();
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("content.sha256 must be 64 hex digits"));
    }

    let mut expected = Expected {
        retired: m.expected.retired,
        ..Expected::default()
    };
    for register in m.expected.registers {
        if register.gpr > 31 {
            return Err(invalid(format!(
                "GPR index {} is outside r0-r31",
                register.gpr
            )));
        }
        if expected
            .registers
            .iter()
            .any(|(gpr, _)| *gpr == register.gpr)
        {
            return Err(invalid(format!("GPR r{} is listed twice", register.gpr)));
        }
        expected.registers.push((register.gpr, register.value.0));
    }
    for memory in m.expected.memory {
        let bytes = parse_bytes(&memory.bytes).ok_or_else(|| {
            invalid(format!(
                "memory bytes at 0x{:08X} must be hex byte pairs",
                memory.physical.0
            ))
        })?;
        expected.memory.push((memory.physical.0, bytes));
    }
    if expected.count() == 0 {
        return Err(invalid(
            "no expected observations: an empty comparison set cannot pass",
        ));
    }
    let Comparison::Exact = m.comparison;

    let directory = manifest.parent().unwrap_or(Path::new(""));
    Ok(Case {
        id: m.id,
        expectation_basis: m.origin.expectation_basis,
        program_path: directory.join(relative),
        program_sha256: digest,
        environment: m.initial_state.environment,
        load_physical: m.initial_state.load_physical.0,
        entry_pc: m.initial_state.entry_pc.0,
        backend: m.requires.backend,
        capabilities: m.requires.capabilities,
        stop_at_pc: m.completion.stop_at_pc.0,
        instruction_budget: m.completion.instruction_budget,
        expected,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_within_declared_width() {
        assert_eq!(
            parse_hex("0xFFFFFFFFA0001000", 16),
            Some(0xffff_ffff_a000_1000)
        );
        assert_eq!(
            parse_hex("0xffff_ffff_a000_1000", 16),
            Some(0xffff_ffff_a000_1000)
        );
        assert_eq!(parse_hex("0x1_0000_0000_0000_0000", 16), None);
        assert_eq!(parse_hex("FFFF", 16), None);
        assert_eq!(parse_hex("0x", 16), None);
        assert_eq!(parse_hex("0x1g", 16), None);
        assert_eq!(parse_hex("0x+37", 16), None);
        assert_eq!(parse_hex("0x_", 16), None);
        assert_eq!(parse_hex("0x_37", 16), None);
        assert_eq!(parse_hex("0x37_", 16), None);
        assert_eq!(parse_hex("0x3__7", 16), None);
        assert_eq!(parse_hex("0x3_7", 16), Some(0x37));
    }

    #[test]
    fn parses_ordered_bytes() {
        assert_eq!(
            parse_bytes("11 AA 33 44"),
            Some(vec![0x11, 0xaa, 0x33, 0x44])
        );
        assert_eq!(parse_bytes("0000600d"), Some(vec![0, 0, 0x60, 0x0d]));
        assert_eq!(parse_bytes("1 2"), None);
        assert_eq!(parse_bytes("123"), None);
        assert_eq!(parse_bytes(""), None);
        assert_eq!(parse_bytes("zz"), None);
        assert_eq!(parse_bytes("+0"), None);
    }
}
