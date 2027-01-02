// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

// Author the whole and fractional planes separately from the production
// codec. The expected values below describe transforms in guest units.
fn identity(x: f64) -> [f64; 16] {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, 0.0, 0.0, 1.0,
    ]
}

fn pack(m: [f64; 16]) -> [u8; 64] {
    let mut out = [0; 64];
    for (i, x) in m.into_iter().enumerate() {
        let fixed = (x * 65536.0).round() as i32;
        out[2 * i..2 * i + 2].copy_from_slice(&((fixed >> 16) as i16).to_be_bytes());
        out[32 + 2 * i..34 + 2 * i].copy_from_slice(&(fixed as u16).to_be_bytes());
    }
    out
}

fn task(entries: &[([f64; 16], u64)]) -> List {
    let mut loads = Vec::new();
    for (i, &(m, tag)) in entries.iter().enumerate() {
        loads.push(Load::Matrix(64 * i as u32, pack(m)));
        if tag != 0 {
            loads.push(Load::Points(vec![tag << 48, tag]));
        }
    }
    list(&loads)
}

#[test]
fn moving_back_from_the_later_load() {
    let old = task(&[(identity(-4.0), 1)]);
    let new = task(&[(identity(8.0), 1)]);
    for (back, x) in [
        (0.0, 8.0),
        (0.25, 5.0),
        (1.0 / 3.0, 4.0),
        (0.5, 2.0),
        (2.0 / 3.0, 0.0),
        (1.0, -4.0),
    ] {
        assert_eq!(
            halfway_map(&old, &new, back),
            Ok(vec![(
                (0, pack(identity(8.0))),
                Decision::Blend(pack(identity(x)))
            )])
        );
    }
}

#[test]
fn turning_preserves_axis_length() {
    for scale in [1.0, 16.0] {
        let mut x = identity(0.0);
        x[0] = scale;
        x[5] = scale;
        x[10] = scale;
        let mut y = x;
        y[0] = 0.0;
        y[1] = scale;
        y[4] = -scale;
        y[5] = 0.0;
        let mut expected = x;
        let component = scale * std::f64::consts::FRAC_1_SQRT_2;
        expected[0] = component;
        expected[1] = component;
        expected[4] = -component;
        expected[5] = component;
        let output = halfway_map(&task(&[(x, 1)]), &task(&[(y, 1)]), 0.5).unwrap();
        assert_eq!(output[0].1, Decision::Blend(pack(expected)));
    }
}

#[test]
fn restores_the_later_homogeneous_scale() {
    let scaled = |x, w| identity(x).map(|v| v * w);
    let result = halfway_map(
        &task(&[(scaled(2.0, 2.0), 1)]),
        &task(&[(scaled(6.0, 3.0), 1)]),
        0.5,
    )
    .unwrap();
    assert_eq!(result[0].1, Decision::Blend(pack(scaled(4.0, 3.0))));
}

#[test]
fn limb_chain_holds_a_large_turn_but_moves_the_joint() {
    let mut limb = identity(12.0);
    limb[0] = -1.0;
    limb[5] = -1.0;
    let old = task(&[(identity(10.0), 0), (identity(20.0), 1)]);
    let new = task(&[(limb, 0), (identity(22.0), 1)]);
    let result = halfway_map(&old, &new, 0.5).unwrap();
    limb[12] = 11.0;
    assert_eq!(result[0].1, Decision::Hold(pack(limb)));
    assert_eq!(result[1].1, Decision::Blend(pack(identity(21.0))));
}

#[test]
fn mirrored_model_also_supplies_the_view() {
    let mut mirror = identity(6.0);
    mirror[0] = -1.0;
    let result = halfway_map(&task(&[(identity(2.0), 1)]), &task(&[(mirror, 1)]), 0.5).unwrap();
    mirror[12] = 4.0;
    // Known reference fault (#420). The inferred view collapses the X axis.
    mirror[0] = 0.0;
    assert_eq!(result[0].1, Decision::Hold(pack(mirror)));
}

#[test]
fn equal_geometry_in_reverse_order_stays_still() {
    let old = task(&[(identity(2.0), 1), (identity(4.0), 1)]);
    let new = task(&[(identity(4.0), 1), (identity(2.0), 1)]);
    let result = halfway_map(&old, &new, 0.5).unwrap();
    assert_eq!(result.len(), 2);
    assert!(result.iter().all(|(_, d)| *d == Decision::Unchanged));
}

