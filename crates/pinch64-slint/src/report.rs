// SPDX-License-Identifier: GPL-3.0-or-later

//! Deliberate, local diagnostics. Capture only the fields shown in the
//! preview. In particular, never serialize an entire player observation.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::OnceLock;

use pinch64_player::{
    Engine, EngineChoice, InputSampling, Observation, PakChoice, PakPreference, Phase, Picture,
    Presence, Problem, QueueHealth, Recovery, SaveDevice, SaveFault, SaveMedium, SaveSource,
    StateResult, VulkanDevice,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::updates;

#[cfg(test)]
mod tests;

/// Labels observed by the adapter, with "unavailable" for missing facts.
/// Never copy a backend request, device name or driver string here.
#[derive(Clone, Copy)]
pub struct Ui {
    pub window_system: &'static str,
    pub backend: &'static str,
    pub renderer: &'static str,
    pub graphics_api: &'static str,
}

/// Own only the bounded, shareable fields. The caller can release the UI
/// borrow before sending this to a background thread.
pub struct Snapshot(Value);

impl Snapshot {
    /// Sample Player::audio_queue once at the user's request, independently
    /// of the most recent worker publication.
    pub fn capture(view: &Observation, queue: QueueHealth, ui: Ui) -> Self {
        let mut backend = json!({
            "window_system": ui.window_system,
            "slint_backend": ui.backend,
            "slint_renderer": ui.renderer,
            "slint_graphics": ui.graphics_api,
            "configured_guest_renderer": "parallel-rdp-vulkan",
        });
        if view.phase == Phase::Home
            && view.problem == Problem::Renderer
            && let Some(reason) = view.renderer_refusal
        {
            backend["guest_refusal"] = json!(reason);
        }
        let primary = view.requested_paks[0];
        let mut session = json!({
            "phase": match view.phase {
                Phase::Home => "Home",
                Phase::Playing => "Playing",
                Phase::Paused => "Paused",
                Phase::Interrupted => "Interrupted",
            },
            "controller_modes": view.presence.map(|presence| match presence {
                Presence::Auto => "Auto",
                Presence::Connected => "Connected",
                Presence::Empty => "Empty",
            }),
            "requested_paks": view.requested_paks.map(|preference| match preference {
                PakPreference::Auto => "AutoPak",
                PakPreference::Manual(pak) => pak_name(pak),
            }),
            "requested_controller_pak": primary == PakPreference::Manual(PakChoice::Controller),
            "requested_rumble_pak": primary == PakPreference::Manual(PakChoice::Rumble),
            "requested_memory_mib": view.requested_expansion.map(memory_mib),
            "save_blocked": view.save_blocked,
            "primary_controller_pause": view.controller_pause_available,
        });
        // The board can be known even when opening progress failed at Home.
        if let Some(board) = view.save_board {
            session["save_board"] = json!({
                "device": match board.device {
                    SaveDevice::Eeprom => "eeprom",
                    SaveDevice::Sram => "sram",
                    SaveDevice::FlashRam(_) => "flashram",
                },
                "bytes": board.bytes,
                "source": match board.source {
                    SaveSource::Homebrew => "homebrew",
                    SaveSource::HeaderHint => "header_hint",
                    SaveSource::Manual => "manual",
                },
            });
        }
        if view.phase != Phase::Home {
            if let Some(device) = view.vulkan.filter(|v| v.api_version != 0) {
                backend["guest_vulkan"] = guest_vulkan(device);
            }
            active_session(&mut session, view);
            audio(&mut session, view, queue);
            worker(&mut session, view);
        }

        let failure = if let Some(category) = recovery_failure(view.recovery) {
            session["recovery_target"] = json!(if view.card_recovery {
                "controller_pak"
            } else {
                "cartridge"
            });
            category
        } else {
            failure_category(view)
        };
        Self(json!({
            "schema": 1,
            "scope": "pinch64-slint-player",
            "build": {
                "architecture": std::env::consts::ARCH,
                "slint_version": env!("PINCH64_SLINT_VERSION"),
            },
            "backend": backend,
            "outcome": if failure == "none" { "observed" } else { "error" },
            "failure_category": failure,
            "session": session,
        }))
    }

    /// Hash the running binary once, on the first preview, and look whether
    /// its package names it. What can't be read stays null even if an update
    /// later replaces the executable path.
    pub fn render(mut self) -> String {
        static EXECUTABLE: OnceLock<Option<String>> = OnceLock::new();
        let hash = EXECUTABLE.get_or_init(|| executable_sha256().ok());
        self.0["build"]["executable_sha256"] = json!(hash);
        static COMMIT: OnceLock<Option<String>> = OnceLock::new();
        let commit = COMMIT
            .get_or_init(|| updates::commit_of(&std::env::current_exe().ok()?, hash.as_deref()?));
        self.0["build"]["commit"] = json!(commit);
        format!("{:#}\n", self.0)
    }
}

fn memory_mib(expansion: bool) -> u8 {
    if expansion { 8 } else { 4 }
}

fn pak_name(pak: PakChoice) -> &'static str {
    match pak {
        PakChoice::NoPak => "NoPak",
        PakChoice::Controller => "ControllerPak",
        PakChoice::Rumble => "RumblePak",
        PakChoice::GameCard => "GameCard",
        PakChoice::Transfer => "TransferPak",
        PakChoice::Mouse => "Mouse",
        PakChoice::Voice => "Voice",
    }
}

