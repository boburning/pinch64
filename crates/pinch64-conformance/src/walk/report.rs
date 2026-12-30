// SPDX-License-Identifier: GPL-3.0-or-later

//! A missing summary alone is insufficient to identify a blocked guest test.
//! Check the production v2 report, result status and exact ROM first.

use super::{publish, summary::MARKER};
use anyhow::{Context, Result, bail, ensure};
use pinch64_artifacts::parse_json;
use serde_json::Value;
use std::{path::Path, process::Output};

fn tail(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(2048)..])
}

fn guest_halt(kind: &str) -> bool {
    matches!(
        kind,
        "unsupported_instruction"
            | "rsp_unsupported_instruction"
            | "unsupported_address"
            | "address_error"
            | "tlb_shutdown"
    ) || kind
        .strip_prefix("stalled_")
        .and_then(|s| s.strip_suffix("_delivered"))
        .is_some_and(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        })
}

fn validate(report: &Value, budget: u64, found: bool) -> Result<()> {
    ensure!(
        report["format"] == "pinch64-cartridge-run"
            && report["version"] == 2
            && report["requested_fields"] == budget,
        "unexpected report format or field budget"
    );
    let fields = report["fields"].as_array().context("invalid fields")?;
    ensure!(
        (1..=budget).contains(&(fields.len() as u64)),
        "invalid request count"
    );
    let halt = report.get("halt").context("missing halt")?;
    for (index, field) in fields.iter().enumerate() {
        let halted = index + 1 == fields.len() && !halt.is_null();
        ensure!(
            field["index"] == index + 1
                && match field["outcome"].as_str() {
                    Some("halted") => halted,
                    Some("field" | "no_field") => !halted,
                    _ => false,
                },
            "inconsistent field sequence or halt"
        );
    }
    if halt.is_null() {
        ensure!(
            found || fields.len() as u64 == budget,
            "stopped before the guest field budget without a halt"
        );
        return Ok(());
    }
    let kind = halt["kind"].as_str().context("invalid halt")?;
    ensure!(
        !matches!(kind, "render" | "other"),
        "host execution failed: {halt}"
    );
    ensure!(guest_halt(kind), "unexpected halt: {halt}");
    ensure!(
        halt["pc"]
            .as_str()
            .and_then(|pc| pc.strip_prefix("0x"))
            .is_some_and(|pc| pc.len() == 16 && pc.bytes().all(|c| c.is_ascii_hexdigit()))
            && matches!(halt.get("detail"), Some(Value::Null | Value::String(_)))
            && halt["ticks"].is_u64()
            && halt["ticks"] == fields.last().unwrap()["ticks"],
        "invalid halt details"
    );
    Ok(())
}

pub fn inspect(data: &Output, budget: u64, text: &Path, cartridge: &str) -> Result<Value> {
    let report = parse_json(&data.stdout).with_context(|| {
        format!(
            "invalid Pinch64 report ({}): {}\n{}",
            data.status,
            tail(&data.stdout),
            tail(&data.stderr)
        )
    })?;
    let viewer = &report["is_viewer"];
    let Some(output) = viewer["output"].as_str() else {
        bail!(
            "invalid Pinch64 report ({}): missing IS-Viewer output\n{}\n{}",
            data.status,
            tail(&data.stdout),
            tail(&data.stderr)
        );
    };
    let found = viewer["output_found"]
        .as_bool()
        .context("invalid IS-Viewer completion flag")?;
    let dropped = viewer["dropped"]
        .as_u64()
        .context("invalid IS-Viewer drop count")?;
    // Even failed guest attempts retain the readable text for diagnosis.
    publish(text, output.as_bytes())?;
    ensure!(dropped == 0, "the IS-Viewer dropped {dropped} bytes");
    ensure!(
        data.status.code() == Some(i32::from(!found)),
        "unexpected Pinch64 exit {}: {}",
        data.status,
        tail(&data.stderr)
    );
    ensure!(
        found == output.contains(MARKER),
        "inconsistent summary marker"
    );
    ensure!(
        report["cartridge_sha256"] == cartridge,
        "the report describes a different ROM image"
    );
    validate(&report, budget, found).context("invalid Pinch64 report")?;
    Ok(report)
}

pub fn reason(report: &Value, budget: u64) -> String {
    let halt = &report["halt"];
    if halt.is_null() {
        return format!("no summary within {budget} field requests");
    }
    let detail = halt["detail"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| format!(": {s}"))
        .unwrap_or_default();
    format!(
        "{}{detail} (PC {})",
        halt["kind"].as_str().unwrap(),
        halt["pc"].as_str().unwrap()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn host_failures_and_malformed_guest_evidence_do_not_qualify() -> Result<()> {
        let mut sample = json!({"format":"pinch64-cartridge-run", "version":2,
            "requested_fields":2,"fields":[{"index":1,"outcome":"no_field","ticks":10},{"index":2,"outcome":"field","ticks":20}],
            "halt":null});
        validate(&sample, 2, false)?;
        assert_eq!(reason(&sample, 2), "no summary within 2 field requests");
        assert!(validate(&sample, 3, false).is_err());
        let mut early = sample.clone();
        early["fields"].as_array_mut().unwrap().pop();
        assert!(validate(&early, 2, false).is_err());
        validate(&early, 2, true)?;
        sample["fields"][1]["outcome"] = json!("halted");
        assert!(validate(&sample, 2, false).is_err());
        sample["halt"] = json!({"kind":"unsupported_instruction","detail":"word 0x10800008","pc":"0xFFFFFFFF80001204","ticks":20});
        validate(&sample, 2, false)?;
        assert_eq!(
            reason(&sample, 2),
            "unsupported_instruction: word 0x10800008 (PC 0xFFFFFFFF80001204)"
        );
        for (path, value) in [
            ("/format", json!("wrong")),
            ("/version", json!(3)),
            ("/requested_fields", json!(2.0)),
            ("/fields/1/index", json!(1)),
            ("/fields/1/outcome", json!("field")),
            ("/fields", json!([])),
            ("/halt/kind", json!("other")),
            ("/halt/kind", json!("render")),
            ("/halt/kind", json!("invalid")),
            ("/halt/kind", json!("stalled__delivered")),
            ("/halt/pc", json!("not a PC")),
            ("/halt/detail", json!(false)),
            ("/halt/ticks", json!(19)),
            ("/halt/ticks", json!(true)),
            ("/fields/1/ticks", json!(20.0)),
        ] {
            let mut bad = sample.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(validate(&bad, 2, false).is_err(), "{path}");
        }
        Ok(())
    }
}
