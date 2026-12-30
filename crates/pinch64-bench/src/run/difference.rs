// SPDX-License-Identifier: GPL-3.0-or-later

//! Locate the first differing observation in sorted JSON Pointer order.
//! A missing member differs from null. JSON numeric types and the sign of
//! floating-point zero are significant, just as in serialized comparisons.

use serde_json::Value;
use std::{collections::BTreeSet, fmt::Write as _};

pub(super) fn describe(before: &Value, after: &Value) -> Option<String> {
    let mut pointer = String::new();
    let (left, right) = first(&mut pointer, Some(before), Some(after))?;
    Some(format!(
        " at JSON pointer {}: baseline {}; current {}",
        preview(Some(&Value::String(pointer)), 256),
        preview(left, 160),
        preview(right, 160)
    ))
}

type Observation<'a> = Option<&'a Value>;

fn first<'a>(
    path: &mut String,
    left: Observation<'a>,
    right: Observation<'a>,
) -> Option<(Observation<'a>, Observation<'a>)> {
    let parent = path.len();
    match (left, right) {
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            for key in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
                path.push('/');
                path.push_str(&key.replace('~', "~0").replace('/', "~1"));
                if let Some(difference) = first(path, a.get(key), b.get(key)) {
                    return Some(difference);
                }
                path.truncate(parent);
            }
            None
        }
        (Some(Value::Array(a)), Some(Value::Array(b))) => {
            for index in 0..a.len().max(b.len()) {
                write!(path, "/{index}").unwrap();
                if let Some(difference) = first(path, a.get(index), b.get(index)) {
                    return Some(difference);
                }
                path.truncate(parent);
            }
            None
        }
        (Some(Value::Number(a)), Some(Value::Number(b))) if a.is_f64() && b.is_f64() => {
            (a.as_f64()?.to_bits() != b.as_f64()?.to_bits()).then_some((left, right))
        }
        _ => (left != right).then_some((left, right)),
    }
}

fn preview(value: Observation<'_>, limit: usize) -> String {
    let mut text = String::new();
    match value {
        None => return "<missing>".into(),
        Some(Value::Object(object)) => return format!("<{} object members>", object.len()),
        Some(Value::Array(array)) => return format!("<{} array entries>", array.len()),
        Some(Value::String(string)) => {
            let prefix: String = string.chars().take(limit).collect();
            for unit in serde_json::to_string(&prefix).unwrap().encode_utf16() {
                if (32..127).contains(&unit) {
                    text.push(unit as u8 as char);
                } else {
                    write!(text, "\\u{unit:04x}").unwrap();
                }
            }
        }
        Some(scalar) => return scalar.to_string(),
    }
    if text.len() > limit {
        text.truncate(limit);
        text.push_str("... (truncated)");
    }
    text
}
