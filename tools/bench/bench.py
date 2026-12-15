#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare headless throughput of pinch64 builds on one cartridge image.

Runs `BUILD cartridge run --format json --fields FIELDS [EXTRA...] ROM`
for every build, rotating the order each round. Reports each build's best
wall time, observed VI fields per second and guest clock rate. Every run
must agree on the common cartridge observations. Older v2 builds can omit save
diagnostics.

Usage: bench.py [--fields N] [--runs N] [--timeout SECONDS] [--format text|json]
                [--engine reference|native]... [--arg=EXTRA]... ROM BUILD...
Pass extra `cartridge run` options in the `--arg=--option` form.
Exit status: 0 when all output matches, 1 when any output differs or a
run fails, 2 for a usage error.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import subprocess
import sys
import time

GUEST_TICKS_PER_SECOND = 93_750_000  # CPU PClock (pinch64-core/src/m1.rs).
MISSING = object()
NATIVE_COUNTERS = frozenset((
    "entries", "zero_retirement_entries", "iterations", "side_exits",
    "native_retired", "reference_retired", "byte_reads", "byte_writes",
    "word_reads", "halfword_reads", "halfword_writes", "word_writes",
    "doubleword_reads", "doubleword_writes", "compiled_regions", "compiled_bytes", "compilation_ns",
    "changed_code",
))
NATIVE_REFUSALS = frozenset((
    "unsupported_region", "instruction_view", "data_guard",
    "observation_boundary", "compile_failure",
))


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


def execution_evidence(report, requested_engine):
    """Remove only the supported diagnostic schema from guest comparison."""
    stats = report.get("execution", MISSING)
    fraction = None
    total = None
    if stats is MISSING:
        if requested_engine == "native":
            raise ValueError("native engine requested but execution evidence is missing")
        stats = None
    else:
        if (not isinstance(stats, dict)
                or stats.keys() != NATIVE_COUNTERS | {"engine", "fallback"}
                or stats.get("engine") != "native"):
            raise ValueError("unsupported execution schema; expected current native CPU counters")
        refusals = stats["fallback"]
        if not isinstance(refusals, dict) or refusals.keys() != NATIVE_REFUSALS:
            raise ValueError("unsupported execution.fallback schema")
        for name, value in [(key, stats[key]) for key in sorted(NATIVE_COUNTERS)] + [
            (f"fallback.{key}", refusals[key]) for key in sorted(NATIVE_REFUSALS)
        ]:
            if type(value) is not int or not 0 <= value <= 2**64 - 1:
                raise ValueError(f"expected an unsigned 64-bit integer execution.{name}")
        productive = stats["entries"] - stats["zero_retirement_entries"]
        native = stats["native_retired"]
        if (productive < 0 or native < productive
                or (native > 0) != (productive > 0)):
            raise ValueError("inconsistent native entry and retirement accounting")
        if requested_engine != "native":
            raise ValueError("reference engine requested but native execution evidence was reported")
        total = native + stats["reference_retired"]
        fraction = native / total if total else None
        del report["execution"]
    return {
        "stats": stats,
        "cpu_total_retired": total,
        "cpu_native_retirement_fraction": fraction,
        "rsp_native_retirement_fraction": None,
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


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[1])
    parser.add_argument("--fields", type=int, default=120)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--timeout", type=float, metavar="SECONDS",
                        help="host wall-clock limit for each cartridge run")
    parser.add_argument("--format", choices=("text", "json"), default="text",
                        help="summary format (default: text)")
    parser.add_argument("--engine", action="append", choices=("reference", "native"),
                        help="CPU engine; repeat once per BUILD, in build order")
    parser.add_argument("--arg", action="append", default=[], help="extra cartridge run option")
    parser.add_argument("rom")
    parser.add_argument("builds", nargs="+", metavar="BUILD", help="path to a headless executable")
    args = parser.parse_args()
    if args.runs < 1 or args.fields < 1:
        parser.error("--runs and --fields must be at least 1")
    if args.timeout is not None and (not math.isfinite(args.timeout) or args.timeout <= 0):
        parser.error("--timeout must be a finite positive number of seconds")
    engines, engine_arguments = selected_engines(parser, args)

    # Anchor even a bare filename to this directory. Letting subprocess
    # search PATH can run a different executable than the one we record.
    executables = [Path(build).absolute() for build in args.builds]
    digests = [executable_sha256(path) for path in executables]
    count = len(executables)
    samples = [[] for _ in executables]
    execution_samples = [[] for _ in executables]
    reference = None
    native_retirement_total = None
    optional = {}
    for round_index in range(args.runs):
        for offset in range(count):
            index = (round_index + offset) % count
            command = [str(executables[index]), "cartridge", "run", "--format", "json",
                       "--fields", str(args.fields), *engine_arguments[index], *args.arg, args.rom]
            start = time.perf_counter()
            try:
                result = subprocess.run(command, capture_output=True, timeout=args.timeout)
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
                report = read_report(result.stdout)
                execution = execution_evidence(report, engines[index])
                total = execution["cpu_total_retired"]
                if total is not None:
                    if native_retirement_total is not None and total != native_retirement_total:
                        raise ValueError("total CPU retirements differ between native samples: "
                                         f"baseline {native_retirement_total}; current {total}")
                    native_retirement_total = total
                # Earlier v2 builds lack some observations. Require stable
                # presence per executable and agreement wherever available.
                save = report.get("save")
                if isinstance(save, dict):
                    if "busy" in save and type(save["busy"]) is not bool:
                        raise ValueError("expected a boolean save.busy")
                    compare_optional(optional, digests[index], save, "busy", "save.")
                compare_optional(optional, digests[index], report, "eeprom_activity")
                # Preserve JSON types, even where Python equality equates
                # values such as false and 0. Ignore key order and whitespace.
                comparable = json.dumps(report, sort_keys=True, allow_nan=False)
                if reference is None:
                    fields, requests, ticks, halted = observed_progress(report, args.fields)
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

    mixed = False
    for name, by_build in optional.items():
        if len(set(by_build.values())) > 1:
            mixed = True
            print(f"Some builds omit {name}. Compared it only where available.", file=sys.stderr)
    results = []
    for build, digest, engine, wall_seconds, execution in zip(
        args.builds, digests, engines, samples, execution_samples,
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
            print("  RSP native retirement coverage unavailable; use --format json for all samples")
        else:
            results.append({
                "path": build,
                "executable_sha256": digest,
                "requested_engine": engine,
                "wall_seconds": wall_seconds,
                "execution_samples": execution,
                "best_wall_seconds": seconds,
                "vi_fields_per_second": fields_per_second,
                "guest_ticks_per_second": ticks_per_second,
                "guest_clock_ratio": clock_ratio,
            })

    if args.format == "json":
        print(json.dumps({
            "format": "pinch64-throughput-benchmark",
            "version": 1,
            "requested_fields": args.fields,
            "completed_requests": requests,
            "completed_vi_fields": fields,
            "guest_ticks": ticks,
            "halted": halted,
            "builds": results,
        }, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
