// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::run::tests::rsp;

pub(in crate::run) fn paired() -> Value {
    // Two scalar/vector pairs followed by a separate BREAK.
    json!({"enabled":true,"runs":1,"clocks":2,"segment_calls":1,"interpreted_words":2,
        "builds":1,"compiled":1,"flushes":0,"issued":{"generated":2,"helpers":2,"jumps":0,"outside":1},
        "promotions":0,"product_words":0,"transfer_words":0,"sum_words":0,"select_words":0,
        "logic_words":0,"move_words":0,"issue_pairs":2,"block_words":4})
}

fn update(stats: &Value, patch: Value) -> Value {
    let mut result = stats.clone();
    result
        .as_object_mut()
        .unwrap()
        .extend(patch.as_object().unwrap().clone());
    result
}
fn validate_on(stats: &Value) -> Result<Option<u64>> {
    validate(stats, false, Some(Mode::On), false)
}
fn validate_fast(stats: &Value) -> Result<Option<u64>> {
    validate(stats, true, Some(Mode::On), false)
}

#[test]
fn schemas_exclude_partial_pairs_unknown_members_and_non_u64_counts() {
    let stats = paired();
    for key in stats.as_object().unwrap().keys() {
        let mut broken = stats.clone();
        broken.as_object_mut().unwrap().remove(key);
        assert!(validate_on(&broken).is_err(), "{key}");
        if key == "enabled" || key == "issued" {
            continue;
        }
        for value in [
            json!(true),
            json!(0.5),
            json!(-1),
            json!(18446744073709551616.0),
        ] {
            broken[key] = value;
            assert!(
                validate_on(&broken)
                    .unwrap_err()
                    .to_string()
                    .contains("integer"),
                "{key}"
            );
        }
    }
    for patch in [
        json!({"future":0}),
        json!({"enabled":1}),
        json!({"issued":null}),
        json!({"issued":{}}),
    ] {
        assert!(validate_on(&update(&stats, patch)).is_err());
    }
    for (name, count) in [
        ("outside", json!(true)),
        ("helpers", json!(0.5)),
        ("extra", json!(0)),
        ("jumps", json!(3)),
        ("generated", json!(100)),
        ("generated", json!(u64::MAX)),
    ] {
        let mut changed = stats.clone();
        changed["issued"][name] = count;
        assert!(validate_on(&changed).is_err());
    }
    let mut missing = json!({});
    assert!(evidence(&mut missing, true, None, false).is_err());
    assert!(evidence(&mut rsp(true), false, None, false).is_err());
    assert!(evidence(&mut rsp(false), true, None, true).is_err());
}

#[test]
fn a_pair_needs_both_units_and_extra_clocks_for_discarded_operations() {
    for change in [
        json!({"block_words":5}),
        json!({"block_words":3}),
        json!({"issue_pairs":1}),
        json!({"issue_pairs":3}),
        json!({"interpreted_words":3}),
        json!({"issued":{"generated":1,"helpers":2,"jumps":0,"outside":1}}),
        json!({"issued":{"generated":1,"helpers":2,"jumps":1,"outside":1}}),
        // The four single issues already used every clock.
        json!({"runs":2,"builds":2,"compiled":2,"clocks":4,"block_words":7,"interpreted_words":3,
            "issue_pairs":0,"issued":{"generated":4,"helpers":0,"jumps":0,"outside":1}}),
        // All scalar, no VU operations.
        json!({"interpreted_words":0,"issued":{"generated":4,"helpers":0,"jumps":0,"outside":1}}),
        // J and its slot need separate clocks.
        json!({"runs":2,"clocks":3,"segment_calls":0,"issue_pairs":1,
            "issued":{"generated":0,"helpers":2,"jumps":2,"outside":1}}),
        json!({"runs":2,"builds":2,"compiled":2,"segment_calls":2,"clocks":3,"block_words":6}),
        // Only 4094 scalar operations remain for 4096 alleged pairs.
        json!({"runs":4096,"clocks":4098,"block_words":8192,"segment_calls":0,"compiled":2,
            "promotions":1,"logic_words":4098,"interpreted_words":4094,"issue_pairs":4096,
            "issued":{"generated":4098,"helpers":4094,"jumps":0,"outside":1}}),
    ] {
        assert!(
            validate_on(&update(&paired(), change.clone())).is_err(),
            "{change}"
        );
    }
    // ADDIU + VXOR throughout, with VXOR generated only on the last run.
    let valid = update(
        &paired(),
        json!({"runs":2048,"clocks":2048,"block_words":4096,"segment_calls":2048,
        "compiled":2,"promotions":1,"logic_words":1,"interpreted_words":2047,"issue_pairs":2048,
        "issued":{"generated":2049,"helpers":2047,"jumps":0,"outside":1}}),
    );
    assert_eq!(
        validate(&valid, false, Some(Mode::On), true).unwrap(),
        Some(4097)
    );
}

