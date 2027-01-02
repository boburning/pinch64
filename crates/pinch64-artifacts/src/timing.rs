// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed product timing profiles recorded in player and route artifacts.
//! A research profile with a familiar name must never qualify for comparison.

use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};

pub fn profile_name(profile: &Value) -> Result<&str> {
    ensure!(
        profile.as_object().is_some_and(|obj| obj.len() == 3),
        "unknown timing profile or version"
    );
    let (name, expected) = match (profile["name"].as_str(), profile["version"].as_u64()) {
        (Some("exact"), Some(1)) => ("exact", json!({})),
        // Versions 1 to 7 record the same costs. SP DMA visibility, CACHE and
        // interrupt timing differ. Preserve the version in player and route
        // reports.
        (Some("fast"), Some(version @ 1..=8)) => {
            let mut costs = json!({
                "slice_ticks": 3072,
                "burst_instruction_ticks": 1,
                "line_fill_ticks": 44,
                "rsp_half_ticks": 3,
            });
            if version >= 8 {
                costs["idle_slice_ticks"] = json!(24576);
            }
            ("fast", costs)
        }
        _ => bail!("unknown timing profile or version"),
    };
    ensure!(
        profile["costs"] == expected,
        "costs disagree with the timing profile"
    );
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_versioned_fixed_profiles_with_integer_costs() {
        let exact = json!({"name":"exact","version":1,"costs":{}});
        assert_eq!(profile_name(&exact).unwrap(), "exact");
        let mut fast = json!({"name":"fast","version":1,"costs":{
            "slice_ticks":3072,"burst_instruction_ticks":1,"line_fill_ticks":44,"rsp_half_ticks":3
        }});
        for version in 1..=7 {
            fast["version"] = json!(version);
            assert_eq!(profile_name(&fast).unwrap(), "fast");
        }
        for version in [json!(1.0), json!(true), json!(9), Value::Null] {
            let mut p = fast.clone();
            p["version"] = version;
            assert!(profile_name(&p).is_err());
        }
        fast["costs"]["idle_slice_ticks"] = json!(24576);
        assert!(profile_name(&fast).is_err());
        fast["version"] = json!(8);
        assert_eq!(profile_name(&fast).unwrap(), "fast");
        fast["version"] = json!(9);
        assert!(profile_name(&fast).is_err());
        fast["version"] = json!(8);
        for cost in [json!(1.0), json!(true), json!(2)] {
            let mut p = fast.clone();
            p["costs"]["burst_instruction_ticks"] = cost;
            assert!(profile_name(&p).is_err());
        }
        fast["research"] = json!(false);
        assert!(profile_name(&fast).is_err());
    }
}
