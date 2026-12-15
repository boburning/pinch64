#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare Qt player diagnostics in capture order, relative to the first.

Use PINCH64_INPUT_DIGEST=1 and fresh, uninterrupted runs through the same
request. Independently match game, starting progress, host, cache, RSP and
guest outputs. A comparison reports observations, never a qualification.
"""
import argparse
import json
from pathlib import Path
import re
import sys


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique_keys(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate JSON field")
    return result


def invalid_number(_):
    raise ValueError("non-finite JSON number")


def counters(section, names):
    values = {}
    for name in names.split():
        value = section[name]
        require(type(value) is int and 0 <= value < 2**63, f"invalid counter {name}")
        values[name] = value
    return values


def sample(report):
    """Separate private matching inputs from the numeric observations we emit."""
    require(report["scope"] == "pinch64-qt-player" and type(report["schema"]) is int
            and report["schema"] == 1, "expected a Qt player schema 1 report")
    session, build, backend = report["session"], report["build"], report["backend"]
    require(report["outcome"] == "observed" and report["failure_category"] == "none"
            and session["phase"] in ("Playing", "Paused") and session["save_blocked"] is False
            and "save_failures" not in session and session["temporary_state"] == "Idle",
            "expected an uninterrupted session without errors")
    for name, digest in (("executable_sha256", build["executable_sha256"]),
                         ("input_sha256 (set PINCH64_INPUT_DIGEST=1)", session.get("input_sha256"))):
        require(isinstance(digest, str) and re.fullmatch("[0-9a-f]{64}", digest), f"invalid {name}")

    device = backend["guest_vulkan"]
    for value in (build["architecture"], build["qt_runtime"], backend["window_system"],
                  backend["configured_guest_renderer"], backend["qt_graphics"],
                  device["device_type"], device["rdram"]):
        require(isinstance(value, str) and value, "missing build or backend identity")
    counters(device, "vendor_id device_id driver_id driver_version api_version")
    for key in ("controller_modes", "requested_paks", "active_paks"):
        ports = session[key]
        require(isinstance(ports, list) and len(ports) == 4
                and all(isinstance(p, str) and p for p in ports), f"invalid {key}")
    require(type(session["expansion_conflict"]) is bool
            and session["active_memory_mib"] in (4, 8)
            and session["requested_memory_mib"] in (4, 8, None), "invalid memory settings")
    require(session["cartridge_save"] is ("save_board" in session), "inconsistent save board")
    if "save_board" in session:
        board = session["save_board"]
        require(board["device"] in ("eeprom", "sram", "flashram")
                and board["source"] in ("header_hint", "homebrew"), "invalid save board")
        counters(board, "bytes")
        if board["device"] == "eeprom":
            counters(session["eeprom_activity"], "writes_accepted writes_busy reads_busy")

    pacing = counters(session["worker_pacing"], "requests late_requests max_late_ns rebases "
                      "work_ns requested_wait_ns elapsed_wait_ns")
    require(pacing["requests"] > 0 and pacing["requests"] >= pacing["late_requests"] >= pacing["rebases"]
            and bool(pacing["max_late_ns"]) == bool(pacing["late_requests"]), "invalid worker pacing")
    window = session["worker_window"]
    interval = counters(window, "guest_ns work_ns")
    require(interval["guest_ns"] >= 1_000_000_000 and 0 < interval["work_ns"] <= pacing["work_ns"]
            and type(window["sustained_over_budget"]) is bool, "invalid completed worker window")

    audio = counters(session["audio_producer"], "batches unavailable_batches dry_restarts "
                     "startup_silence_frames recovery_silence_frames dropped_frames peak_queued_frames")
    pulls = counters(session["audio_callback"], "requests short_pulls low_after_pull missing_frames "
                     "failed_writes failed_write_frames low_at_step_start")
    if "trimmed_frames" in session["audio_callback"]:
        pulls.update(counters(session["audio_callback"], "trimmed_frames"))
    require(audio["batches"] and pulls["requests"], "no active audio demand")
    short = pulls["short_pulls"]
    require(short <= pulls["low_after_pull"] <= pulls["requests"]
            and short <= pulls["missing_frames"] and bool(short) == bool(pulls["missing_frames"])
            and audio["recovery_silence_frames"] <= short * audio["peak_queued_frames"],
            "inconsistent audio demand")

    # Every guest batch is either processed or skipped while unavailable.
    # Keep shortages, queued recovery silence and write failures separate.
    matched = {
        "architecture": build["architecture"], "qt_runtime": build["qt_runtime"],
        "backend": backend, "phase": session["phase"], "input_sha256": session["input_sha256"],
        "requests": pacing.pop("requests"), "last_window_guest_ns": interval["guest_ns"],
        "guest_audio_batches": audio["batches"] + audio["unavailable_batches"],
        "save_board": session.get("save_board"), "eeprom_activity": session.get("eeprom_activity"),
    }
    for key in ("controller_modes", "requested_paks", "active_paks",
                "requested_memory_mib", "active_memory_mib", "expansion_conflict"):
        matched[key] = session[key]
    pulls["callback_requests"] = pulls.pop("requests")
    metrics = {**pacing, **audio, **pulls, "last_window_work_ns": interval["work_ns"]}

    if "native_cpu" in session:
        cpu = counters(session["native_cpu"], "native_retired reference_retired entries "
                       "zero_retirement_entries compiled_regions compiled_bytes compilation_ns "
                       "reused_blocks reused_retired")
        productive = cpu["entries"] - cpu["zero_retirement_entries"]
        require(0 <= productive <= cpu["native_retired"]
                and bool(productive) == bool(cpu["native_retired"])
                and not cpu["reused_blocks"] and not cpu["reused_retired"],
                "inconsistent or reused native execution")
        metrics.update(cpu)
    return matched, {
        "executable_sha256": build["executable_sha256"],
        "sustained_over_budget": window["sustained_over_budget"],
        "counters": metrics,
    }


def compare(paths):
    samples = []
    retired = None
    native_by_build = {}
    trims_by_build = {}
    for number, path in enumerate(paths, 1):
        try:
            report = json.loads(path.read_bytes(), object_pairs_hook=unique_keys,
                                parse_constant=invalid_number)
            matched, run = sample(report)
            if not samples:
                baseline = matched
            for key, value in matched.items():
                require(json.dumps(value, sort_keys=True, allow_nan=False)
                        == json.dumps(baseline[key], sort_keys=True, allow_nan=False),
                        f"{key} differs from first report")
            metrics = run["counters"]
            # Native CPU support is compiled into the player. A repeated build
            # must report it consistently, even with no generated retirements.
            native = "native_retired" in metrics
            require(native_by_build.setdefault(run["executable_sha256"], native) == native,
                    "native CPU evidence changed for the same executable")
            # Earlier players did not expose a backlog trim counter.
            trims = "trimmed_frames" in metrics
            require(trims_by_build.setdefault(run["executable_sha256"], trims) == trims,
                    "trim counter availability changed for the same executable")
            if native:
                total = metrics["native_retired"] + metrics["reference_retired"]
                require(total and retired in (None, total), "zero or mismatched CPU retirement total")
                retired = total
            if samples:
                first = samples[0]["counters"]
                run["delta_from_first"] = {k: v - first[k] for k, v in metrics.items() if k in first}
            samples.append(run)
        except KeyError as error:
            sys.exit(f"report {number}: missing {error.args[0]}")
        except (OSError, TypeError, AttributeError, UnicodeError, json.JSONDecodeError, RecursionError):
            sys.exit(f"report {number}: unreadable or invalid Qt player report")
        except ValueError as error:
            sys.exit(f"report {number}: {error}")
    return {
        "scope": "Qt worker and queue counters only. Verify game, guest output and playback separately.",
        "requests": baseline["requests"], "guest_audio_batches": baseline["guest_audio_batches"],
        "last_window_guest_ns": baseline["last_window_guest_ns"], "samples": samples,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("runs", nargs="+", type=Path)
    args = parser.parse_args()
    print(json.dumps(compare([args.baseline, *args.runs]), indent=2))


if __name__ == "__main__":
    main()
