// SPDX-License-Identifier: GPL-3.0-or-later

//! Read a request's own timing and renderer evidence. Never use a later
//! field, a display screenshot or a summary to fill a missing observation.

use anyhow::{Context, Result, ensure};
use pinch64_artifacts::is_sha;
use serde_json::Value;

pub fn field_ticks(rows: &[Value], index: usize) -> Result<u64> {
    let row = rows
        .get(index)
        .filter(|row| row["index"].as_u64() == Some(index as u64 + 1))
        .context("missing or misnumbered request in timing history")?;
    row["ticks"]
        .as_u64()
        .context("guest ticks is not an unsigned integer in range")
}

pub fn scanout(row: &Value) -> Result<&Value> {
    let image = &row["scanout"];
    ensure!(
        row["outcome"] == "field"
            && image["capture_stage"] == "renderer_scanout"
            && is_sha(&image["rgb_sha256"])
            && ["width", "height"]
                .into_iter()
                .all(|side| matches!(image[side].as_u64(), Some(1..=65535))),
        "need each field's own RGB8 renderer scanout"
    );
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_number_and_rgb8_evidence_must_be_local_and_well_typed() {
        let mut rows = [json!({"index":1,"ticks":u64::MAX,"outcome":"field",
            "scanout":{"capture_stage":"renderer_scanout","rgb_sha256":"a".repeat(64),"width":1,"height":65535}})];
        assert_eq!(field_ticks(&rows, 0).unwrap(), u64::MAX);
        assert!(field_ticks(&rows, 1).is_err());
        assert_eq!(scanout(&rows[0]).unwrap(), &rows[0]["scanout"]);
        for v in [json!(0), json!(65536), json!(true), json!(1.0)] {
            rows[0]["index"] = v.clone();
            rows[0]["scanout"]["width"] = v;
            assert!(field_ticks(&rows, 0).is_err());
            assert!(scanout(&rows[0]).is_err());
        }
    }
}
