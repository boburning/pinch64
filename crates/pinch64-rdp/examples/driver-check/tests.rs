// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

fn fixture() -> Fixture {
    serde_json::from_str::<Vec<Fixture>>(FIXTURES)
        .unwrap()
        .remove(0)
}

fn observation() -> Value {
    json!({
        "device_name": "test device", "driver_version": 12,
        "profile": {
            "render_scale": 1, "frontend": false, "enabled": {}, "shader": "ubershader",
            "native_source_sha256": env!("PINCH64_RDP_SOURCE"),
            "shader_bank_sha256": env!("PINCH64_RDP_SHADER_BANK"),
            "rdram": "imported", "import_fallback": null,
        }
    })
}

fn success() -> Capture {
    let name = fixture().test;
    let report = observation();
    Capture {
        success: true,
        stdout: format!(
            "running 1 test\ntest {name} ... \nPINCH64_FIXTURE {report}\nok\n\
             test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 7 filtered out;\n"
        ),
        stderr: String::new(),
    }
}

#[test]
fn require_one_named_test_and_every_renderer() {
    let check = |output| assess(&mut ResultRow::default(), output, &fixture(), false);
    check(success()).unwrap();
    for (before, after) in [
        ("1 passed", "0 passed"),
        ("1 passed", "2 passed"),
        ("0 ignored", "1 ignored"),
        ("test load_tile", "test other"),
        ("PINCH64_FIXTURE", "unrelated"),
        ("PINCH64_FIXTURE", "PINCH64_FIXTURE broken"),
    ] {
        let mut output = success();
        output.stdout = output.stdout.replace(before, after);
        assert!(check(output).is_err(), "{before} -> {after}");
    }
    let mut pair = fixture();
    pair.renderers = 2;
    assert!(assess(&mut ResultRow::default(), success(), &pair, false).is_err());
    let mut output = success();
    output.stdout += &format!("PINCH64_FIXTURE {}\n", observation());
    assert!(check(output).is_err());
    let mut output = success();
    output.success = false;
    assert!(check(output).is_err());
}

#[test]
fn forced_mirroring_requires_the_actual_override() {
    let mut data = observation();
    assert!(check_path(&data, true).is_err());
    data["profile"]["rdram"] = json!("mirrored");
    assert!(check_path(&data, true).is_err());
    data["profile"]["import_fallback"] = json!({"property": "VK_EXT_external_memory_host"});
    check_path(&data, false).unwrap();
    assert!(check_path(&data, true).is_err());
    data["profile"]["import_fallback"]["property"] = json!(ALLOW_IMPORT);
    check_path(&data, true).unwrap();
    assert!(check_path(&data, false).is_err());
    for (field, wrong) in [
        ("render_scale", json!(2)),
        ("frontend", json!(true)),
        ("shader_bank_sha256", json!("different")),
        ("native_source_sha256", json!("different")),
    ] {
        let mut bad = data.clone();
        bad["profile"][field] = wrong;
        assert!(check_path(&bad, true).is_err());
    }
}

#[test]
fn preserve_the_assertion_and_distinguish_unavailable_vulkan() {
    for unsupported in [true, false] {
        let mut row = ResultRow::default();
        let report = if unsupported {
            json!({"error": "no device", "unsupported": true})
        } else {
            observation()
        };
        let output = Capture {
            success: false,
            stdout: format!(
                "test {} ... \nPINCH64_FIXTURE {report}\nFAILED\n\
                 test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured;\n",
                fixture().test
            ),
            stderr: "driver log\nthread 'case' panicked at texture.rs:32:\nTMEM 0x40 mismatch"
                .into(),
        };
        let reason = assess(&mut row, output, &fixture(), false).unwrap_err();
        assert!(row.executed);
        assert_eq!(row.unsupported, unsupported);
        assert!(reason.contains(if unsupported {
            "no device"
        } else {
            "TMEM 0x40"
        }));
        assert!(!reason.contains("driver log"));
    }
}

#[test]
fn deadline_terminates_the_test_process() {
    const CHILD: &str = "PINCH64_DRIVER_DEADLINE_CHILD";
    if let Ok(mode) = env::var(CHILD) {
        thread::sleep(Duration::from_millis(if mode == "late" {
            8
        } else {
            10_000
        }));
        return;
    }
    // A child can finish between the deadline and the next poll.
    for (mode, budget) in [("late", 2), ("hung", 100)] {
        let mut pending = None;
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.env(CHILD, mode)
            .args(["--exact", "tests::deadline_terminates_the_test_process"]);
        assert!(
            matches!(capture(&mut cmd, Duration::from_millis(budget), &mut pending),
            Err(e) if e.kind() == io::ErrorKind::TimedOut)
        );
        assert_eq!(pending, None);
    }
    let mut pending = Some(42);
    let result = capture(&mut Command::new("unused"), TIMEOUT, &mut pending);
    assert!(result.err().unwrap().to_string().contains("not started"));
}

#[test]
fn keep_the_panic_after_a_verbose_driver_log() {
    let input = format!(
        "{}panicked at texture.rs:42:\nwrong texel",
        ".".repeat(LIMIT * 3)
    );
    let error = drain(io::Cursor::new(input), true).recv().unwrap().unwrap();
    assert_eq!(error.len(), LIMIT);
    assert!(error.ends_with("wrong texel"));
}