fn guest_vulkan(device: VulkanDevice) -> Value {
    json!({
        "api_version": device.api_version,
        "vendor_id": device.vendor_id,
        "device_id": device.device_id,
        "device_type": match device.device_type {
            0 => "other",
            1 => "integrated_gpu",
            2 => "discrete_gpu",
            3 => "virtual_gpu",
            4 => "cpu",
            _ => "unknown",
        },
        "driver_id": device.driver_id,
        "driver_version": device.driver_version,
        "rdram": if device.rdram_imported { "imported" } else { "mirrored" },
        "profile": device.profile,
    })
}

fn active_session(session: &mut Value, view: &Observation) {
    for (medium, fault) in view.save_failures() {
        let name = match medium {
            SaveMedium::Cartridge => "cartridge".to_owned(),
            SaveMedium::Card(number) => format!("card_{number}"),
            SaveMedium::Clock => "cartridge_clock".to_owned(),
            SaveMedium::GameCard => "game_card".to_owned(),
            SaveMedium::GameCardOwner => "game_card_owner".to_owned(),
            SaveMedium::GameBoy(controller) => format!("game_boy_{controller}"),
        };
        let reason = match fault {
            SaveFault::Conflict => "conflict",
            SaveFault::Full => "storage_full",
            SaveFault::Unconfirmed => "replacement_unconfirmed",
            SaveFault::Write => "write_failed",
        };
        session["save_failures"][name] = json!(reason);
    }
    if view
        .save_board
        .is_some_and(|board| board.device == SaveDevice::Eeprom)
    {
        session["eeprom_activity"] = json!({
            "writes_accepted": view.eeprom_writes_accepted,
            "writes_busy": view.eeprom_writes_busy,
            "reads_busy": view.eeprom_reads_busy,
        });
        if view.buffered_eeprom {
            session["eeprom_activity"]["buffered"] = json!(true);
        }
    }

    if let Some(cheats) = &view.cheats {
        session["cheat_codes"] = json!(cheats.codes);
    }
    session["active_paks"] = json!(view.installed_paks.map(pak_name));
    session["active_controller_pak"] = json!(view.installed_paks[0] == PakChoice::Controller);
    session["active_rumble_pak"] = json!(view.installed_paks[0] == PakChoice::Rumble);
    session["expansion_conflict"] = json!(view.expansion_conflict);
    session["active_memory_mib"] = json!(memory_mib(view.expansion_active));
    session["changed_boot_code"] = json!(view.changed_boot_code);
    session["short_fields"] = json!(view.short_fields);
    session["cartridge_save"] = json!(view.save_board.is_some());
    session["temporary_state"] = json!(match view.state_result {
        StateResult::Idle => "Idle",
        StateResult::Captured => "Captured",
        StateResult::Loaded => "Loaded",
        StateResult::LoadedOtherVersion => "LoadedOtherVersion",
        StateResult::Undone => "Undone",
        StateResult::CaptureUnavailable => "CaptureUnavailable",
        StateResult::SavePending => "SavePending",
        StateResult::ProtectProgress => "ProtectProgress",
        StateResult::LoadFailed => "LoadFailed",
        StateResult::RecoverRenderer => "RecoverRenderer",
        StateResult::Recovered => "Recovered",
        StateResult::ProtectControllerPak => "ProtectControllerPak",
        StateResult::DifferentPaks => "DifferentPaks",
        StateResult::TakePakOut => "TakePakOut",
        StateResult::OtherVersion => "OtherVersion",
        StateResult::OtherMemory => "OtherMemory",
        StateResult::Unreadable => "Unreadable",
        StateResult::WentWrong => "WentWrong",
        StateResult::Unnoted => "Unnoted",
        StateResult::OtherGame => "OtherGame",
        StateResult::SaveUndone => "SaveUndone",
        StateResult::SaveRedone => "SaveRedone",
        StateResult::SlotChanged => "SlotChanged",
        StateResult::EarlierUnreadable => "EarlierUnreadable",
        StateResult::SlotTaken => "SlotTaken",
        StateResult::SlotFailed => "SlotFailed",
        StateResult::SlotProtected => "SlotProtected",
        StateResult::Protected => "Protected",
        StateResult::Unprotected => "Unprotected",
        StateResult::Renamed => "Renamed",
        StateResult::Restarted => "Restarted",
        StateResult::RestartPakBusy => "RestartPakBusy",
        StateResult::RestartFailed => "RestartFailed",
    });
    session["first_picture"] = json!(match view.picture {
        Picture::Shown => "shown",
        Picture::Starting => "starting",
        Picture::Missing => "missing",
        Picture::Refused => "refused_by_boot_code",
    });
    session["flat_shape"] = json!(view.wider_view.map(|v| v.enabled && v.flat_shape));
    session["wider_view"] = json!(view.wider_view.map(|v| v.enabled));
    let scale = view.vulkan.map(|v| v.render_scale).filter(|&s| s > 0);
    session["picture_quality"] = json!({
        "mode": "fixed",
        "scale": scale,
        "reason": match scale {
            Some(1) if view.double_refused => "double_resolution_refused",
            Some(1) => "only_qualified_setting",
            Some(_) => "player_setting",
            None => "unavailable",
        },
        "limit": view.sustained_over_budget.then_some(match scale {
            Some(2..) => "original_resolution_may_help",
            _ => "no_picture_setting_helps",
        }),
    });
}

