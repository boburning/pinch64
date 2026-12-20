#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare headless throughput of pinch64 builds on one cartridge image.

Runs `BUILD cartridge run --format json --fields FIELDS [EXTRA...] ROM`
for every build, rotating the order each round. Reports each build's best
wall time, observed VI fields per second and guest clock rate. Every run
must agree on the common cartridge observations. Older v2 builds can omit save
diagnostics. An explicit baseline adds descriptive, same-round elapsed changes.

Usage: bench.py [--fields N] [--runs N] [--timeout SECONDS] [--format text|json]
                [--baseline BUILD_INDEX]
                [--engine reference|native]... [--rsp-blocks off|on]...
                [--cpu-interval none|demand:N|stop:N]... [--arg=EXTRA]... ROM BUILD...
Pass extra `cartridge run` options in the `--arg=--option` form.
Exit status: 0 when all output matches, 1 when any output differs or a
run fails, 2 for a usage error.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time

GUEST_TICKS_PER_SECOND = 93_750_000  # CPU PClock (pinch64-core/src/m1.rs).
MISSING = object()
NATIVE_TRANSFERS = frozenset((
    "byte_reads", "halfword_reads", "word_reads", "doubleword_reads",
    "byte_writes", "halfword_writes", "word_writes", "doubleword_writes",
))
NATIVE_COUNTERS = NATIVE_TRANSFERS | frozenset((
    "entries", "zero_retirement_entries", "iterations", "side_exits",
    "native_retired", "reference_retired", "compiled_regions", "compiled_bytes",
    "compilation_ns", "changed_code",
))
NATIVE_REFUSALS = frozenset((
    "unsupported_region", "instruction_view", "data_guard",
    "observation_boundary", "compile_failure",
))
INTERVAL_DELTAS = frozenset((
    "entries", "zero_retirement_entries", "native_retired", "reference_retired",
    "compiled_regions", "compiled_bytes", "compilation_ns",
))
RSP_HOST = frozenset((
    "enabled", "runs", "clocks", "segment_calls", "interpreted_words",
    "builds", "compiled", "flushes",
))
RSP_VECTOR_COUNTS = frozenset((
    "product_words", "transfer_words", "sum_words", "select_words", "logic_words", "move_words",
))
RSP_PROMOTED = RSP_HOST | {"issued", "promotions"} | RSP_VECTOR_COUNTS
RSP_SCHEMAS = (RSP_HOST, RSP_HOST | {"issued"},
               RSP_HOST | {"issued", "promotions", "product_words"},
               RSP_HOST | {"issued", "promotions", "product_words", "transfer_words"},
               RSP_HOST | {"issued", "promotions", "product_words", "transfer_words", "sum_words"},
               RSP_HOST | {"issued", "promotions", "product_words", "transfer_words", "sum_words",
                           "select_words"},
               RSP_PROMOTED, RSP_PROMOTED | {"block_words", "issue_pairs"})
RSP_ISSUES = frozenset(("generated", "helpers", "jumps", "outside"))


def first_difference(expected, actual, pointer=""):
    """Locate a report difference; this order is not guest execution order."""
    if expected is actual:
        return None
    if type(expected) is type(actual):
        if isinstance(expected, dict):
            for key in sorted(expected.keys() | actual.keys()):
                token = key.replace("~", "~0").replace("/", "~1")
                difference = first_difference(
                    expected.get(key, MISSING), actual.get(key, MISSING),
                    f"{pointer}/{token}",
                )
                if difference is not None:
                    return difference
            return None
        if isinstance(expected, list):
            for index in range(max(len(expected), len(actual))):
                difference = first_difference(
                    expected[index] if index < len(expected) else MISSING,
                    actual[index] if index < len(actual) else MISSING,
                    f"{pointer}/{index}",
                )
                if difference is not None:
                    return difference
            return None
        # Match the existing serialized comparison, including 0.0 vs -0.0.
        if json.dumps(expected, allow_nan=False) == json.dumps(actual, allow_nan=False):
            return None
    return pointer, expected, actual


