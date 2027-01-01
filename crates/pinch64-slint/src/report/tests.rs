// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_player::{
    AudioHealth, Frame, FrameUpdate, PacingHealth, Player, PullHealth, SaveBoard, ShortPull,
    WorkerRun, WriteStatus,
};
use std::fs;

const UI: Ui = Ui {
    window_system: "x11",
    backend: "winit",
    renderer: "software",
    graphics_api: "software",
};

// Use real Home defaults, then supply authored worker observations. No game,
// hardware, personal profile or display is needed.
fn home() -> Observation {
    let profile = tempfile::tempdir().unwrap();
    let (mut player, _) = Player::connect(profile.path(), || {}).unwrap();
    let view = player.observe(false);
    player.finish().unwrap();
    view
}

fn queue() -> QueueHealth {
    QueueHealth {
        queued_frames: 93,
        pulls: PullHealth {
            requests: 140,
            low_after_pull: 83,
            short_pulls: 12,
            missing_frames: 241,
            first_short_pull: Some(ShortPull {
                pull: 22,
                requested_frames: 512,
                supplied_frames: 327,
                worker_request: 17,
                during_request: true,
            }),
            failed_writes: 2,
            failed_write_frames: 37,
            trimmed_frames: 15,
        },
    }
}

fn capture(view: &Observation) -> Value {
    Snapshot::capture(view, queue(), UI).0
}

#[test]
fn home_reports_a_refused_requirement_without_claiming_an_active_device() {
    let mut view = home();
    view.problem = Problem::Renderer;
    view.renderer_refusal = Some(pinch64_player::CapabilityFailure {
        stage: "layout".into(),
        property: "maxPerStageDescriptorStorageBuffers",
        required: 14,
        available: 13,
        import_blocker: None,
    });
    let report = capture(&view);
    assert_eq!(report["failure_category"], "renderer");
    assert!(report["backend"].get("guest_vulkan").is_none());
    assert_eq!(
        report["backend"]["guest_refusal"],
        json!({
            "stage":"layout", "property":"maxPerStageDescriptorStorageBuffers",
            "required":14, "available":13,
        })
    );
    view.problem = Problem::None;
    assert!(capture(&view)["backend"].get("guest_refusal").is_none());
}