fn audio(session: &mut Value, view: &Observation, queue: QueueHealth) {
    session["volume"] = json!({
        "percent": view.volume.level(),
        "muted": view.volume.muted(),
    });
    let audio = view.audio_health;
    session["audio_producer"] = json!({
        "batches": audio.batches,
        "dry_restarts": audio.dry_restarts,
        "startup_silence_frames": audio.startup_silence_frames,
        "recovery_silence_frames": audio.recovery_silence_frames,
        "repeated_frames": audio.repeated_frames,
        "dropped_frames": audio.dropped_frames,
        "peak_queued_frames": audio.peak_frames,
        "unavailable_batches": audio.unavailable_batches,
    });
    let pulls = queue.pulls;
    session["audio_callback"] = json!({
        "queued_frames": queue.queued_frames,
        "requests": pulls.requests,
        "low_after_pull": pulls.low_after_pull,
        "short_pulls": pulls.short_pulls,
        "missing_frames": pulls.missing_frames,
        "first_short_pull": pulls.first_short_pull.map(|short| json!({
            "pull": short.pull,
            "requested_frames": short.requested_frames,
            "supplied_frames": short.supplied_frames,
            "worker_request": short.worker_request,
            "during_request": short.during_request,
        })),
        "failed_writes": pulls.failed_writes,
        "failed_write_frames": pulls.failed_write_frames,
        "trimmed_frames": pulls.trimmed_frames,
        "low_at_step_start": audio.low_at_step_start,
    });
}

fn sampling(stats: InputSampling) -> Value {
    json!({
        "samples": stats.samples,
        "superseded": stats.superseded,
        "last_request": stats.last_request,
        "last_wait_ns": stats.last_wait_ns,
        "max_wait_ns": stats.max_wait_ns,
        "total_wait_ns": stats.total_wait_ns,
    })
}