def preview(value, limit=160):
    """Bound diagnostic output without dumping arrays, objects or long text."""
    if value is MISSING:
        return "<missing>"
    if isinstance(value, (dict, list)):
        kind = "object members" if isinstance(value, dict) else "array entries"
        return f"<{len(value)} {kind}>"
    truncated = isinstance(value, str) and len(value) > limit
    if truncated:
        value = value[:limit]
    rendered = json.dumps(value, ensure_ascii=True, allow_nan=False)
    if len(rendered) > limit:
        rendered = rendered[:limit]
        truncated = True
    return rendered + ("... (truncated)" if truncated else "")


def describe_difference(expected, actual):
    difference = first_difference(expected, actual)
    if difference is None:
        return ""
    pointer, before, after = difference
    return (f" at JSON pointer {preview(pointer, 256)}: "
            f"baseline {preview(before)}; current {preview(after)}")


def executable_sha256(path):
    digest = hashlib.sha256()
    try:
        if not path.is_file():
            sys.exit(f"{path}: expected an executable file")
        with path.open("rb") as executable:
            for chunk in iter(lambda: executable.read(1024 * 1024), b""):
                digest.update(chunk)
    except OSError as error:
        sys.exit(f"{path}: could not fingerprint the executable: {error}")
    return digest.hexdigest()


def read_report(stdout):
    report = json.loads(stdout)
    if (not isinstance(report, dict) or report.get("format") != "pinch64-cartridge-run"
            or type(report.get("version")) is not int or report["version"] != 2):
        raise ValueError("expected a version 2 cartridge run report")
    # The earlier text report did not compare executable or host metadata.
    report.pop("pinch64_version", None)
    report.pop("host", None)
    return report


def check_counter(name, value):
    if type(value) is not int or not 0 <= value <= 2**64 - 1:
        raise ValueError(f"expected an unsigned 64-bit integer {name}")


def check_entries(stats):
    productive = stats["entries"] - stats["zero_retirement_entries"]
    native = stats["native_retired"]
    if (productive < 0 or native < productive or (native > 0) != (productive > 0)):
        raise ValueError("inconsistent native entry and retirement accounting")


def check_interval(stats, requested, records, counters):
    """Check the measured suffix and the implied warmup separately."""
    interval = stats["interval"]
    if (not isinstance(interval, dict)
            or interval.keys() != INTERVAL_DELTAS | {
                "policy", "after_request", "status", "compilation_attempts", "elapsed_ns",
            } or interval["status"] != "measured"):
        raise ValueError("unsupported execution.interval schema or incomplete interval")
    for name in sorted(INTERVAL_DELTAS | {"after_request", "compilation_attempts", "elapsed_ns"}):
        check_counter(f"execution.interval.{name}", interval[name])
    after = interval["after_request"]
    policy = interval["policy"]
    if (policy, after) != requested or after >= len(records):
        raise ValueError("CPU interval does not match the requested policy and boundary")
    before = {name: stats[name] - interval[name] for name in INTERVAL_DELTAS}
    if min(before.values()) < 0 or (after == 0 and any(before.values())):
        raise ValueError("CPU interval counters disagree with whole-run totals")
    check_entries(interval)
    check_entries(before)
    start = records[after - 1]["ticks"] if after else 0
    ticks = records[-1]["ticks"] - start
    total = interval["native_retired"] + interval["reference_retired"]
    if total > ticks or before["native_retired"] + before["reference_retired"] > start:
        raise ValueError("CPU retirements exceed the available interval clocks")
    # Each opportunity follows a completed slot or a paid wait. The loop
    # path can also compile an address prefix, then dispatch can try a block.
    attempts = interval["compilation_attempts"]
    if (attempts > 3 * ticks or interval["compiled_regions"] > attempts
            or (not attempts and interval["compilation_ns"])
            or interval["compilation_ns"] > interval["elapsed_ns"]
            or any(bool(part["compiled_bytes"]) != bool(part["compiled_regions"])
                   for part in (interval, before))
            or (policy == "stop" and attempts)
            or (interval["entries"] and not stats["compiled_regions"])
            or (before["entries"] and not before["compiled_regions"])):
        raise ValueError("inconsistent CPU interval compilation evidence")
    # A stopped cold engine bypasses native dispatch altogether.
    if policy == "stop" and after == 0 and (
            any(stats[k] for k in counters - {"reference_retired"})
            or any(stats["fallback"].values())):
        raise ValueError("unexpected native CPU work with cold compilation disabled")
    return total