#[test]
fn preview_freezes_only_permitted_fields_and_keeps_ui_distinct_from_guest() {
    let mut view = home();
    view.phase = Phase::Paused;
    view.native_rsp = Some(true);
    let profile = pinch64_player::DeviceProfile {
        render_scale: 2,
        shader: "rasterizer_depth_blend",
        rdram: "mirrored",
        ..Default::default()
    };
    view.vulkan = Some(VulkanDevice {
        profile,
        api_version: 4_206_592,
        vendor_id: 1,
        device_id: 2,
        device_type: 4,
        driver_id: 3,
        driver_version: u32::MAX,
        rdram_imported: false,
        render_scale: 2,
    });
    view.presence = [
        Presence::Empty,
        Presence::Connected,
        Presence::Auto,
        Presence::Auto,
    ];
    view.requested_paks = [
        PakPreference::Auto,
        PakPreference::Manual(PakChoice::NoPak),
        PakPreference::Manual(PakChoice::Controller),
        PakPreference::Manual(PakChoice::Rumble),
    ];
    view.installed_paks = [
        PakChoice::Controller,
        PakChoice::NoPak,
        PakChoice::Rumble,
        PakChoice::NoPak,
    ];
    view.expansion_active = true;
    view.changed_boot_code = true;
    view.short_fields = true;
    view.picture = Picture::Missing;
    view.wider_view = Some(pinch64_player::WiderView {
        enabled: true,
        flat_shape: true,
    });
    view.state_name = "private castle".into();
    view.archive_labels = ["private/game.z64".to_owned()].into();
    view.save_digest = [0xba; 32];
    view.notes[0][3].name = *b"private pak note";
    view.frame = FrameUpdate::Replace(Frame {
        wider: false,
        field: view.revision.field,
        width: 1,
        height: 1,
        pixels: vec![[133; 4]],
    });
    let snapshot = Snapshot::capture(&view, queue(), UI);
    view.phase = Phase::Home;
    assert!(capture(&view)["backend"].get("guest_vulkan").is_none());
    drop(view);
    let preview = std::thread::spawn(move || snapshot.render())
        .join()
        .unwrap();
    assert!(!preview.contains("private"));
    assert!(!preview.contains(&"ba".repeat(32)));
    let report: Value = serde_json::from_str(&preview).unwrap();
    assert_eq!(report["scope"], "pinch64-slint-player");
    assert_eq!(report["schema"], 1);
    assert_eq!(report["outcome"], "observed");
    assert_eq!(report["failure_category"], "none");
    let hash = report["build"]["executable_sha256"].as_str().unwrap();
    assert_eq!(hash.len(), 64);
    assert!(
        hash.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    // Only a package has one.
    assert!(report["build"]["commit"].is_null());
    assert!(
        !report["build"]["slint_version"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        report["backend"],
        json!({
            "window_system": "x11", "slint_backend": "winit", "slint_renderer": "software",
            "slint_graphics": "software", "configured_guest_renderer": "parallel-rdp-vulkan",
            "guest_vulkan": {
                "api_version": 4206592, "vendor_id": 1, "device_id": 2, "device_type": "cpu",
                "driver_id": 3, "driver_version": 4294967295_u64, "rdram": "mirrored",
                "profile": profile,
            },
        })
    );
    let session = &report["session"];
    assert_eq!(session["phase"], "Paused");
    assert_eq!(session["timing_contract"], "exact");
    assert_eq!(session["cpu_engine"], "reference");
    assert_eq!(session["rsp_engine"], "native");
    assert_eq!(
        session["controller_modes"],
        json!(["Empty", "Connected", "Auto", "Auto"])
    );
    assert_eq!(
        session["requested_paks"],
        json!(["AutoPak", "NoPak", "ControllerPak", "RumblePak"])
    );
    assert_eq!(
        session["active_paks"],
        json!(["ControllerPak", "NoPak", "RumblePak", "NoPak"])
    );
    assert_eq!(session["requested_controller_pak"], false);
    assert_eq!(session["active_controller_pak"], true);
    assert_eq!(session.get("requested_memory_mib"), Some(&Value::Null));
    assert_eq!(session["active_memory_mib"], 8);
    assert_eq!(session["changed_boot_code"], true);
    assert_eq!(session["short_fields"], true);
    assert_eq!(session["first_picture"], "missing");
    assert_eq!(session["wider_view"], true);
    assert_eq!(session["flat_shape"], true);
    assert_eq!(
        session["picture_quality"],
        json!({
            "mode": "fixed", "scale": 2, "reason": "player_setting", "limit": null
        })
    );
    for key in [
        "archive_labels",
        "save_digest",
        "notes",
        "frame",
        "cheat_codes",
        "input_sha256",
        "save_board",
        "eeprom_activity",
        "save_failures",
        "worker_run",
        "worker_window",
    ] {
        assert!(session.get(key).is_none(), "{key}");
    }
}

#[test]
fn the_last_restore_names_the_saved_profile_even_after_the_engine_switches() {
    use pinch64_player::EngineUse;

    let mut view = home();
    view.phase = Phase::Playing;
    let exact = json!({"name": "exact", "version": 1, "costs": {}});
    let fast = json!(Engine::Fast.timing_profile());
    for (chosen, saved, requested, restored, matches) in [
        (Engine::Fast, Engine::Exact, &fast, &exact, false),
        (Engine::Exact, Engine::Fast, &exact, &fast, false),
        (Engine::Fast, Engine::Fast, &fast, &fast, true),
    ] {
        for running in [saved, chosen] {
            view.engine = Some(EngineUse {
                chosen: EngineChoice::Forced(chosen),
                running,
                last_restore: Some(saved),
            });
            let session = &capture(&view)["session"];
            assert_eq!(session["temporary_state"], "Idle");
            assert_eq!(
                session["timing"],
                json!({
                    "requested": requested,
                    "running": if running == Engine::Fast { &fast } else { &exact },
                    "last_restore": {"profile": restored, "matches_request": matches},
                })
            );
        }
    }
}

#[test]
fn active_counters_preserve_units_scopes_and_the_input_digest_opt_in() {
    let mut view = home();
    view.phase = Phase::Playing;
    view.native_rsp = Some(false);
    view.input_digest = Some([0x0d; 32]);
    // The report says what runs the game, and why.
    use pinch64_player::{Engine, EngineChoice::*, EngineUse};
    for (engine, contract, reason) in [
        (None, "exact", "unavailable"),
        (
            Some((Default(Engine::Exact), Engine::Exact)),
            "exact",
            "default",
        ),
        (
            Some((Default(Engine::Fast), Engine::Fast)),
            "fast",
            "default",
        ),
        (
            Some((Default(Engine::Fast), Engine::Exact)),
            "exact",
            "not_switched",
        ),
        (
            Some((Default(Engine::Exact), Engine::Fast)),
            "fast",
            "not_switched",
        ),
        (
            Some((Forced(Engine::Exact), Engine::Exact)),
            "exact",
            "developer",
        ),
    ] {
        view.engine = engine.map(|(chosen, running)| EngineUse {
            chosen,
            running,
            last_restore: None,
        });
        let session = &capture(&view)["session"];
        assert_eq!(session["timing_contract"], contract);
        assert_eq!(session["timing_reason"], reason);
        let compiles = cfg!(all(
            target_arch = "x86_64",
            any(target_os = "linux", windows)
        )) && contract == "fast";
        let cpu = if compiles { "native" } else { "reference" };
        assert_eq!(session["cpu_engine"], cpu);
        assert_eq!(session["room"], false);
        let timing = &session["timing"];
        assert_eq!(timing["running"]["name"], contract);
        assert_eq!(timing.get("last_restore"), Some(&Value::Null));
        let chosen = engine.map_or(Engine::Exact, |(choice, _)| choice.engine());
        assert_eq!(timing["requested"], json!(chosen.timing_profile()));
    }
    view.room = Some(pinch64_player::RoomView::default());
    assert_eq!(capture(&view)["session"]["room"], true);
    view.room = None;
    view.revision.timeline = 3;
    view.guest_ticks = (1 << 55) + 7;
    view.pacing_health = PacingHealth {
        requests: 190,
        uncapped_requests: 41,
        slow_requests: 43,
        late_requests: 11,
        rebases: 2,
        max_late_ns: 29,
        work_ns: 912_000_000,
        requested_wait_ns: 321,
        elapsed_wait_ns: 317,
    };
    view.worker_run = WorkerRun {
        requests: 177,
        guest_ticks: 96_875_001,
        work_over_period: 9,
        work_over_two_periods: 3,
        work_over_four_periods: 1,
        max_work_ns: 23_000_000,
        max_work_request: 17,
        late_requests: 7,
        late_bursts: 4,
        consecutive_late: 2,
        longest_late_burst: 3,
        max_late_ns: 19,
        max_late_request: 49,
        rebased_late_ns: 14,
        remaining_late_ns: 8,
    };
    view.window_guest_ns = 1_000_000_011;
    view.window_work_ns = 890_000_000;
    view.sustained_over_budget = true;
    view.keyboard_sampling = InputSampling {
        samples: 2,
        superseded: 1,
        last_request: 54,
        last_wait_ns: 5,
        max_wait_ns: 7,
        total_wait_ns: 12,
    };
    view.volume = pinch64_player::Volume::default().quieter().toggle_mute();
    view.audio_health = AudioHealth {
        batches: 79,
        dry_restarts: 4,
        startup_silence_frames: 2400,
        recovery_silence_frames: 733,
        repeated_frames: 811,
        dropped_frames: 27,
        peak_frames: 3600,
        unavailable_batches: 7,
        low_at_step_start: 31,
    };

    let report = capture(&view);
    let session = &report["session"];
    assert_eq!(session["cpu_engine"], "reference");
    assert_eq!(session["rsp_engine"], "reference");
    assert_eq!(session["input_sha256"], "0d".repeat(32));
    assert_eq!(
        session["worker_pacing"],
        json!({
            "timeline":3,
            "guest_ticks":36028797018963975_u64, "requests":190, "uncapped_requests":41, "slow_requests":43, "late_requests":11, "rebases":2,
            "max_late_ns":29, "work_ns":912000000, "requested_wait_ns":321, "elapsed_wait_ns":317,
        })
    );
    assert_eq!(
        session["worker_run"],
        json!({
            "requests":177, "guest_ticks":96_875_001,
            "work_over_period":9, "work_over_two_periods":3, "work_over_four_periods":1,
            "max_work_ns":23000000, "max_work_request":17, "late_requests":7, "late_bursts":4,
            "consecutive_late":2, "longest_late_burst":3, "max_late_ns":19, "max_late_request":49,
            "rebased_late_ns":14, "remaining_late_ns":8,
        })
    );
    assert_eq!(
        session["worker_window"],
        json!({
            "guest_ns":1000000011, "work_ns":890000000, "sustained_over_budget":true,
        })
    );
    assert_eq!(
        session["input_sampling"]["keyboard"],
        json!({
            "samples":2, "superseded":1, "last_request":54, "last_wait_ns":5, "max_wait_ns":7,
            "total_wait_ns":12,
        })
    );
    assert_eq!(session["input_sampling"]["gamepads"]["samples"], 0);
    assert_eq!(session["volume"], json!({"percent":90, "muted":true}));
    assert_eq!(
        session["audio_producer"],
        json!({
            "batches":79, "dry_restarts":4, "startup_silence_frames":2400, "recovery_silence_frames":733,
            "repeated_frames":811,
            "dropped_frames":27, "peak_queued_frames":3600, "unavailable_batches":7,
        })
    );
    assert_eq!(
        session["audio_callback"],
        json!({
            "queued_frames":93, "requests":140, "low_after_pull":83, "short_pulls":12,
            "first_short_pull":{
                "pull":22, "requested_frames":512, "supplied_frames":327,
                "worker_request":17, "during_request":true,
            },
            "missing_frames":241, "failed_writes":2, "failed_write_frames":37, "trimmed_frames":15,
            "low_at_step_start":31,
        })
    );
}

#[test]
fn a_game_without_measured_shortages_reports_no_first_short_pull() {
    let mut view = home();
    view.phase = Phase::Paused;
    let queue = QueueHealth {
        queued_frames: 0,
        pulls: PullHealth::default(),
    };
    let report = Snapshot::capture(&view, queue, UI).0;
    let callback = &report["session"]["audio_callback"];
    assert_eq!(callback.get("first_short_pull"), Some(&Value::Null));
}

#[test]
fn console_choices_report_the_running_board_after_a_settings_edit() {
    let mut view = home();
    view.phase = Phase::Paused;
    view.save_board = Some(SaveBoard {
        device: SaveDevice::Eeprom,
        bytes: 512,
        source: SaveSource::Manual,
    });
    view.active_console.save = pinch64_player::SaveChip::Eeprom4k;
    view.console.save = pinch64_player::SaveChip::Sram;
    assert_eq!(
        capture(&view)["session"]["save_board"],
        json!({"device":"eeprom", "bytes":512, "source":"manual"})
    );
}

#[test]
fn board_identification_can_survive_an_open_error_but_activity_needs_a_game() {
    let mut view = home();
    view.problem = Problem::MissingSaveWithHistory;
    view.save_board = Some(SaveBoard {
        device: SaveDevice::Eeprom,
        bytes: 512,
        source: SaveSource::HeaderHint,
    });
    view.requested_expansion = Some(false);
    view.eeprom_writes_accepted = 72;
    view.eeprom_reads_busy = 13;
    view.eeprom_writes_busy = 9;
    let ui = Ui {
        renderer: "unavailable",
        graphics_api: "unavailable",
        ..UI
    };
    let report = Snapshot::capture(&view, queue(), ui).0;
    assert_eq!(report["backend"]["slint_renderer"], "unavailable");
    assert_eq!(report["backend"]["slint_graphics"], "unavailable");
    assert_eq!(report["outcome"], "error");
    assert_eq!(report["failure_category"], "missing_save_with_history");
    assert_eq!(report["session"]["requested_memory_mib"], 4);
    assert_eq!(
        report["session"]["save_board"],
        json!({
            "device":"eeprom", "bytes":512, "source":"header_hint"
        })
    );
    assert!(report["backend"].get("guest_vulkan").is_none());
    for key in [
        "audio_callback",
        "audio_producer",
        "volume",
        "worker_pacing",
        "input_sampling",
        "timing_contract",
        "timing",
        "timing_reason",
        "cpu_engine",
        "rsp_engine",
        "eeprom_activity",
        "picture_quality",
    ] {
        assert!(report["session"].get(key).is_none(), "{key}");
    }

    view.phase = Phase::Paused;
    view.problem = Problem::None;
    assert_eq!(
        capture(&view)["session"]["eeprom_activity"],
        json!({
            "writes_accepted":72, "writes_busy":9, "reads_busy":13,
        })
    );
    view.buffered_eeprom = true;
    assert_eq!(
        capture(&view)["session"]["eeprom_activity"]["buffered"],
        true
    );
    let list = pinch64_player::CheatFile::parse("[Private name]\n80003001 0064", 4 << 20);
    for codes in [0, 3] {
        view.cheats = Some(std::sync::Arc::new(pinch64_player::GameCheats {
            file: "/private/cheats.txt".into(),
            list: std::sync::Arc::new(list.clone().unwrap()),
            on: vec!["Private name".into()],
            codes,
        }));
        let report = capture(&view);
        assert_eq!(report["session"]["cheat_codes"], codes);
        assert!(!report.to_string().to_lowercase().contains("private"));
    }
}

#[test]
fn an_unverified_card_owner_remains_a_blocking_conflict_in_the_report() {
    let mut view = home();
    view.phase = Phase::Paused;
    view.save_blocked = true;
    view.conflicts = 1 << 7;
    let report = capture(&view);
    assert_eq!(report["failure_category"], "save_conflict");
    assert_eq!(
        report["session"]["save_failures"],
        json!({"game_card_owner":"conflict"})
    );
}

#[test]
fn waiting_for_a_pak_save_to_finish_is_not_a_storage_failure() {
    let mut view = home();
    view.phase = Phase::Paused;
    view.state_result = StateResult::RestartPakBusy;
    let report = capture(&view);
    assert_eq!(report["session"]["temporary_state"], "RestartPakBusy");
    assert_eq!(report["failure_category"], "none");
    assert_eq!(report["outcome"], "observed");
}

#[test]
fn state_failures_and_save_conflicts_keep_their_priority_and_each_medium() {
    let mut view = home();
    view.phase = Phase::Interrupted;
    view.conflicts = 1 << 5;
    let clock = capture(&view);
    assert_eq!(clock["outcome"], "observed");
    assert_eq!(
        clock["session"]["save_failures"],
        json!({"cartridge_clock":"conflict"})
    );

    view.save_blocked = true;
    view.writes = WriteStatus {
        full: 0b0001_0000,
        unconfirmed: 0b0100_0000,
        other: 0b1000_0000,
    };
    assert_eq!(capture(&view)["failure_category"], "write_save");
    view.problem = Problem::Renderer;
    view.state_result = StateResult::RecoverRenderer;
    let load = capture(&view);
    assert_eq!(load["failure_category"], "load_state");
    assert_eq!(load["session"]["temporary_state"], "RecoverRenderer");
    assert!(load["backend"].get("guest_vulkan").is_none());
    assert_eq!(load["session"]["picture_quality"]["reason"], "unavailable");
    view.picture = Picture::Refused;
    let refused = &capture(&view)["session"]["first_picture"];
    assert_eq!(refused, "refused_by_boot_code");
    // Only a game drawn at more than its own resolution can be drawn at less.
    view.sustained_over_budget = true;
    for (scale, refused, reason, limit) in [
        (
            1,
            false,
            "only_qualified_setting",
            "no_picture_setting_helps",
        ),
        (
            1,
            true,
            "double_resolution_refused",
            "no_picture_setting_helps",
        ),
        (2, false, "player_setting", "original_resolution_may_help"),
    ] {
        view.double_refused = refused;
        view.vulkan = Some(VulkanDevice {
            render_scale: scale,
            ..VulkanDevice::default()
        });
        let picture = &capture(&view)["session"]["picture_quality"];
        assert_eq!(picture["reason"], reason);
        assert_eq!(picture["limit"], limit);
    }
    view.vulkan = None;
    view.sustained_over_budget = false;
    view.state_result = StateResult::RestartFailed;
    assert_eq!(capture(&view)["failure_category"], "restart_game");
    view.conflicts |= 1 | (1 << 2);
    let conflict = capture(&view);
    assert_eq!(conflict["outcome"], "error");
    assert_eq!(conflict["failure_category"], "save_conflict");
    assert_eq!(
        conflict["session"]["save_failures"],
        json!({
            "cartridge":"conflict", "card_2":"conflict", "card_4":"storage_full",
            "cartridge_clock":"conflict", "game_card":"replacement_unconfirmed",
            "game_card_owner":"write_failed",
        })
    );
}

#[test]
fn only_failed_recovery_discloses_the_type_of_medium() {
    let mut view = home();
    for (recovery, expected) in [
        (Recovery::Invalid, "recovery_invalid_copy"),
        (Recovery::Occupied, "recovery_occupied"),
        (Recovery::Storage, "recovery_storage"),
        (Recovery::Unconfirmed, "recovery_unconfirmed"),
        (Recovery::InUse, "recovery_in_use"),
        (Recovery::Changed, "recovery_changed"),
    ] {
        view.recovery = recovery;
        view.card_recovery = true;
        let card = capture(&view);
        view.card_recovery = false;
        assert_eq!(card["outcome"], "error");
        assert_eq!(card["failure_category"], expected);
        assert_eq!(card["session"]["recovery_target"], "controller_pak");
        assert_eq!(capture(&view)["session"]["recovery_target"], "cartridge");
    }
    for state in [
        Recovery::Selecting,
        Recovery::MissingCard,
        Recovery::Incomplete,
        Recovery::Imported,
    ] {
        view.recovery = state;
        let report = capture(&view);
        assert_eq!(report["outcome"], "observed");
        assert!(report["session"].get("recovery_target").is_none());
    }
}

#[test]
fn digest_is_lowercase_sha256() {
    assert_eq!(
        digest(&b"abc"[..]).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn publish_the_preview_verbatim_or_leave_no_report() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("résumé.JsOn");
    let preview = "{\n    \"label\": \"ä\"\n}\n";
    assert_eq!(save(&path, ""), Err(SaveError::WriteError));
    assert_eq!(
        save(&path.with_extension("sav"), preview),
        Err(SaveError::NeedsJson)
    );
    assert_eq!(
        save(&folder.path().join("absent/report.json"), preview),
        Err(SaveError::WriteError)
    );
    save(&path, preview).unwrap();
    assert_eq!(save(&path, "{}"), Err(SaveError::AlreadyExists));
    assert_eq!(fs::read(path).unwrap(), preview.as_bytes());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn racing_exports_publish_only_the_winning_preview() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("same-name.json");
    let start = std::sync::Barrier::new(2);
    let write = |preview| {
        start.wait();
        save(&path, preview)
    };
    let first = "{\"first\":true}\n";
    let second = "{\"second\":true}\n";
    let result = std::thread::scope(|scope| {
        let other = scope.spawn(|| write(first));
        let here = write(second);
        (other.join().unwrap(), here)
    });
    let expected = match result {
        (Ok(()), Err(SaveError::AlreadyExists)) => first,
        (Err(SaveError::AlreadyExists), Ok(())) => second,
        _ => panic!("unexpected publication results {result:?}"),
    };
    assert_eq!(fs::read(path).unwrap(), expected.as_bytes());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn export_refuses_live_and_dangling_symlinks() {
    let folder = tempfile::tempdir().unwrap();
    let target = folder.path().join("original.sav");
    let path = folder.path().join("alias.json");
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert_eq!(save(&path, "{}"), Err(SaveError::AlreadyExists));
    assert!(!target.exists());
    fs::write(&target, b"original").unwrap();
    assert_eq!(save(&path, "{}"), Err(SaveError::AlreadyExists));
    assert_eq!(fs::read(&target).unwrap(), b"original");
    assert_eq!(fs::read_link(path).unwrap(), target);
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
}

#[test]
fn a_report_without_a_name_takes_a_free_one() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    std::fs::write(at("Pinch64-report.json"), "mine").unwrap();
    std::fs::create_dir(at("Pinch64-report-2.json")).unwrap();
    let name = save_in(folder.path(), "{}").unwrap();
    assert_eq!(name, "Pinch64-report-3.json");
    assert_eq!(std::fs::read_to_string(at(&name)).unwrap(), "{}");
    let mine = std::fs::read_to_string(at("Pinch64-report.json")).unwrap();
    assert_eq!(mine, "mine");
    let gone = save_in(&at("absent"), "{}");
    assert_eq!(gone, Err(SaveError::WriteError));
}