fn worker(session: &mut Value, view: &Observation) {
    let running = view.engine.map_or(Engine::Exact, |engine| engine.running);
    let chosen = view.engine.map(|engine| engine.chosen);
    let requested = chosen.map_or(Engine::Exact, EngineChoice::engine);
    let profile = running.timing_profile();
    session["timing_contract"] = json!(profile.name);
    session["timing"] = json!({
        "requested": requested.timing_profile(),
        "running": profile,
        "last_restore": view.engine.and_then(|engine| engine.last_restore).map(|saved| json!({
            "profile": saved.timing_profile(),
            "matches_request": saved == requested,
        })),
    });
    session["timing_reason"] = json!(match chosen {
        None => "unavailable",
        Some(chosen) if chosen.engine() != running => "not_switched",
        Some(EngineChoice::Forced(_)) => "developer",
        Some(EngineChoice::Default(_)) => "default",
    });
    // The accurate engine interprets every instruction.
    let compiles = running == Engine::Fast && pinch64_player::COMPILES_CPU;
    session["cpu_engine"] = json!(if compiles { "native" } else { "reference" });
    session["rsp_engine"] = json!(match view.native_rsp {
        Some(true) => "native",
        Some(false) => "reference",
        None => "unavailable",
    });
    // Its pace includes waiting for the other players.
    session["room"] = json!(view.room.is_some());
    if let Some(digest) = view.input_digest {
        session["input_sha256"] = json!(hex(&digest));
    }
    session["input_sampling"] = json!({
        "keyboard": sampling(view.keyboard_sampling),
        "gamepads": sampling(view.gamepad_sampling),
    });
    let pacing = view.pacing_health;
    session["worker_pacing"] = json!({
        "requests": pacing.requests,
        "uncapped_requests": pacing.uncapped_requests,
        "slow_requests": pacing.slow_requests,
        "timeline": view.revision.timeline,
        "guest_ticks": view.guest_ticks,
        "late_requests": pacing.late_requests,
        "rebases": pacing.rebases,
        "max_late_ns": pacing.max_late_ns,
        "work_ns": pacing.work_ns,
        "requested_wait_ns": pacing.requested_wait_ns,
        "elapsed_wait_ns": pacing.elapsed_wait_ns,
    });
    let run = view.worker_run;
    if run.requests != 0 {
        session["worker_run"] = json!({
            "requests": run.requests,
            "guest_ticks": run.guest_ticks,
            "work_over_period": run.work_over_period,
            "work_over_two_periods": run.work_over_two_periods,
            "work_over_four_periods": run.work_over_four_periods,
            "max_work_ns": run.max_work_ns,
            "max_work_request": run.max_work_request,
            "late_requests": run.late_requests,
            "late_bursts": run.late_bursts,
            "consecutive_late": run.consecutive_late,
            "longest_late_burst": run.longest_late_burst,
            "max_late_ns": run.max_late_ns,
            "max_late_request": run.max_late_request,
            "rebased_late_ns": run.rebased_late_ns,
            "remaining_late_ns": run.remaining_late_ns,
        });
    }
    if view.window_guest_ns != 0 {
        session["worker_window"] = json!({
            "guest_ns": view.window_guest_ns,
            "work_ns": view.window_work_ns,
            "sustained_over_budget": view.sustained_over_budget,
        });
    }
}

fn recovery_failure(recovery: Recovery) -> Option<&'static str> {
    match recovery {
        Recovery::Invalid => Some("recovery_invalid_copy"),
        Recovery::Occupied => Some("recovery_occupied"),
        Recovery::Storage => Some("recovery_storage"),
        Recovery::Unconfirmed => Some("recovery_unconfirmed"),
        Recovery::InUse => Some("recovery_in_use"),
        Recovery::Changed => Some("recovery_changed"),
        Recovery::None
        | Recovery::Selecting
        | Recovery::Imported
        | Recovery::MissingCard
        | Recovery::Incomplete => None,
    }
}