#[test]
fn older_host_counters_cannot_hide_slots_discarded_helpers_or_too_many_issues() {
    let mut old = paired();
    old.as_object_mut().unwrap().remove("block_words");
    old.as_object_mut().unwrap().remove("issue_pairs");
    assert!(validate_on(&old).is_err());
    old["clocks"] = json!(4);
    assert_eq!(validate_on(&old).unwrap(), Some(5));
    for (calls, interpreted, generated, helpers, jumps, outside) in
        [(1, 3, 4, 0, 0, 1), (2, 2, 0, 1, 1, 3), (1, 1, 0, 0, 1, 4)]
    {
        let stats = update(
            &rsp(true)["rsp_blocks"],
            json!({"clocks":4,"runs":1,"segment_calls":calls,
            "interpreted_words":interpreted,"issued":{"generated":generated,"helpers":helpers,"jumps":jumps,"outside":outside}}),
        );
        assert!(validate_on(&stats).is_err());
    }
}

#[test]
fn the_fast_engine_can_finish_plans_that_never_run() {
    let unused = update(&paired(), json!({"builds":3,"compiled":4,"promotions":1}));
    assert!(validate_on(&unused).is_ok());
    // It still can't run what was never compiled.
    assert!(validate_on(&update(&unused, json!({"compiled":1}))).is_err());
}

#[test]
fn the_fast_engine_can_promote_scalar_plans_and_follow_jumps() {
    // Two runs of a scalar word, a J, its slot, a second J and its slot.
    let long = update(
        &paired(),
        json!({"runs":2,"clocks":10,"block_words":10,"segment_calls":2,"interpreted_words":0,
        "compiled":2,"promotions":1,"issue_pairs":0,
        "issued":{"generated":6,"helpers":0,"jumps":4,"outside":1}}),
    );
    assert_eq!(validate_fast(&long).unwrap(), Some(11));
    assert!(validate_on(&long).is_err());
    // Only a report that names the engine gets its rules.
    let mut report = json!({"engine":"fast","rsp_blocks":long});
    assert!(evidence(&mut report, true, Some(Mode::On), false).is_ok());
    let mut report = json!({"rsp_blocks":long});
    assert!(evidence(&mut report, true, Some(Mode::On), false).is_err());
    let once = json!({"promotions":0,"compiled":1});
    assert!(validate_on(&update(&long, once)).is_err());
    for change in [
        // A replaced plan ran before, and each J needs a slot.
        json!({"builds":3,"compiled":6,"promotions":3}),
        json!({"issued":{"generated":4,"helpers":0,"jumps":6,"outside":1}}),
    ] {
        assert!(
            validate_fast(&update(&long, change.clone())).is_err(),
            "{change}"
        );
    }
    let short = json!({"promotions":1,"compiled":2,"interpreted_words":0,"clocks":4,
        "block_words":4,"issue_pairs":0,"runs":2,"segment_calls":2,
        "issued":{"generated":4,"helpers":0,"jumps":0,"outside":1}});
    assert!(validate_on(&update(&paired(), short.clone())).is_err());
    assert!(validate_fast(&update(&paired(), short)).is_ok());
}

#[test]
fn a_vector_slot_can_promote_without_a_scalar_call() {
    let product = update(
        &rsp(true)["rsp_blocks"],
        json!({"builds":2,"compiled":3,"promotions":1,"product_words":3,
        "runs":2051,"clocks":6151,"segment_calls":0,"interpreted_words":2048,
        "issued":{"generated":2,"helpers":2048,"jumps":2050,"outside":0}}),
    );
    assert_eq!(validate_on(&product).unwrap(), Some(4100));
    assert!(validate(&product, false, Some(Mode::On), true).is_err());
    for change in [
        json!({"promotions":0}),
        json!({"promotions":2}),
        json!({"compiled":4}),
        json!({"product_words":2}),
        json!({"product_words":2054}),
    ] {
        assert!(validate_on(&update(&product, change)).is_err());
    }

    let transfer = update(
        &product,
        json!({"builds":1,"compiled":2,"product_words":0,"transfer_words":4,
        "runs":2049,"clocks":4098,"interpreted_words":4094,
        "issued":{"generated":2,"helpers":4094,"jumps":0,"outside":0}}),
    );
    assert_eq!(validate_on(&transfer).unwrap(), Some(4096));
    assert!(validate_on(&update(&transfer, json!({"product_words":1}))).is_err());
    for name in &VECTORS[2..] {
        let mut slot = update(
            &transfer,
            json!({"builds":2,"transfer_words":0,"runs":2048,"clocks":6143,
            "interpreted_words":2047,"sum_words":0,"select_words":0,"logic_words":0,"move_words":0,
            "issued":{"generated":1,"helpers":2047,"jumps":2048,"outside":0}}),
        );
        slot[*name] = json!(1);
        assert_eq!(validate_on(&slot).unwrap(), Some(4096));
        for count in [0, 4096] {
            slot[*name] = json!(count);
            assert!(validate_on(&slot).is_err());
        }
    }
}