def execution_evidence(report, requested_engine, interval):
    """Remove only the supported diagnostic schema from guest comparison."""
    stats = report.get("execution", MISSING)
    counters = NATIVE_COUNTERS
    fraction = None
    total = None
    if stats is MISSING:
        if requested_engine == "native":
            raise ValueError("native engine requested but execution evidence is missing")
        stats = None
    else:
        # Earlier v2 reports predate in-block D-cache fills.
        if isinstance(stats, dict) and "data_fills" in stats:
            counters |= {"data_fills"}
        keys = counters | {"engine", "fallback"}
        if interval is not None:
            keys |= {"interval"}
        if (not isinstance(stats, dict) or stats.keys() != keys
                or stats.get("engine") != "native"):
            raise ValueError("unsupported execution schema; expected current native CPU counters")
        refusals = stats["fallback"]
        if not isinstance(refusals, dict) or refusals.keys() != NATIVE_REFUSALS:
            raise ValueError("unsupported execution.fallback schema")
        for name, value in [(key, stats[key]) for key in sorted(counters)] + [
            (f"fallback.{key}", refusals[key]) for key in sorted(NATIVE_REFUSALS)
        ]:
            check_counter(f"execution.{name}", value)
        check_entries(stats)
        native = stats["native_retired"]
        if requested_engine != "native":
            raise ValueError("reference engine requested but native execution evidence was reported")
        total = native + stats["reference_retired"]
        fraction = native / total if total else None
        del report["execution"]
    result = {
        "stats": stats,
        "cpu_total_retired": total,
        "cpu_native_retirement_fraction": fraction,
    }
    if interval is not None:
        count = check_interval(stats, interval, report["fields"], counters)
        result["cpu_interval_total_retired"] = count
        result["cpu_interval_native_retirement_fraction"] = (
            stats["interval"]["native_retired"] / count if count else None
        )
    if stats is not None and "data_fills" in stats:
        # Each successful in-block fill serves one counted load or store.
        if stats["data_fills"] > sum(stats[k] for k in NATIVE_TRANSFERS):
            raise ValueError("native CPU data fills exceed memory transfers")
    return result


def check_fill_schema(availability, digest, stats):
    """A native executable must report the same counters on every run."""
    if stats is not None:
        supplied = "data_fills" in stats
        if availability.setdefault(digest, supplied) != supplied:
            raise ValueError("execution.data_fills availability changed between runs")


