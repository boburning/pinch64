#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Walk the pinned nemu64-test ROM through `pinch64 cartridge run`.

Run the unmodified suite once. For a diagnostic walk past guest stops,
apply skip.patch to a separate checkout and use a fresh output directory.
Only that hook synchronizes progress and implements NEMU64_SKIP_TESTS.
Keep output.txt, report.json and skips.json for diagnosis. Only a complete
summary produces baseline.json.

Usage: walk.py NEMU_DIR PINCH64_BIN OUT_DIR [--fields N] [--no-render] [--resume]
NEMU_DIR is a checkout of the pinned revision. Put nust64 on PATH.
PINCH64_BIN is a headless build with the `rdp` feature
unless --no-render is given.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import signal
import subprocess
import sys
import tempfile

REPOSITORY = "https://github.com/thelemmy/nemu64-test"
REVISION = "9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c"
SUMMARY = "Finished in"
ROM = "target/mips-nintendo64-none/release/n64-systemtest.z64"
PATCH = Path(__file__).with_name("skip.patch")


def sha256_file(path):
    with open(path, "rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def git_source(args):
    """Identify the files actually built, including staged and untracked edits."""
    def git(*command):
        result = run_command(
            ["git", *command], cwd=args.nemu_dir,
            phase="checking ROM source", timeout=30,
        )
        if result.returncode:
            sys.exit(f"cannot check ROM source: {result.stderr}")
        return result.stdout

    revision = git("rev-parse", "HEAD").strip()
    if revision != REVISION:
        sys.exit(f"{args.nemu_dir} is at {revision}, not the pinned {REVISION}")
    # Compare the actual runner with the pinned blob, including staged edits.
    # A failed reverse check must never turn a partial hook into a stock run.
    runner = "src/tests/mod.rs"
    patch_sha256 = None
    if git("hash-object", runner) != git("rev-parse", f"HEAD:{runner}"):
        git("apply", "--reverse", "--check", str(PATCH.resolve()))
        patch_sha256 = sha256_file(PATCH)
    names = git("ls-files", "--cached", "--others", "--exclude-standard", "-z")
    digest = hashlib.sha256()
    for name in sorted(set(names.rstrip("\0").split("\0"))):
        path = Path(args.nemu_dir, name)
        if not name or "\ufffd" in name or path.is_symlink():
            sys.exit("ROM source needs regular files with UTF-8 paths")
        if path.exists() and not path.is_file():
            sys.exit(f"unsupported ROM source entry: {name}")
        entry = [name, sha256_file(path) if path.exists() else None,
                 path.stat().st_mode & 0o111 if path.exists() else None]
        digest.update(json.dumps(entry, ensure_ascii=True).encode("ascii") + b"\n")
    return digest.hexdigest(), patch_sha256


def run_identity(args):
    # Hash relevant overrides, never publish environment values or host names.
    overrides = {
        name: hashlib.sha256(value.encode()).hexdigest()
        for name, value in sorted(os.environ.items())
        if name in {"CARGO_HOME", "CARGO_ENCODED_RUSTFLAGS", "RUSTUP_HOME",
                    "RUSTUP_TOOLCHAIN", "RUSTFLAGS", "RUSTC", "RUSTC_WRAPPER",
                    "RUSTC_WORKSPACE_WRAPPER"}
        or name.startswith(("CARGO_BUILD_", "CARGO_TARGET_", "CARGO_PROFILE_",
                            "PINCH64_RDP_", "PINCH64_NATIVE_", "PARALLEL_RDP_", "VK_", "MESA_",
                            "LP_", "LD_", "DYLD_"))
    }
    try:
        source_sha256, patch_sha256 = git_source(args)
        return {
            "pinch64_sha256": sha256_file(args.pinch64),
            "pinch64_source": args.pinch64_source,
            "source_provenance": "caller-supplied" if args.pinch64_source else "unavailable",
            "nemu64_revision": REVISION,
            "nemu64_source_sha256": source_sha256,
            "skip_patch_sha256": patch_sha256,
            "walker_sha256": sha256_file(__file__),
            "options": {"fields": args.fields, "render": args.render, "engine": args.engine},
            "host": {"os": platform.system(), "arch": platform.machine(), "release": platform.release()},
            "environment_sha256": overrides,
        }
    except OSError as error:
        sys.exit(f"cannot identify walk inputs: {error}")


def check_identity(args, expected):
    if run_identity(args) != expected:
        sys.exit("walk inputs changed; keep these results and start a fresh output directory")


def write_json(path, value):
    """Do not leave a truncated resume record after interruption."""
    descriptor, temporary = tempfile.mkstemp(dir=Path(path).parent, prefix=".walk-")
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8") as file:
            json.dump(value, file, indent=1)
            file.write("\n")
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def load_skips(path, identity):
    try:
        with open(path, encoding="utf-8") as file:
            record = json.load(file)
        if (not isinstance(record, dict)
                or record.get("format") != "pinch64-nemu64-skips"
                or record.get("version") != 1
                or record.get("identity") != identity):
            raise ValueError("legacy or incompatible run identity")
        skips = record["skips"]
        if not isinstance(skips, dict) or any(
            not isinstance(name, str) or not name or "\n" in name or "\r" in name
            or not isinstance(reason, str) or not reason
            for name, reason in skips.items()
        ):
            raise ValueError("malformed skip entries")
        if skips and identity["skip_patch_sha256"] is None:
            raise ValueError("unpatched ROM cannot skip tests")
        return skips
    except (OSError, ValueError, KeyError) as error:
        sys.exit(f"cannot resume: {error}; keep these results and start a fresh output directory")


def save_skips(path, identity, skips):
    write_json(path, {"format": "pinch64-nemu64-skips", "version": 1,
                      "identity": identity, "skips": skips})


def stop_command(process):
    # Do not wait for inherited stdout/stderr handles after a timeout.
    # Cargo can still have a compiler or ROM packer running in its group.
    if os.name == "posix":
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    elif process.poll() is None:
        try:
            subprocess.run(
                ["taskkill.exe", "/T", "/F", "/PID", str(process.pid)],
                capture_output=True, timeout=5,
            )
        except (OSError, subprocess.TimeoutExpired):
            pass
        if process.poll() is None:
            process.kill()
    process.wait(timeout=5)


def run_command(command, *, phase, timeout, **kwargs):
    # A descendant can retain a pipe after the leader exits. Regular
    # scratch files let the parent read a bounded tail without waiting
    # for EOF, including on Windows where communicate uses reader threads.
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        try:
            process = subprocess.Popen(
                command, start_new_session=os.name == "posix",
                stdout=stdout, stderr=stderr, **kwargs,
            )
        except OSError as error:
            sys.exit(f"{phase}: cannot start command: {error}")
        try:
            process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            stop_command(process)
            tails = []
            for stream in (stdout, stderr):
                stream.seek(max(0, stream.tell() - 2048))
                tails.append(stream.read(2048).decode(errors="replace"))
            sys.exit(f"{phase}: host timeout after {timeout}s\n"
                     f"stdout tail: {tails[0]}\nstderr tail: {tails[1]}")
        except BaseException:
            stop_command(process)
            raise
        stdout.seek(0)
        stderr.seek(0)
        return subprocess.CompletedProcess(
            command, process.returncode, stdout.read().decode(errors="replace"),
            stderr.read().decode(errors="replace"),
        )


def positive_seconds(value):
    seconds = int(value)
    if seconds < 1:
        raise argparse.ArgumentTypeError("expected positive seconds")
    return seconds


def validate_stop(report, budget):
    """Check the v2 evidence used to attribute a missing summary."""
    if (report["format"] != "pinch64-cartridge-run" or report["version"] != 2
            or report["requested_fields"] != budget):
        raise ValueError("unexpected report format or field budget")
    viewer = report["is_viewer"]
    if viewer["output_found"] != (SUMMARY in viewer["output"]):
        raise ValueError("inconsistent summary marker")
    fields, halt = report["fields"], report["halt"]
    if not 1 <= len(fields) <= budget:
        raise ValueError("invalid request count")
    for index, field in enumerate(fields, 1):
        halted = index == len(fields) and halt is not None
        valid = ("halted",) if halted else ("field", "no_field")
        if field["index"] != index or field["outcome"] not in valid:
            raise ValueError("inconsistent field sequence or halt")
    if halt is None:
        if not viewer["output_found"] and len(fields) != budget:
            raise ValueError("stopped before the guest field budget without a halt")
        return
    if halt["kind"] in ("render", "other"):
        raise ValueError(f"host execution failed: {halt}")
    if not (halt["kind"] in {
        "unsupported_instruction", "rsp_unsupported_instruction",
        "unsupported_address", "address_error", "tlb_shutdown",
    } or re.fullmatch(r"stalled_[a-z0-9_]+_delivered", halt["kind"])):
        raise ValueError(f"unexpected halt: {halt}")
    if (not re.fullmatch(r"0x[0-9A-Fa-f]{16}", halt["pc"])
            or halt["detail"] is not None and not isinstance(halt["detail"], str)
            or type(halt["ticks"]) is not int or halt["ticks"] < 0
            or halt["ticks"] != fields[-1]["ticks"]):
        raise ValueError("invalid halt details")


def run_rom(args, skips):
    env = dict(os.environ, NEMU64_SKIP_TESTS="\n".join(skips))
    build = run_command(
        ["cargo", "run", "--locked", "--release", "-q"],
        cwd=args.nemu_dir, env=env, phase="building the ROM", timeout=args.build_timeout,
    )
    if build.returncode != 0:
        sys.exit(f"building the ROM failed:\n{build.stderr}")
    command = [
        args.pinch64, "cartridge", "run", os.path.join(args.nemu_dir, ROM),
        "--fields", str(args.fields), "--expansion-pak", "--is-viewer",
        "--until-output", SUMMARY, "--format", "json",
    ]
    if args.render:
        command.append("--render")
    if args.engine == "native":
        command.extend(["--engine", "native"])
    process = run_command(command, phase="running Pinch64", timeout=args.run_timeout)
    try:
        report = json.loads(process.stdout)
        viewer = report["is_viewer"]
        output = viewer["output"]
        if not isinstance(output, str) or not isinstance(report["fields"], list):
            raise ValueError("invalid output or fields")
        found = viewer["output_found"]
        dropped = viewer["dropped"]
        if not isinstance(found, bool) or not isinstance(dropped, int):
            raise ValueError("invalid IS-Viewer status")
    except (ValueError, KeyError, TypeError) as error:
        sys.exit(f"invalid Pinch64 report (exit {process.returncode}): {error}\n"
                 f"{process.stdout[-2048:]}\n{process.stderr[-2048:]}")
    with open(os.path.join(args.out_dir, "output.txt"), "w", encoding="utf-8") as file:
        file.write(output)
    if dropped:
        sys.exit(f"the IS-Viewer dropped {dropped} bytes")
    # --until-output returns 1 for a missing summary. A process failure
    # or renderer failure must never turn into a guest test skip.
    if process.returncode != (0 if found else 1):
        sys.exit(f"unexpected Pinch64 exit {process.returncode}: {process.stderr[-2048:]}")
    try:
        validate_stop(report, args.fields)
    except (KeyError, TypeError, ValueError) as error:
        sys.exit(f"invalid Pinch64 report: {error}")
    return command[1:], report


def instruction_location(elf, headers, pc, word):
    """Map one direct-mapped CPU fetch in the pinned, uncompressed ELF."""
    header = headers["ElfHeader"]
    if header["Machine"]["Name"] != "EM_MIPS" or header["Type"] != "Executable (0x2)":
        return None

    # Only the pinned linker's identity-mapped KSEG0 loads. Include zero
    # fill in the ambiguity check, never as a source of instruction bytes.
    loads = []
    for entry in headers["ProgramHeaders"]:
        segment = entry["ProgramHeader"]
        if segment["Type"]["Name"] != "PT_LOAD":
            continue
        base, size = segment["VirtualAddress"], segment["MemSize"]
        if (any(type(segment[k]) is not int for k in
                ("VirtualAddress", "PhysicalAddress", "MemSize", "FileSize", "Offset"))
                or base != segment["PhysicalAddress"]
                or not 0xFFFFFFFF80000000 <= base <= base + size <= 0xFFFFFFFF80800000
                or not 0 <= segment["FileSize"] <= size
                or not 0 <= segment["Offset"] <= len(elf) - segment["FileSize"]):
            return None
        if base < pc + 4 and pc < base + size:
            loads.append(segment)
    load, = loads
    base = load["VirtualAddress"]
    offset = load["Offset"] + pc - base
    if (load["Flags"]["Value"] != 5  # PF_R | PF_X
            or not base <= pc <= base + load["FileSize"] - 4
            or elf[offset:offset + 4] != word):
        return None

    # An enclosing symbol alone can describe a different mapping or alias.
    functions = (item["Symbol"] for item in headers["Symbols"])
    fn, = (s for s in functions if s["Type"]["Name"] == "Function"
           and s["Value"] < pc + 4 and pc < s["Value"] + s["Size"])
    section, = (s["Section"] for s in headers["Sections"]
                if s["Section"]["Index"] == fn["Section"]["Value"])
    start, end = fn["Value"], fn["Value"] + fn["Size"]
    name = fn["Name"]["Name"]
    section_end = section["Address"] + section["Size"]
    if (not isinstance(name, str) or not name or "\ufffd" in name
            or type(start) is not int or type(end) is not int or start % 4
            or any(type(section[k]) is not int for k in ("Address", "Size", "Offset"))
            or section["Type"]["Name"] != "SHT_PROGBITS"
            or section["Flags"]["Value"] != 6  # SHF_ALLOC | SHF_EXECINSTR
            or section["Offset"] + pc - section["Address"] != offset
            or not base <= section["Address"] <= start <= pc <= end - 4
            or not end <= section_end <= base + load["FileSize"]):
        return None
    return name, pc - start, offset


def stop_location(report, rom, reader):
    """Optional, descriptive only. Never use this to choose a test or a skip."""
    halt = report["halt"]
    if not halt or halt["kind"] != "unsupported_instruction":
        return None
    match = re.fullmatch(r"word 0x([0-9A-Fa-f]{8})", halt["detail"] or "")
    pc = int(halt["pc"], 16)
    if not match or pc % 4:
        return None
    try:
        image = rom.read_bytes()
        if (image[:4] != bytes.fromhex("80371240")
                or hashlib.sha256(image).hexdigest() != report.get("cartridge_sha256")):
            return None
        # libdragon IPL3 takes the first aligned ELF. Read it from this
        # round's verified image, never a separately linked or later file.
        offset = next(i for i in range(0x1000, len(image), 0x100)
                      if image[i:i + 4] == b"\x7fELF")
        elf = memoryview(image)[offset:]
        if elf[:6] != b"\x7fELF\x02\x02":  # ELF64, big-endian
            return None
        with tempfile.TemporaryFile() as source:
            source.write(elf)
            source.seek(0)
            result = run_command(
                [reader, "--headers", "--symbols", "--demangle", "--elf-output-style=JSON", "-"],
                phase="reading the embedded ELF", timeout=15, stdin=source,
            )
        if result.returncode or result.stderr:
            return None
        headers, = json.loads(result.stdout)
        entry = int.from_bytes(image[8:12], "big")
        if (not 0x80000000 <= entry < 0x80800000
                or headers["ElfHeader"]["Entry"] != (0xFFFFFFFF00000000 | entry)):
            return None
        location = instruction_location(elf, headers, pc, bytes.fromhex(match[1]))
        if location:
            name, displacement, file_offset = location
            return name, displacement, offset + file_offset
    except (OSError, SystemExit, StopIteration, KeyError, TypeError, ValueError, RecursionError):
        # run_command reports missing tools and host deadlines with SystemExit.
        # A missing or ambiguous diagnostic cannot change a committed result.
        return None
    return None


def describe(report, fields):
    halt = report["halt"]
    if halt is None:
        return f"no summary within {fields} field requests"
    detail = f": {halt['detail']}" if halt["detail"] else ""
    return f"{halt['kind']}{detail} (PC {halt['pc']})"


def explain_stop(args, report):
    if not args.explain_stops:
        return
    location = stop_location(report, Path(args.nemu_dir) / ROM, args.explain_stops)
    if location:
        symbol, displacement, offset = location
        print(f"static candidate {json.dumps(symbol)} +{displacement:#x} "
              f"at ROM offset {offset:#x} (SHA-256 {report['cartridge_sha256']})",
              flush=True)
    else:
        print("no verified static location for this stop", flush=True)


# What follows `Test 'NAME'` in the ROM's three failure reports
# (src/tests/mod.rs): optional arguments, then the kind of failure. The
# arguments are matched greedily, so a message containing `' failed: ` would
# be split at the wrong place; no message in the pinned source does that.
FAILURE = re.compile(
    r"(?: with '(?P<input>.*)'| with unknown arguments)?"
    r" failed(?: with (?P<exception>(?:unknown )?exception))?: (?P<message>.*)"
)
# src/tests/mod.rs at REVISION prints only nonempty categories, in this
# order. Each complete statistic ends with a newline; a blank line then
# separates the optional slowest-test report from the summary.
CATEGORIES = ("Base", "Timing", "Cycle", "CP0-hazards", "Poorly-understood-quirk")
STATISTIC = re.compile(
    r"([^:]+): Failed ([0-9]+) of ([0-9]+) tests \(([0-9]+)% success rate\)\n"
)


def results(output, skips):
    """One entry per test the ROM ran or skipped, in ROM order.

    A failure report belongs to the test that is running: the ROM prints it
    after the test body and before the next test starts. Names are not
    unique, so entries are not keyed by name. A name in the skip list skips
    every test with that name.
    """
    tests, current, failed = [], None, 0
    seen = {}
    # The message of the report being read. The ROM ends each report with a
    # blank line, so lines before it continue a multi-line message.
    message = None
    for line in output.splitlines():
        started = re.fullmatch(r"(Running|Skipping) (.*)\.\.\.", line)
        if message is not None:
            if line and not started:
                message["message"] += "\n" + line
                continue
            message = None
        if started:
            name = started[2]
            seen[name] = seen.get(name, 0) + 1
            entry = {"name": name}
            if seen[name] > 1:
                entry["occurrence"] = seen[name]
            if started[1] == "Running":
                entry["status"] = "pass"
            else:
                entry.update(status="blocked", stop=skips[name])
            tests.append(entry)
            current = entry if started[1] == "Running" else None
        elif line.startswith("Test '"):
            prefix = f"Test '{current['name']}'" if current else None
            match = prefix and line.startswith(prefix) and FAILURE.fullmatch(line[len(prefix):])
            if not match:
                sys.exit(f"a failure report does not belong to the running test: {line}")
            current["status"] = "fail"
            failure = {"input": match["input"], "message": match["message"]}
            if match["exception"]:
                failure["kind"] = match["exception"]
            current.setdefault("failures", []).append(failure)
            message = failure
            failed += 1
    # A missing or partial count is not a zero-failure summary. Base can be
    # absent when only another category has executed tests.
    summary = re.search(r"^Finished in [0-9]+\.[0-9]{2}s\. ", output, re.M)
    if summary is None:
        sys.exit("the ROM's summary is missing or malformed")
    reported, previous = 0, -1
    for line in output[summary.end():].splitlines(keepends=True):
        if line == "\n":
            break
        stat = STATISTIC.fullmatch(line)
        if stat is None or stat[1] not in CATEGORIES:
            sys.exit("the ROM's summary has an incomplete or malformed statistic")
        category = CATEGORIES.index(stat[1])
        failures, total, percent = map(int, stat.group(2, 3, 4))
        if (category <= previous or total == 0 or failures > total
                or percent != (total - failures) * 100 // total):
            sys.exit("the ROM's summary has inconsistent categories or counts")
        reported += failures
        previous = category
    if previous == -1:
        sys.exit("the ROM's summary has no statistics")
    if failed != reported:
        sys.exit(f"parsed {failed} failure reports, but the ROM's summary disagrees")
    return tests


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("nemu_dir")
    parser.add_argument("pinch64")
    parser.add_argument("out_dir")
    parser.add_argument("--build-timeout", type=positive_seconds, default=600)
    parser.add_argument("--run-timeout", type=positive_seconds, default=300)
    parser.add_argument("--fields", type=int, default=6000)
    parser.add_argument("--no-render", dest="render", action="store_false")
    parser.add_argument("--engine", choices=("reference", "native"), default="reference",
                        help="native requires a native-cpu build; report actual coverage separately")
    parser.add_argument("--explain-stops", metavar="LLVM_READOBJ",
                        help="print optional static CPU stop candidates from each embedded ELF")
    parser.add_argument("--pinch64-source", metavar="COMMIT",
                        help="caller-supplied source commit of the staged executable; not inferred")
    parser.add_argument(
        "--resume", action="store_true",
        help="start from the skips recorded in OUT_DIR/skips.json",
    )
    args = parser.parse_args()

    if args.fields <= 0:
        parser.error("--fields must be positive")
    if args.pinch64_source and not re.fullmatch(r"[0-9a-f]{40}", args.pinch64_source):
        parser.error("--pinch64-source must be a full lowercase Git commit")
    args.pinch64 = os.path.abspath(args.pinch64)
    args.nemu_dir = os.path.abspath(args.nemu_dir)
    identity = run_identity(args)

    os.makedirs(args.out_dir, exist_ok=True)
    skips_path = os.path.join(args.out_dir, "skips.json")
    skips = {}
    if args.resume:
        skips = load_skips(skips_path, identity)
    elif any(os.path.exists(os.path.join(args.out_dir, name)) for name in
             ("skips.json", "baseline.json", "output.txt", "report.json")):
        sys.exit("walk results already exist; use --resume or a fresh output directory")
    save_skips(skips_path, identity, skips)
    hooked = identity["skip_patch_sha256"] is not None
    print("ROM runner: " + ("skip.patch" if hooked else "unpatched"), flush=True)
    while True:
        check_identity(args, identity)
        command, report = run_rom(args, skips)
        check_identity(args, identity)
        write_json(os.path.join(args.out_dir, "report.json"), report)
        output = report["is_viewer"]["output"]
        started = re.findall(r"^(Running|Skipping) (.*)\.\.\.\n", output, re.M)
        print(
            f"round {len(skips) + 1}: {len(report['fields'])} requests, "
            f"{len(started)} tests started or skipped, halt {report['halt']}",
            flush=True,
        )
        for action, name in started:
            if action == "Running" and name in skips:
                sys.exit(f"no progress: the ROM ran an already skipped test: {name}")
            if action == "Skipping" and name not in skips:
                sys.exit(f"unexpected skip: {name}")
        if report["is_viewer"]["output_found"]:
            break
        reason = describe(report, args.fields)
        if not hooked:
            # Upstream can enter a test with the final PI write still pending.
            explain_stop(args, report)
            sys.exit(f"unpatched ROM: {reason}; no test attributed. "
                     "For a diagnostic walk apply skip.patch and use a fresh output directory")
        # Even the hook can stop partway through the next progress message.
        if not started or started[-1][0] != "Running" or not output.endswith("\n"):
            sys.exit("the stop cannot be attributed to a test")
        print(f"blocked {started[-1][1]}: {reason}", flush=True)
        skips[started[-1][1]] = reason
        save_skips(skips_path, identity, skips)
        explain_stop(args, report)

    tests = results(output, skips)
    summary = re.search(r"^Finished in .*$", output, re.M)[0]
    baseline = {
        "format": "pinch64-nemu64-baseline",
        "version": 2,
        "identity": identity,
        "observed": {
            "pinch64_version": report.get("pinch64_version"),
            "host": report.get("host"),
            "renderer": report.get("renderer"),
            "execution": report.get("execution"),
            "cartridge_sha256": report.get("cartridge_sha256"),
        },
        "nemu64_test": {
            "repository": REPOSITORY,
            "revision": REVISION,
            "skip_patch_sha256": identity["skip_patch_sha256"],
        },
        "command": ["pinch64"] + [
            "ROM.z64" if part.endswith(".z64") else part for part in command
        ],
        "summary": summary,
        "tests": tests,
    }
    write_json(os.path.join(args.out_dir, "baseline.json"), baseline)
    counts = {}
    for test in baseline["tests"]:
        counts[test["status"]] = counts.get(test["status"], 0) + 1
    print(summary)
    print(", ".join(f"{count} {status}" for status, count in sorted(counts.items())))


if __name__ == "__main__":
    main()
