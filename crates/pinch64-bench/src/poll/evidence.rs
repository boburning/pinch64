// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Boot, Run};
use crate::{report, route};
use anyhow::{Context, Result, bail, ensure};
use pinch64_artifacts::{digest, read_input};
use serde_json::json;
use std::{collections::BTreeSet, path::Path};

impl Run {
    pub(super) fn load_complete(path: &Path, boot: Boot<'_>, requests: usize) -> Result<Self> {
        let run = Self::load(path, boot)?;
        let report = &run.report;
        report::check_summary(
            report,
            boot.game,
            boot.expansion,
            report["renderer"].as_str(),
            requests,
        )?;
        ensure!(
            report["save_written"] == false,
            "unexpected or missing save export status"
        );
        // The first VI can be explicitly blank. It is still an observation
        // to compare, but cannot serve as a changed or final image.
        let blank = json!({"capture_stage":"renderer_scanout","width":0,"height":0,"rgb_sha256":digest(&[])});
        let mut frames = 0;
        for (i, row) in report["fields"].as_array().unwrap().iter().enumerate() {
            let shot = row
                .get("scanout")
                .with_context(|| format!("request {i}: missing scanout"))?;
            frames += report::audio_frames(row)?;
            if row["outcome"] == "no_field" {
                ensure!(shot.is_null(), "request {i}: scanout without a field");
            } else if shot != &blank {
                route::scanout(row)
                    .with_context(|| format!("request {i}: invalid renderer scanout"))?;
            }
        }
        ensure!(
            report["audio"]["frames"] == frames,
            "inconsistent total audio frames"
        );
        Ok(run)
    }

    pub(super) fn final_image(&self, path: &Path) -> Result<String> {
        ensure!(
            self.report["scanout_written"] == true,
            "missing final scanout file"
        );
        let shot = route::scanout(&self.report["fields"][self.replies.len() - 1])
            .context("missing final renderer scanout")?;
        let width = shot["width"].as_u64().unwrap();
        let height = shot["height"].as_u64().unwrap();
        let ppm = read_input(path, 16 * 1024 * 1024)?;
        let header = format!("P6\n{width} {height}\n255\n");
        let rgb = ppm
            .strip_prefix(header.as_bytes())
            .context("image differs from final scanout")?;
        let hash = digest(rgb);
        ensure!(
            rgb.len() as u64 == 3 * width * height && shot["rgb_sha256"] == hash,
            "image differs from final scanout"
        );
        Ok(hash)
    }

    fn compare_fields(&self, other: &Self, count: usize) -> Result<()> {
        ensure!(
            self.report["renderer"] == other.report["renderer"],
            "different renderer"
        );
        ensure!(
            self.replies.len().min(other.replies.len()) >= count,
            "missing requested fields"
        );
        for i in 0..count {
            let a = self.report["fields"][i].as_object().unwrap();
            let b = other.report["fields"][i].as_object().unwrap();
            if a != b {
                let changed = a
                    .keys()
                    .chain(b.keys())
                    .filter(|key| a.get(*key) != b.get(*key))
                    .map(String::as_str)
                    .collect::<BTreeSet<_>>();
                bail!(
                    "request {i}: changed {}",
                    changed.into_iter().collect::<Vec<_>>().join(", ")
                );
            }
        }
        Ok(())
    }

    pub(super) fn compare(&self, other: &Self) -> Result<()> {
        ensure!(
            self.replies.len() == other.replies.len(),
            "different request count"
        );
        self.compare_fields(other, self.replies.len())?;
        for key in [
            "input",
            "input_sha256",
            "state_digest",
            "audio",
            "save",
            "eeprom_activity",
            "memory",
        ] {
            ensure!(
                self.report.get(key) == other.report.get(key),
                "changed {key}"
            );
        }
        Ok(())
    }

    pub(super) fn check_control(
        &self,
        control: &Self,
        changed: usize,
        scanout: Option<usize>,
    ) -> Result<()> {
        self.compare_fields(control, changed)?;
        let matched = matches!((self.replies.get(changed).map(Vec::as_slice),control.replies.get(changed).map(Vec::as_slice)),
            (Some([a]), Some([b])) if a.tick==b.tick && a.data!=b.data);
        ensure!(
            matched,
            "request {changed}: need matched timing and different replies"
        );
        if let Some(at) = scanout {
            ensure!(
                at >= changed && at < self.replies.len().min(control.replies.len()),
                "changed scanout outside the comparison"
            );
            for i in changed..=at {
                let a = route::scanout(&self.report["fields"][i])?;
                let b = route::scanout(&control.report["fields"][i])?;
                if i < at {
                    ensure!(a == b, "request {i}: scanout changed before {at}");
                } else {
                    ensure!(
                        a["rgb_sha256"] != b["rgb_sha256"],
                        "request {i}: expected a changed scanout"
                    );
                }
            }
        }
        let final_digest = |run: &Self| {
            run.report["fields"][run.replies.len() - 1]["scanout"]["rgb_sha256"].clone()
        };
        ensure!(
            final_digest(self) != final_digest(control),
            "identical final scanouts, inconclusive control"
        );
        Ok(())
    }
}