def check_rsp_pairs(stats, vectors, total):
    issued = stats["issued"]
    words, pairs = stats["block_words"], stats["issue_pairs"]
    outside, jumps = issued["outside"], issued["jumps"]
    inside = total - outside
    discarded = words - inside
    # A block and its issues are committed or discarded as a whole.
    if 1 in (inside, discarded) or max(bool(inside), jumps) + bool(discarded) > stats["runs"]:
        raise ValueError("inconsistent RSP block runs")

    # Each pair needs one SU and one VU word. Transfers use the SU. Moves and
    # interpreted words can use either unit, so only bound their contribution.
    possible_vu = vectors - stats["transfer_words"]
    definite_vu = possible_vu - stats["move_words"]
    discarded_helpers = stats["interpreted_words"] - issued["helpers"]
    committed_su_limit = words - definite_vu - discarded_helpers
    committed_vu_limit = min(issued["generated"], possible_vu) + issued["helpers"]
    # Each committed J has an unpaired slot. A J may pair with a preceding
    # vector operation, but each J and its slot still need distinct clocks.
    block_pairs = min(pairs, committed_su_limit, committed_vu_limit,
                      (inside - jumps) // 2, inside - 2 * jumps)
    # Discarded runs cannot use a committed clock. At most one operation
    # per unit can issue on any clock, including in those discarded runs.
    min_clocks = max(inside - block_pairs + (discarded + 1) // 2,
                     words - possible_vu - stats["interpreted_words"], definite_vu)
    if pairs - block_pairs > outside // 2 or min_clocks > stats["clocks"]:
        raise ValueError("inconsistent RSP issue pairs")


def rsp_evidence(report, requested, mode, require_segment):
    """Host block work can include discarded leads. Only issued words give coverage."""
    stats = report.get("rsp_blocks", MISSING)
    total = fraction = None
    if stats is MISSING:
        if requested:
            raise ValueError("requested RSP block evidence is missing")
        stats = None
    else:
        if not requested:
            raise ValueError("unexpected RSP block evidence")
        if (not isinstance(stats, dict)
                or stats.keys() not in RSP_SCHEMAS
                or type(stats["enabled"]) is not bool):
            raise ValueError("unsupported rsp_blocks schema")
        if mode is not None and stats["enabled"] != (mode == "on"):
            raise ValueError("rsp_blocks.enabled disagrees with --rsp-blocks")
        counters = stats.keys() - {"enabled", "issued"}
        for name in sorted(counters):
            check_counter(f"rsp_blocks.{name}", stats[name])
        runs, calls, helpers = stats["runs"], stats["segment_calls"], stats["interpreted_words"]
        if require_segment and not calls:
            raise ValueError("required RSP segment did not run")
        # Only the initial plan needs a new entry. A successful replacement
        # has run its old helpers and at least one generated vector word.
        promotions = stats.get("promotions", 0)
        vectors = sum(stats.get(name, 0) for name in RSP_VECTOR_COUNTS)
        initial = stats["compiled"] - promotions
        # Each scalar call covers at least one word distinct from the vector work.
        host_min = calls + vectors
        # Older reports only certify one word per clock. A paired report
        # counts all host words, including discarded leads, directly.
        clocks = stats["clocks"]
        words = stats.get("block_words", clocks)
        if (not stats["enabled"] and any(stats[name] for name in counters - {"issue_pairs"})
                or bool(runs) != bool(clocks) or bool(runs) != bool(initial)
                or initial > stats["builds"] or stats["compiled"] > runs
                or promotions > min(initial, vectors, helpers)
                or bool(vectors) != bool(promotions)
                or "promotions" in stats and calls > runs
                or runs > host_min + helpers
                or not max(2 * runs, host_min + helpers) <= words <= 2 * clocks):
            raise ValueError("inconsistent RSP block work")
        # Older reports include only host work. Do not infer a zero or a
        # denominator from segment calls or elapsed RSP clocks.
        if "issued" in stats:
            issued = stats["issued"]
            if not isinstance(issued, dict) or issued.keys() != RSP_ISSUES:
                raise ValueError("unsupported rsp_blocks.issued schema")
            for name, value in issued.items():
                check_counter(f"rsp_blocks.issued.{name}", value)
            total = sum(issued.values())
            # A generated issue can overlap a generated vector word or scalar call,
            # never a helper or an exit-only jump. Each J needs its own slot.
            # Discarded host work still consumed part of the word budget.
            generated, jumps = issued["generated"], issued["jumps"]
            if (generated > vectors and not calls or issued["helpers"] > helpers
                    or jumps > min(runs, generated + issued["helpers"])
                    or max(host_min, generated) + helpers + jumps > words):
                raise ValueError("inconsistent RSP issue accounting")
            if "issue_pairs" in stats:
                check_rsp_pairs(stats, vectors, total)
            if total:
                fraction = issued["generated"] / total
        del report["rsp_blocks"]
    return {
        "rsp_blocks": stats,
        "rsp_total_issued": total,
        "rsp_native_retirement_fraction": fraction,
    }


def selected_engines(parser, args):
    """Keep shared legacy arguments, or select exactly one engine per build."""
    shared = []
    for index, argument in enumerate(args.arg):
        if argument == "--engine":
            shared.append(args.arg[index + 1] if index + 1 < len(args.arg) else None)
        elif argument.startswith("--engine="):
            shared.append(argument.partition("=")[2])
    if len(shared) > 1 or any(value not in ("reference", "native") for value in shared):
        parser.error("shared --arg engine selection must name reference or native exactly once")
    if args.engine:
        if shared:
            parser.error("--engine cannot be combined with engine selection in --arg")
        if len(args.engine) != len(args.builds):
            parser.error("supply one --engine for each BUILD, in build order")
        return args.engine, [(["--engine", "native"] if engine == "native" else [])
                             for engine in args.engine]
    return [shared[0] if shared else "reference"] * len(args.builds), [[] for _ in args.builds]


def selected_intervals(parser, args, engines, arguments):
    if any(arg.partition("=")[0] == "--cpu-interval" for arg in args.arg):
        parser.error("select --cpu-interval per BUILD instead of using --arg")
    intervals = args.cpu_interval or ["none"] * len(args.builds)
    if len(intervals) != len(args.builds):
        parser.error("supply one --cpu-interval for each BUILD, in build order")
    selected = []
    for option, engine, command in zip(intervals, engines, arguments):
        if option == "none":
            selected.append(None)
            continue
        policy, _, value = option.partition(":")
        if (engine != "native" or policy not in ("demand", "stop")
                or not value.isascii() or not value.isdecimal() or len(value) > 10
                or int(value) >= min(args.fields, 2**32)):
            parser.error("--cpu-interval needs none or (native only) demand:N or stop:N "
                         "with 0 <= N < --fields")
        command.extend(("--cpu-interval", option))
        selected.append((policy, int(value)))
    return selected


def compare_optional(observations, digest, report, key, prefix=""):
    name = prefix + key
    by_build = observations.setdefault(name, {})
    # Missing on older builds is distinct from an explicit JSON null.
    value = None
    if key in report:
        value = json.dumps(report.pop(key), sort_keys=True, allow_nan=False)
    if by_build.setdefault(digest, value) != value:
        raise ValueError(f"{name} changed between runs")
    if len(set(by_build.values()) - {None}) > 1:
        raise ValueError(f"{name} differs between builds")


def observed_progress(report, requested_fields):
    records = report.get("fields")
    viewer = report.get("is_viewer")
    reached_marker = isinstance(viewer, dict) and viewer.get("output_found") is True
    halted = report.get("halt") is not None
    budget = report.get("requested_fields")
    if (type(budget) is not int or budget != requested_fields
            or not isinstance(records, list) or not 0 < len(records) <= requested_fields
            or ((len(records) < requested_fields or halted) and not reached_marker)):
        raise ValueError("cartridge run did not reach its requested boundary")

    fields = 0
    ticks = 0
    for index, record in enumerate(records, 1):
        if not isinstance(record, dict):
            raise ValueError(f"missing or invalid field record {index}")
        number = record.get("index")
        if type(number) is not int or number != index:
            raise ValueError(f"missing or invalid field record {index}")
        outcome = record.get("outcome")
        next_ticks = record.get("ticks")
        outcomes = ("halted",) if halted and index == len(records) else ("field", "no_field")
        if outcome not in outcomes or type(next_ticks) is not int or next_ticks < ticks:
            raise ValueError(f"invalid outcome or guest clock at field request {index}")
        fields += outcome == "field"
        ticks = next_ticks
    if ticks == 0:
        raise ValueError("cartridge run made no guest-time progress")
    return fields, len(records), ticks, halted


def paired_elapsed_changes(baseline, candidate):
    """Describe candidate minus baseline in matching round order, without inference."""
    if not baseline or not candidate or len(baseline) != len(candidate):
        raise ValueError("paired elapsed samples must have the same nonzero count")
    for samples in (baseline, candidate):
        if any(type(value) not in (int, float) or not math.isfinite(value) or value <= 0
               for value in samples):
            raise ValueError("paired elapsed samples must be finite positive seconds")
    seconds = [after - before for before, after in zip(baseline, candidate)]
    fractions = [change / before for change, before in zip(seconds, baseline)]

    def describe(values):
        middle = statistics.median(values)
        if not math.isfinite(middle) or not all(math.isfinite(value) for value in values):
            raise ValueError("paired elapsed changes must be finite")
        return {"samples": values, "median": middle, "min": min(values), "max": max(values)}

    return {"change_seconds": describe(seconds), "relative_change": describe(fractions)}


def main(argv=None, *, check_report=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[1])
    parser.add_argument("--fields", type=int, default=120)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--timeout", type=float, metavar="SECONDS",
                        help="host wall-clock limit for each cartridge run")
    parser.add_argument("--format", choices=("text", "json"), default="text",
                        help="summary format (default: text)")
    parser.add_argument("--baseline", type=int, metavar="BUILD_INDEX",
                        help="add paired elapsed changes against this 1-based BUILD position")
    parser.add_argument("--engine", action="append", choices=("reference", "native"),
                        help="CPU engine; repeat once per BUILD, in build order")
    parser.add_argument("--cpu-interval", action="append", metavar="POLICY:N",
                        help="none, demand:N or stop:N once per BUILD, in build order")
    parser.add_argument("--rsp-blocks", action="append", choices=("off", "on"),
                        help="select and measure RSP blocks once per BUILD, in build order")
    parser.add_argument("--arg", action="append", default=[], help="extra cartridge run option")
    parser.add_argument("rom")
    parser.add_argument("builds", nargs="+", metavar="BUILD", help="path to a headless executable")
    args = parser.parse_args(argv)
    if args.runs < 1 or args.fields < 1:
        parser.error("--runs and --fields must be at least 1")
    if args.timeout is not None and (not math.isfinite(args.timeout) or args.timeout <= 0):
        parser.error("--timeout must be a finite positive number of seconds")
    engines, engine_arguments = selected_engines(parser, args)
    intervals = selected_intervals(parser, args, engines, engine_arguments)
    if args.baseline is not None:
        if len(args.builds) < 2 or not 1 <= args.baseline <= len(args.builds):
            parser.error("--baseline must name a 1-based BUILD position, with at least two BUILDs")
        boundaries = {interval[1] if interval is not None else None for interval in intervals}
        if len(boundaries) != 1:
            parser.error("--baseline requires the same CPU interval boundary for every BUILD, "
                         "or none for every BUILD; omit --baseline to retain raw mixed-window samples")
    require_native = "--require-native-retirement" in args.arg
    if require_native and "reference" in engines:
        parser.error("--require-native-retirement requires --engine native for every BUILD")
    require_segment = "--require-rsp-segment" in args.arg
    if args.rsp_blocks:
        if len(args.rsp_blocks) != len(args.builds):
            parser.error("supply one --rsp-blocks for each BUILD, in build order")
        if require_segment and "off" in args.rsp_blocks:
            parser.error("--require-rsp-segment conflicts with --rsp-blocks off")
        if not require_segment and "--rsp-block-stats" not in args.arg:
            args.arg.append("--rsp-block-stats")
    rsp_modes = args.rsp_blocks or [None] * len(args.builds)
    rsp_requested = require_segment or "--rsp-block-stats" in args.arg

    # Anchor even a bare filename to this directory. Letting subprocess
    # search PATH can run a different executable than the one we record.
    executables = [Path(build).absolute() for build in args.builds]
    digests = [executable_sha256(path) for path in executables]
    count = len(executables)
    samples = [[] for _ in executables]
    execution_samples = [[] for _ in executables]
    reference = None
    native_retirement_total = None
    interval_totals = {}
    rsp_issue_total = None
    issue_reports = {}
    vector_reports = {}
    fill_reports = {}
    optional = {}
    for round_index in range(args.runs):
        for offset in range(count):
            index = (round_index + offset) % count
            command = [str(executables[index]), "cartridge", "run", "--format", "json",
                       "--fields", str(args.fields), *engine_arguments[index], *args.arg, args.rom]
            mode = rsp_modes[index]
            env = None
            if mode is not None:
                env = dict(os.environ, PINCH64_NATIVE_RSP="1" if mode == "on" else "0")
            start = time.perf_counter()
            try:
                result = subprocess.run(command, capture_output=True, timeout=args.timeout, env=env)
            except subprocess.TimeoutExpired:
                sys.exit(f"{args.builds[index]} exceeded the {args.timeout:g} s timeout "
                         f"in round {round_index + 1}")
            except OSError as error:
                sys.exit(f"{args.builds[index]} could not start: {error}")
            elapsed = time.perf_counter() - start
            if result.returncode != 0:
                detail = (result.stderr or result.stdout).decode("utf-8", errors="replace").strip()
                detail = detail or "no output"
                sys.exit(f"{args.builds[index]} failed with status {result.returncode}: {detail}")
            try:
                if not math.isfinite(elapsed) or elapsed <= 0:
                    raise ValueError("process wall time must be finite and positive")
                report = read_report(result.stdout)
                interval = intervals[index]
                if reference is None or interval is not None:
                    fields, requests, ticks, halted = observed_progress(report, args.fields)
                execution = execution_evidence(report, engines[index], interval)
                measured = execution["stats"]
                check_fill_schema(fill_reports, digests[index], measured)
                if interval is not None:
                    measured = measured["interval"]
                    # The child times a subset of the parent process sample.
                    # Allow one millisecond for differences in clock resolution.
                    if measured["elapsed_ns"] > math.ceil(elapsed * 1e9) + 1_000_000:
                        raise ValueError("CPU interval elapsed time exceeds the process sample")
                    after = interval[1]
                    count_retired = execution["cpu_interval_total_retired"]
                    if interval_totals.setdefault(after, count_retired) != count_retired:
                        raise ValueError(f"CPU interval retirement totals differ after request {after}")
                if require_native and not measured["native_retired"]:
                    raise ValueError("--require-native-retirement reported no generated work")
                total = execution["cpu_total_retired"]
                if total is not None:
                    if native_retirement_total is not None and total != native_retirement_total:
                        raise ValueError("total CPU retirements differ between native samples: "
                                         f"baseline {native_retirement_total}; current {total}")
                    if total > ticks:
                        raise ValueError("CPU retirements exceed the available guest clocks")
                    native_retirement_total = total
                execution.update(rsp_evidence(report, rsp_requested, mode, require_segment))
                if check_report is not None:
                    check_report(report, execution)
                issues = execution["rsp_total_issued"]
                available = issues is not None
                if issue_reports.setdefault(digests[index], available) != available:
                    raise ValueError("rsp_blocks.issued availability changed between runs")
                rsp = execution["rsp_blocks"] or {}
                vector_keys = rsp.keys() & RSP_VECTOR_COUNTS
                if vector_reports.setdefault(digests[index], vector_keys) != vector_keys:
                    raise ValueError("RSP vector counter availability changed between runs")
                if available:
                    if rsp_issue_total is not None and issues != rsp_issue_total:
                        raise ValueError("total RSP issues differ between samples: "
                                         f"baseline {rsp_issue_total}; current {issues}")
                    rsp_issue_total = issues
                # Earlier v2 builds lack some observations. Require stable
                # presence per executable and agreement wherever available.
                compare_optional(optional, digests[index], rsp.copy(), "issue_pairs", "rsp_blocks.")
                save = report.get("save")
                if isinstance(save, dict):
                    if "busy" in save and type(save["busy"]) is not bool:
                        raise ValueError("expected a boolean save.busy")
                    compare_optional(optional, digests[index], save, "busy", "save.")
                compare_optional(optional, digests[index], report, "eeprom_activity")
                # Preserve JSON types, even where Python equality equates
                # values such as false and 0. Ignore key order and whitespace.
                comparable = json.dumps(report, sort_keys=True, allow_nan=False)
                # A cold cartridge issues on the second and third ticks of
                # each group of three. An immediate roundtrip loses no time.
                if available and issues - rsp.get("issue_pairs", 0) > 2 * ticks // 3:
                    raise ValueError("total RSP issues exceed the available guest clocks")
            except ValueError as error:
                sys.exit(f"{args.builds[index]}: {error}")
            if reference is None:
                reference = comparable
            elif comparable != reference:
                sys.exit(f"{args.builds[index]}: cartridge report differs from {args.builds[0]}"
                         + describe_difference(json.loads(reference), report))
            samples[index].append(elapsed)
            execution_samples[index].append(execution)

    for path, digest in zip(executables, digests):
        if executable_sha256(path) != digest:
            sys.exit(f"{path}: executable changed during the comparison")

    comparisons = []
    if args.baseline is not None:
        baseline = args.baseline - 1
        for index in range(count):
            if index == baseline:
                continue
            try:
                comparison = {
                    "baseline_build_index": args.baseline,
                    "build_index": index + 1,
                    "sample_count": args.runs,
                    "descriptive_only": True,
                    "process_wall": paired_elapsed_changes(samples[baseline], samples[index]),
                }
                if intervals[index] is not None:
                    # Both arms have validated evidence for the same guest suffix.
                    # Keep it separate from process startup and preparation time.
                    before = [entry["stats"]["interval"]["elapsed_ns"] / 1e9
                              for entry in execution_samples[baseline]]
                    after = [entry["stats"]["interval"]["elapsed_ns"] / 1e9
                             for entry in execution_samples[index]]
                    comparison["cpu_interval"] = {
                        "after_request": intervals[index][1],
                        "baseline_policy": intervals[baseline][0],
                        "candidate_policy": intervals[index][0],
                        **paired_elapsed_changes(before, after),
                    }
            except ValueError as error:
                sys.exit(f"BUILD {index + 1} vs baseline BUILD {args.baseline}: {error}")
            comparisons.append(comparison)

    mixed = False
    for name, by_build in optional.items():
        if len(set(by_build.values())) > 1:
            mixed = True
            print(f"Some builds omit {name}. Compared it only where available.", file=sys.stderr)
    results = []
    for build, digest, engine, mode, wall_seconds, execution in zip(
        args.builds, digests, engines, rsp_modes, samples, execution_samples,
    ):
        seconds = min(wall_seconds)
        fields_per_second = fields / seconds
        ticks_per_second = ticks / seconds
        clock_ratio = ticks_per_second / GUEST_TICKS_PER_SECOND
        if args.format == "text":
            print(f"{build} ({engine} requested): {fields_per_second:.1f} VI fields/s "
                  f"({fields}/{requests} requests produced a field); "
                  f"{ticks_per_second / 1e6:.1f}M guest ticks/s "
                  f"({clock_ratio:.2f}x guest clock); "
                  f"best {seconds:.3f} s of {args.runs}; "
                  + ("common observations match" if mixed else "output same")
                  + ("; halted on the marker request" if halted else ""))
            print(f"  executable SHA-256 {digest}")
            for round_number, evidence in enumerate(execution, 1):
                stats = evidence["stats"]
                if stats is not None:
                    fraction = evidence["cpu_native_retirement_fraction"]
                    coverage = "unavailable" if fraction is None else f"{fraction:.2%}"
                    print(f"  round {round_number}: observed native CPU retirements {coverage}; "
                          f"native {stats['native_retired']}, ordinary {stats['reference_retired']}; "
                          f"compilation {stats['compilation_ns']} ns")
                    if "interval" in stats:
                        span = stats["interval"]
                        fraction = evidence["cpu_interval_native_retirement_fraction"]
                        share = "unavailable" if fraction is None else f"{fraction:.2%}"
                        print(f"    CPU {span['policy']} after request {span['after_request']}: "
                              f"native {span['native_retired']} ({share}), "
                              f"ordinary {span['reference_retired']}, "
                              f"{span['compilation_attempts']} compiler calls, "
                              f"compilation {span['compilation_ns']} ns, "
                              f"elapsed {span['elapsed_ns']} ns")
                rsp = evidence["rsp_blocks"]
                if rsp is not None:
                    fraction = evidence["rsp_native_retirement_fraction"]
                    coverage = "unavailable" if fraction is None else f"{fraction:.2%}"
                    print(f"  round {round_number}: RSP blocks {'on' if rsp['enabled'] else 'off'}, "
                          f"generated issue share {coverage}, segment calls {rsp['segment_calls']}")
            if not rsp_requested:
                print("  RSP generated issue share unavailable")
        else:
            results.append({
                "path": build,
                "executable_sha256": digest,
                "requested_engine": engine,
                "requested_rsp_blocks": mode,
                "wall_seconds": wall_seconds,
                "execution_samples": execution,
                "best_wall_seconds": seconds,
                "vi_fields_per_second": fields_per_second,
                "guest_ticks_per_second": ticks_per_second,
                "guest_clock_ratio": clock_ratio,
            })

    if args.format == "text" and comparisons:
        print(f"Paired elapsed changes against baseline BUILD {args.baseline} "
              f"({args.builds[args.baseline - 1]}): candidate minus baseline; negative is less time.")
        for comparison in comparisons:
            index = comparison["build_index"]
            description = ("single sample, descriptive only" if args.runs == 1
                           else f"{args.runs} same-round pairs, descriptive only")
            print(f"  BUILD {index} ({args.builds[index - 1]}): {description}")
            metrics = [("process wall", comparison["process_wall"])]
            if "cpu_interval" in comparison:
                span = comparison["cpu_interval"]
                metrics.append((f"CPU interval after request {span['after_request']} "
                                f"({span['baseline_policy']} to {span['candidate_policy']})", span))
            for label, changes in metrics:
                seconds, relative = changes["change_seconds"], changes["relative_change"]
                print(f"    {label}: median change {seconds['median']:+.6g} s; "
                      f"range [{seconds['min']:+.6g}, {seconds['max']:+.6g}] s; "
                      f"median relative change {relative['median']:+.2%}; "
                      f"range [{relative['min']:+.2%}, {relative['max']:+.2%}]")
    elif args.format == "json":
        summary = {
            "format": "pinch64-throughput-benchmark",
            "version": 1,
            "requested_fields": args.fields,
            "completed_requests": requests,
            "completed_vi_fields": fields,
            "guest_ticks": ticks,
            "halted": halted,
            "builds": results,
        }
        if args.baseline is not None:
            summary["paired_comparisons"] = comparisons
        print(json.dumps(summary, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