#[test]
fn reordered_moving_objects_follow_their_own_points() {
    let old = task(&[(identity(10.0), 1), (identity(50.0), 2)]);
    let new = task(&[(identity(52.0), 2), (identity(14.0), 1)]);
    let result = halfway_map(&old, &new, 0.5).unwrap();
    assert_eq!(result[0].1, Decision::Blend(pack(identity(51.0))));
    assert_eq!(result[1].1, Decision::Blend(pack(identity(12.0))));
}

#[test]
fn camera_motion_and_cut_use_projected_distance() {
    let frame = |x| {
        let mut camera = identity(x);
        camera[11] = 1.0;
        task(&[(camera, 0), (identity(-1.0), 1)])
    };
    let result = halfway_map(&frame(0.0), &frame(0.4), 0.5).unwrap();
    let mut expected = identity(0.2);
    expected[11] = 1.0;
    assert_eq!(result[0].1, Decision::Blend(pack(expected)));
    assert_eq!(
        halfway_map(&frame(1.0), &frame(0.0), 0.5),
        Err(Cut::LargeMotion)
    );
    assert_eq!(
        halfway_map(&list(&[]), &frame(0.0), 0.5),
        Err(Cut::LowCoverage)
    );
    assert_eq!(
        halfway_map(&frame(0.0), &list(&[]), 0.5),
        Err(Cut::NoPoints)
    );
}

#[test]
fn repeated_addresses_keep_distinct_bytes_and_reactivate_models() {
    let first = pack(identity(1.0));
    let second = pack(identity(2.0));
    let entries = list(&[
        Load::Matrix(0, first),
        Load::Points(vec![2, 1]),
        Load::Matrix(0, second),
        Load::Matrix(0, first),
        Load::Points(vec![3, 2]),
    ]);
    assert_eq!(entries.0.len(), 2);
    assert_eq!(entries.0[0].words, [1, 2, 3]);
    assert!(entries.0[1].words.is_empty());
}

#[test]
fn equally_near_joint_parents_use_first_load() {
    // All three local origins coincide. The parents turn in opposite
    // directions, so either parent fits but the choice affects the bytes.
    let mut left = identity(0.0);
    left[0] = 0.0;
    left[1] = 1.0;
    left[4] = -1.0;
    left[5] = 0.0;
    let mut right = left;
    right[1] = -1.0;
    right[4] = 1.0;
    let mut child = identity(2.0);
    child[0] = -1.0;
    let frame = |matrices: [[f64; 16]; 3]| {
        let mut loads = Vec::new();
        for (i, m) in matrices.into_iter().enumerate() {
            loads.push(Load::Matrix(i as u32 * 64, pack(m)));
            loads.push(Load::Points(vec![0, 1 + 2 * i as u64, 2 + 2 * i as u64]));
        }
        list(&loads)
    };
    let old = frame([left, right, identity(0.0)]);
    let new = frame([identity(2.0), identity(2.0), child]);
    let c = std::f64::consts::FRAC_1_SQRT_2;
    let mut expected = identity(1.0);
    expected[0] = -c;
    expected[1] = -c;
    expected[4] = -c;
    expected[5] = c;
    for _ in 0..16 {
        let result = halfway_map(&old, &new, 0.5).unwrap();
        assert_eq!(result[2].1, Decision::Hold(pack(expected)));
    }
}

#[test]
fn no_partner_for_an_extra_projection() {
    let mut camera = identity(0.0);
    camera[11] = 1.0;
    let old = task(&[(identity(1.0), 1)]);
    let new = task(&[(camera, 0), (identity(1.0), 1)]);
    let result = halfway_map(&old, &new, 0.5).unwrap();
    assert_eq!(result[0].1, Decision::Unmatched);
    assert_eq!(result[1].1, Decision::Unchanged);
}

#[test]
fn cuts_without_drawn_models_distinguish_which_task_is_missing_evidence() {
    let mut camera = identity(0.0);
    camera[11] = 1.0;
    let only_camera = task(&[(camera, 1)]);
    let no_points = task(&[(identity(1.0), 0)]);
    let model = task(&[(identity(1.0), 1)]);
    assert_eq!(halfway_map(&model, &only_camera, 0.5), Err(Cut::NoPoints));
    assert_eq!(
        halfway_map(&only_camera, &no_points, 0.5),
        Err(Cut::NoPoints)
    );
    assert_eq!(
        halfway_map(&only_camera, &model, 0.5),
        Err(Cut::LowCoverage)
    );
}
