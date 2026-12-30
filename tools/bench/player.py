#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare sessions from one player or measure a run between paused reports.

For separate sessions use PINCH64_INPUT_DIGEST=1 and match the final request.
For one interval use --qpc with independent clock markers. Verify game,
starting progress, host, cache, guest outputs and audibility separately.
"""
import argparse
import json
from pathlib import Path
import re
import runpy
import sys

GUEST_RATE = 93_750_000
MAX_CATCH_UP_NS = 267_000_000  # Pacer::MAX_CATCH_UP in pinch64-host
EEPROM_COUNTS = "writes_accepted writes_busy reads_busy"
QT = "pinch64-qt-player"
SLINT = "pinch64-slint-player"
profile_name = runpy.run_path(str(Path(__file__).with_name("route_compare.py")))["profile_name"]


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


def slint_timing(session):
    """Only the fixed guest profiles and a successful restore can appear in this object."""
    if "timing" not in session:
        return None  # An older observation cannot establish a version.
    timing = session["timing"]
    require(isinstance(timing, dict) and timing.keys() == {"requested", "running", "last_restore"},
            "invalid timing observation")
    # The reader can recognize several builds, but the player runs one
    # version of each engine and refuses other versions before loading.
    profiles = {}

    def check(profile):
        name = profile_name(profile)
        require(profiles.setdefault(name, profile) == profile, "inconsistent timing profile versions")
        return name

    requested = check(timing["requested"])
    running = check(timing["running"])
    restored = timing["last_restore"]
    reason = session["timing_reason"]
    require(running == session["timing_contract"]
            and reason in ("room", "developer", "default", "not_switched")
            and (reason == "not_switched") == (requested != running)
            and (reason != "room" or (running == "exact" and restored is None)),
            "inconsistent timing observation")
    if restored is not None:
        require(isinstance(restored, dict) and restored.keys() == {"profile", "matches_request"},
                "invalid timing of last restore")
        check(restored["profile"])
        require(restored["matches_request"] is (restored["profile"] == timing["requested"]),
                "inconsistent timing of last restore")
    return timing


def slint_setup(backend, session):
    """Only compare observations with an identified native presentation path."""
    renderer, graphics = backend["slint_renderer"], backend["slint_graphics"]
    require(backend["window_system"] in ("win32", "x11", "wayland")
            and backend["slint_backend"] == "winit"
            and ((renderer == "software" and graphics == "software")
                 or (renderer == "femtovg-wgpu" and graphics in ("vulkan", "dx12", "metal", "gl"))),
            "unavailable or inconsistent Slint presentation backend")
    device = backend["guest_vulkan"]
    require(backend["configured_guest_renderer"] == "parallel-rdp-vulkan"
            and (device["api_version"] >> 22) & 0x7f
            and device["rdram"] in ("imported", "mirrored"), "missing guest Vulkan observation")
    require(session["cpu_engine"] == "reference", "unexpected CPU engine")
    require(session["rsp_engine"] in ("native", "reference"), "missing RSP engine evidence")
    picture = session["picture_quality"]
    require(picture["mode"] == "fixed" and type(picture["scale"]) is int and picture["scale"] in (1, 2),
            "invalid picture scale")
    # The engine, selected RSP path and effective guest render scale must stay fixed.
    return {"engine": session.get("timing_contract", "exact"), "timing": slint_timing(session),
            "rsp_engine": session["rsp_engine"], "render_scale": picture["scale"]}


def observation(report):
    scope = report["scope"]
    require(scope in (QT, SLINT) and type(report["schema"]) is int and report["schema"] == 1,
            "expected a Slint or Qt player schema 1 report")
    session, build, backend = report["session"], report["build"], report["backend"]
    require(report["outcome"] == "observed" and report["failure_category"] == "none"
            and session["phase"] in ("Playing", "Paused") and session["save_blocked"] is False
            and "save_failures" not in session and session["temporary_state"] == "Idle",
            "expected an uninterrupted session without errors")
    digest = build["executable_sha256"]
    require(isinstance(digest, str) and re.fullmatch("[0-9a-f]{64}", digest), "invalid executable_sha256")

    device = backend["guest_vulkan"]
    version = build["slint_version"] if scope == SLINT else build["qt_runtime"]
    graphics = backend["slint_graphics"] if scope == SLINT else backend["qt_graphics"]
    for value in (build["architecture"], version, backend["window_system"],
                  backend["configured_guest_renderer"], graphics,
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
            counters(session["eeprom_activity"], EEPROM_COUNTS)

    pacing = counters(session["worker_pacing"], "requests late_requests max_late_ns rebases "
                      "work_ns requested_wait_ns elapsed_wait_ns")
    require(pacing["requests"] > 0 and pacing["requests"] >= pacing["late_requests"] >= pacing["rebases"]
            and bool(pacing["max_late_ns"]) == bool(pacing["late_requests"]), "invalid worker pacing")

    audio = counters(session["audio_producer"], "batches unavailable_batches dry_restarts "
                     "startup_silence_frames recovery_silence_frames dropped_frames peak_queued_frames")
    if "repeated_frames" in session["audio_producer"]:
        audio.update(counters(session["audio_producer"], "repeated_frames"))
    pulls = counters(session["audio_callback"], "requests short_pulls low_after_pull missing_frames "
                     "failed_writes failed_write_frames low_at_step_start")
    if scope == SLINT or "trimmed_frames" in session["audio_callback"]:
        pulls.update(counters(session["audio_callback"], "trimmed_frames"))
    short = pulls["short_pulls"]
    require(short <= pulls["low_after_pull"] <= pulls["requests"]
            and short <= pulls["missing_frames"] and bool(short) == bool(pulls["missing_frames"])
            and audio["recovery_silence_frames"] <= short * audio["peak_queued_frames"],
            "inconsistent audio demand")

    matched = {
        "scope": scope, "architecture": build["architecture"], "toolkit_version": version,
        "backend": backend, "phase": session["phase"], "save_board": session.get("save_board"),
    }
    if scope == SLINT:
        require(version != "unavailable", "missing Slint version")
        matched.update(slint_setup(backend, session))
    for key in ("controller_modes", "requested_paks", "active_paks",
                "requested_memory_mib", "active_memory_mib", "expansion_conflict"):
        matched[key] = session[key]
    pulls["callback_requests"] = pulls.pop("requests")
    return matched, pacing, audio, pulls


def sample(report):
    """Separate private matching inputs from the numeric observations we emit."""
    matched, pacing, audio, pulls = observation(report)
    if matched.get("timing"):
        require(matched["timing"]["last_restore"] is None, "expected a session without a state restore")
    session = report["session"]
    digest = session.get("input_sha256")
    require(isinstance(digest, str) and re.fullmatch("[0-9a-f]{64}", digest),
            "invalid input_sha256 (set PINCH64_INPUT_DIGEST=1)")
    window = session["worker_window"]
    interval = counters(window, "guest_ns work_ns")
    require(interval["guest_ns"] >= 1_000_000_000 and 0 < interval["work_ns"] <= pacing["work_ns"]
            and type(window["sustained_over_budget"]) is bool, "invalid completed worker window")
    require(audio["batches"] and pulls["callback_requests"], "no active audio demand")
    # Every guest batch is processed or skipped while unavailable.
    matched.update(input_sha256=digest, requests=pacing.pop("requests"),
                   last_window_guest_ns=interval["guest_ns"],
                   guest_audio_batches=audio["batches"] + audio["unavailable_batches"],
                   eeprom_activity=session.get("eeprom_activity"))
    if matched["scope"] == SLINT:
        matched.update(counters(session["worker_pacing"], "guest_ticks"))
    metrics = {**pacing, **audio, **pulls, "last_window_work_ns": interval["work_ns"]}

    return matched, {
        "executable_sha256": report["build"]["executable_sha256"],
        "sustained_over_budget": window["sustained_over_budget"],
        "counters": metrics,
    }


def read(path, number):
    try:
        return json.loads(path.read_bytes(), object_pairs_hook=unique_keys, parse_constant=invalid_number)
    except (OSError, ValueError, RecursionError):
        sys.exit(f"report {number}: unreadable or invalid player report")


def compare(paths):
    samples = []
    trims_by_build = {}
    for number, path in enumerate(paths, 1):
        try:
            matched, run = sample(read(path, number))
            if not samples:
                baseline = matched
            for key, value in matched.items():
                require(json.dumps(value, sort_keys=True, allow_nan=False)
                        == json.dumps(baseline[key], sort_keys=True, allow_nan=False),
                        f"{key} differs from first report")
            metrics = run["counters"]
            # Earlier players did not expose a backlog trim counter.
            trims = "trimmed_frames" in metrics
            require(trims_by_build.setdefault(run["executable_sha256"], trims) == trims,
                    "trim counter availability changed for the same executable")
            if samples:
                first = samples[0]["counters"]
                run["delta_from_first"] = {k: v - first[k] for k, v in metrics.items() if k in first}
            samples.append(run)
        except KeyError as error:
            sys.exit(f"report {number}: missing {error.args[0]}")
        except (OSError, TypeError, AttributeError, UnicodeError, json.JSONDecodeError, RecursionError):
            sys.exit(f"report {number}: unreadable or invalid player report")
        except ValueError as error:
            sys.exit(f"report {number}: {error}")
    toolkit = "Slint" if baseline["scope"] == SLINT else "Qt"
    return {
        **({"timing": baseline["timing"]} if baseline["scope"] == SLINT else {}),
        "scope": f"{toolkit} worker and queue counters only. Verify game, guest output and playback separately.",
        "requests": baseline["requests"], "guest_audio_batches": baseline["guest_audio_batches"],
        "last_window_guest_ns": baseline["last_window_guest_ns"], "samples": samples,
    }


def changes(before, after):
    require(before.keys() == after.keys(), "counter availability changed")
    delta = {key: value - before[key] for key, value in after.items()}
    require(min(delta.values()) >= 0, "session counter went backwards")
    return delta


def worker_interval(start, end, run):
    worker = changes(start, end)
    first, last = start["requests"] + 1, end["requests"]
    requests, late = worker["requests"], worker["late_requests"]
    require(requests > 0 and requests == run["requests"] and late == run["late_requests"]
            and worker["rebases"] <= late, "missing or interrupted worker run")
    require(first <= run["max_work_request"] <= last
            and 0 < run["max_work_ns"] <= worker["work_ns"] <= requests * run["max_work_ns"]
            and run["work_over_four_periods"] <= run["work_over_two_periods"]
            <= run["work_over_period"] <= requests, "inconsistent worker costs")
    bursts, longest, tail = run["late_bursts"], run["longest_late_burst"], run["consecutive_late"]
    peak = run["max_late_request"]
    require(end["max_late_ns"] == max(start["max_late_ns"], run["max_late_ns"])
            and bool(late) == bool(run["max_late_ns"])
            and (first <= peak <= last if late else peak == 0), "inconsistent lateness peak")
    if late:
        # Each closed burst needs a separating on-time request. Unless the
        # open tail is longest, a closed burst must attain that length.
        closed = bursts - int(tail > 0)
        remaining = late - tail
        require(1 <= bursts <= late and tail <= longest
                and 0 <= closed <= requests - late and closed <= remaining <= closed * longest
                and (tail == longest or remaining >= longest + closed - 1),
                "inconsistent late bursts")
        # Immediately before the tail (or at the final on-time step)
        # is a separator. Only a closed burst can hold an earlier peak.
        require(peak > last - tail or (closed and peak < last - tail),
                "lateness peak outside a burst")
    else:
        require(not (bursts or longest or tail), "unexpected late bursts")
    # Session maxima cannot be subtracted. Use the run's own peak.
    worker.update(run)
    return worker


def run_timing(session):
    run = session.get("worker_run", {})
    fields = "guest_ticks rebased_late_ns remaining_late_ns"
    # Old Slint reports omit all three. A partial group is never a fallback.
    return counters(run, fields) if any(key in run for key in fields.split()) else {}


def catch_up_limit(ticks):
    # Pacer::advance_at allows sixteen rounded guest periods, up to 267 ms.
    period_ns = (ticks * 1_000_000_000 + GUEST_RATE // 2) // GUEST_RATE
    return min(16 * period_ns, MAX_CATCH_UP_NS)


def schedule_extension(worker, ticks, last):
    """Nanoseconds added to the guest schedule through the last completion."""
    rebases, late = worker["rebases"], worker["late_requests"]
    ends_late = worker["consecutive_late"] > 0
    peak = worker["max_late_ns"]
    if "guest_ticks" not in worker:
        # Older reports only bound the lag at each rebase and at the end.
        return min(rebases + int(ends_late), late) * peak

    require(worker["guest_ticks"] == ticks, "run guest ticks differ from clock progress")
    rebased = worker["rebased_late_ns"]
    remaining = worker["remaining_late_ns"]
    # Each request advances at least one tick. Periods can vary within
    # the run, but a single request must account for the entire interval.
    requests = worker["requests"]
    min_reset = catch_up_limit(ticks if requests == 1 else 1) + 1
    max_kept = catch_up_limit(ticks - requests + 1)
    require(remaining <= min(peak, max_kept), "invalid remaining lag")
    # Every late finish either rebased or left lag, never both.
    final_reset = ends_late and not remaining
    if remaining:
        require(ends_late and rebases < late, "unexpected remaining lag")
    elif final_reset:
        require(rebases > 0, "missing final rebase lag")

    # Account for the first peak separately when it had to rebase.
    # An earlier peak and a final reset occupy two distinct requests.
    peak_request = worker["max_late_request"]
    final_peak = peak_request == last
    minimum = rebases * min_reset
    if final_peak and remaining:
        require(remaining == peak, "missing final peak lag")
    elif late and (final_peak or peak > max_kept or late == rebases + int(remaining > 0)):
        require(rebases >= 1 + int(final_reset and not final_peak) and peak >= min_reset,
                "missing rebased peak lag")
        minimum += peak - min_reset
    if rebases == requests and peak <= MAX_CATCH_UP_NS:
        # All resets exceeded sixteen periods. A guest tick is 32/3 ns.
        # Each rounded period loses at most a third of a nanosecond.
        min_periods_ns = (32 * ticks - requests + 2) // 3
        minimum = max(minimum, 16 * min_periods_ns + requests)

    # Each reset before the first peak must fall strictly below it.
    # Count slots from the peak, excluding the on-time separator before
    # the tail (or the on-time finish) and any final unrepaid lag.
    slots = last - peak_request + 1
    if peak_request < last - worker["consecutive_late"]:
        slots -= 1
    slots -= int(remaining > 0)
    maximum = rebases * peak - max(0, rebases - slots)
    require(minimum <= rebased <= maximum, "invalid rebased lag")
    return rebased + remaining


def measure(reports, qpc):
    require(all(re.fullmatch("[0-9]{1,19}", part) for part in qpc), "invalid performance counter")
    frequency, resume, playing, pause, paused = map(int, qpc)
    # Each endpoint can be off by a tick. Bound the actual phase changes
    # between requesting each action and seeing the opposite action enabled.
    inner = pause - playing - 2
    outer = paused - resume + 2
    require(0 < frequency < 2**63 and resume <= playing < pause <= paused < 2**63
            and inner > 0, "invalid performance counter bounds")

    before, after = reports
    a, start, producer_a, pulls_a = observation(before)
    b, end, producer_b, pulls_b = observation(after)
    require(a.get("timing") == b.get("timing"), "timing differs between paused reports")
    require(a == b and a["phase"] == "Paused" and before["build"] == after["build"],
            "expected paused reports from the same build, backend and setup")
    if a["save_board"] and a["save_board"]["device"] == "eeprom":
        old, new = (report["session"]["eeprom_activity"] for report in reports)
        require(("buffered" in old) == ("buffered" in new)
                and all("buffered" not in item or item["buffered"] is True for item in (old, new)),
                "inconsistent EEPROM mode")
        changes(counters(old, EEPROM_COUNTS), counters(new, EEPROM_COUNTS))
    pacing = [r["session"]["worker_pacing"] for r in reports]
    if a["scope"] == SLINT:
        # Resume clears the load/restart message even when the clock changed.
        # Older players omit the timeline from both reports.
        timeline = [counters(p, "timeline")["timeline"] if "timeline" in p else None for p in pacing]
        require(timeline[0] == timeline[1], "changed or missing guest timeline")
        # Fast-forward and slow motion advance the guest outside paced
        # requests. Older players omit these counters from both reports.
        for name, mode in (("uncapped_requests", "fast-forward"), ("slow_requests", "slow motion")):
            steps = [counters(p, name)[name] if name in p else None for p in pacing]
            require(steps[0] == steps[1], f"{mode} inside the interval")
    clock = [counters(p, "guest_ticks")["guest_ticks"] for p in pacing]
    ticks = clock[1] - clock[0]
    require(ticks > 0, "no forward guest progress")
    run = counters(after["session"]["worker_run"], "requests late_requests late_bursts "
                   "longest_late_burst consecutive_late max_late_ns max_late_request "
                   "work_over_period work_over_two_periods work_over_four_periods "
                   "max_work_ns max_work_request")
    worker = worker_interval(start, end, run)
    if a["scope"] == SLINT:
        timing = run_timing(after["session"])
        if "worker_run" in before["session"]:
            require(bool(run_timing(before["session"])) == bool(timing), "inconsistent run timing")
        worker.update(timing)
    # Resume resets the pacer. Only requests advancing at least one tick
    # contribute to this run. Neither work plus waits nor a single late
    # observation can exceed the time since resuming.
    require(ticks >= worker["requests"], "insufficient guest ticks for worker requests")
    observed_ns = max(worker["work_ns"] + worker["elapsed_wait_ns"], worker["max_late_ns"],
                      worker.get("rebased_late_ns", 0))
    require(observed_ns * frequency <= outer * 1_000_000_000, "worker time exceeds active wall bound")
    # Pacer::advance_at adds each guest period and moves a rebased
    # deadline by its lateness. A late last completion can exceed the
    # deadline but leaves zero delay. Only an on-time finish can have
    # a wait for Pause outside this bound. Allow 1 ns per rounded period.
    extension = schedule_extension(worker, ticks, end["requests"])
    through_finish = worker["work_ns"]
    if worker["consecutive_late"]:
        through_finish += worker["elapsed_wait_ns"]
        if "guest_ticks" in worker:
            # A late finish reached the last deadline, even if it rebased.
            finish = ticks * 1_000_000_000 + (extension - worker["requests"]) * GUEST_RATE
            require(finish * frequency <= outer * 1_000_000_000 * GUEST_RATE,
                    "late completion exceeds active wall bound")
    allowance = extension + worker["requests"]
    require((through_finish - allowance) * GUEST_RATE <= ticks * 1_000_000_000,
            "worker time exceeds the resumed schedule")

    audio = changes({**producer_a, **pulls_a}, {**producer_b, **pulls_b})
    del audio["peak_queued_frames"]  # Another session maximum.
    short = audio["short_pulls"]
    require("trimmed_frames" in audio, "missing backlog trim counter")
    require(audio["batches"] and audio["callback_requests"], "no active audio demand")
    require(short <= audio["low_after_pull"] <= audio["callback_requests"]
            and short <= audio["missing_frames"] and bool(short) == bool(audio["missing_frames"])
            and audio["recovery_silence_frames"] <= short * producer_b["peak_queued_frames"]
            and audio["dry_restarts"] <= audio["batches"]
            and audio["low_at_step_start"] <= worker["requests"]
            and audio["failed_writes"] <= audio["failed_write_frames"]
            and bool(audio["failed_writes"]) == bool(audio["failed_write_frames"]),
            "inconsistent audio interval")

    # Decide on integers. Rounded display ratios can coincide at a boundary.
    scaled = ticks * frequency
    return {
        **({"timing": a["timing"]} if a["scope"] == SLINT else {}),
        "scope": "Single interval only. Verify route, playback device and audible continuity separately.",
        "guest_ticks": ticks, "guest_seconds": ticks / GUEST_RATE,
        "elapsed_seconds": [inner / frequency, outer / frequency],
        "pace": [scaled / (outer * GUEST_RATE), scaled / (inner * GUEST_RATE)],
        "relative_to_1x": "below" if scaled < inner * GUEST_RATE else
                          "above" if scaled > outer * GUEST_RATE else "unresolved",
        "worker": worker, "audio": audio,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("runs", nargs="+", type=Path)
    parser.add_argument("--qpc", nargs=5, metavar=("HZ", "RESUME", "PLAYING", "PAUSE", "PAUSED"),
                        help="measure two paused reports using Windows performance-counter bounds")
    args = parser.parse_args()
    paths = [args.baseline, *args.runs]
    if args.qpc is None:
        result = compare(paths)
    else:
        if len(paths) != 2:
            sys.exit("expected exactly two paused reports")
        try:
            result = measure([read(path, i) for i, path in enumerate(paths, 1)], args.qpc)
        except (KeyError, TypeError, AttributeError, RecursionError):
            sys.exit("missing or invalid interval evidence")
        except ValueError as error:
            sys.exit(str(error))
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