fn failure_category(view: &Observation) -> &'static str {
    if view.blocking_save_conflict() {
        return "save_conflict";
    }
    match view.state_result {
        StateResult::RestartFailed => return "restart_game",
        StateResult::LoadFailed | StateResult::RecoverRenderer => return "load_state",
        _ => {}
    }
    match view.problem {
        Problem::None if view.save_blocked => "write_save",
        Problem::None => "none",
        Problem::ReadGame => "read_game",
        Problem::Boot => "boot",
        Problem::Renderer | Problem::NoGraphicsDriver | Problem::OptionalExpansionRenderer => {
            "renderer"
        }
        Problem::GameStopped => "game_stopped",
        Problem::ReadSave => "read_save",
        Problem::WriteSave => "write_save",
        Problem::GameInUse => "game_in_use",
        Problem::Worker => "worker",
        Problem::ReadControllerPak => "read_controller_pak",
        Problem::ControllerPakInUse => "controller_pak_in_use",
        Problem::ReadArchive => "read_archive",
        Problem::UnsupportedArchive => "unsupported_archive",
        Problem::ArchiveLimit => "content_limit",
        Problem::ArchiveNoGame => "archive_no_game",
        Problem::ReadPatch => "read_patch",
        Problem::OtherPatch => "other_patch",
        Problem::ReadCheats => "read_cheats",
        Problem::CheatLine(_) => "cheat_line",
        Problem::NoCheats => "no_cheats",
        Problem::OtherCheats => "other_cheats",
        Problem::CheatCopy => "cheat_copy",
        Problem::CheatSaves => "cheat_saves",
        Problem::ArchiveChanged => "archive_changed",
        Problem::SwitchChanged => "switch_changed",
        Problem::UnmatchedSave => "unmatched_save",
        Problem::SaveSize => "save_size",
        Problem::MissingCard => "missing_card",
        Problem::CardConflict => "card_conflict",
        Problem::UnreadableCardBinding => "unreadable_card_binding",
        Problem::BufferedEepromUnavailable => "buffered_eeprom_unavailable",
        Problem::GameCardUnavailable => "game_card_unavailable",
        Problem::GameCardDriveFull => "game_card_drive_full",
        Problem::MissingSaveWithHistory => "missing_save_with_history",
        Problem::MissingCardWithHistory => "missing_card_with_history",
        Problem::MissingGameBoy => "missing_game_boy",
        Problem::ChangedGameBoy => "changed_game_boy",
        Problem::TransferPortEmpty => "transfer_port_empty",
        Problem::ReadGameBoy => "read_game_boy",
        Problem::GameBoyInUse => "game_boy_in_use",
        Problem::Room(_) => "room",
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn executable_sha256() -> io::Result<String> {
    #[cfg(target_os = "linux")]
    let file = File::open("/proc/self/exe")?;
    #[cfg(not(target_os = "linux"))]
    let file = File::open(std::env::current_exe()?)?;
    digest(file)
}

fn digest(mut input: impl Read) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(hex(&hash.finalize()));
        }
        hash.update(&buffer[..count]);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveError {
    NeedsJson,
    AlreadyExists,
    WriteError,
}

/// Save in a folder under a name that is free there, for a player who can't
/// type one, and return that name.
pub fn save_in(folder: &Path, preview: &str) -> Result<String, SaveError> {
    for number in 1..1000 {
        let name = match number {
            1 => "Pinch64-report.json".to_owned(),
            _ => format!("Pinch64-report-{number}.json"),
        };
        match save(&folder.join(&name), preview) {
            Err(SaveError::AlreadyExists) => {}
            result => return result.map(|()| name),
        }
    }
    Err(SaveError::WriteError)
}

/// Publish exactly the previewed bytes, even if the observation has changed
/// while the user chose a destination. Never reopen the destination to write.
pub fn save(path: &Path, preview: &str) -> Result<(), SaveError> {
    if preview.is_empty() {
        return Err(SaveError::WriteError);
    }
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_none_or(|s| !s.eq_ignore_ascii_case("json"))
    {
        return Err(SaveError::NeedsJson);
    }

    let parent = path.parent().ok_or(SaveError::WriteError)?;
    let mut staged = tempfile::Builder::new()
        .prefix(".pinch64-report-")
        .tempfile_in(parent)
        .map_err(|_| SaveError::WriteError)?;
    staged
        .write_all(preview.as_bytes())
        .and_then(|()| staged.as_file().sync_all())
        .map_err(|_| SaveError::WriteError)?;
    staged.persist_noclobber(path).map(|_| ()).map_err(|error| {
        if error.error.kind() == io::ErrorKind::AlreadyExists || path.symlink_metadata().is_ok() {
            SaveError::AlreadyExists
        } else {
            SaveError::WriteError
        }
    })
}
