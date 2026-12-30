# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the survey, its checkpoints and the inventory merge with authored child reports."""
from contextlib import redirect_stderr, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch


survey = runpy.run_path(str(Path(__file__).with_name("survey.py")))
site = runpy.run_path(str(Path(__file__).parents[1] / "site" / "build.py"))
BUILD = "0123456789abcdef0123456789abcdef01234567"
FIELDS = 120
FIRST, TAIL, GAP = survey["windows"](FIELDS)
PLAIN, DITHERED = 0x3202, 0x311e
SILENT = hashlib.sha256(bytes(4 * 735)).hexdigest()


def image(title, code=b"NXXE", version=0, width=1):
    """A header-only big-endian image, stored 1, 2 or 4 bytes swapped."""
    data = bytearray(4096)
    data[:4] = b"\x80\x37\x12\x40"
    data[0x20:0x34] = title.ljust(20)[:20]
    data[0x34:0x3b] = b"OUTSIDE"
    data[0x3b:0x3f] = code
    data[0x3f] = version
    data[0x40:] = hashlib.sha256(title + code).digest() * 126
    for index in range(0, len(data), width):
        data[index:index + width] = data[index:index + width][::-1]
    return bytes(data)


def report(rom, pictures=lambda index: index, audible=lambda index: True, no_field=(), halt=None,
           save=None, renderer="driver 1", draws=lambda index: 0, control=PLAIN, fields=FIELDS):
    rows = []
    rate = {"clock_hz": 48681818, "clocks_per_sample": 1104}
    for index in range(fields if halt is None else halt):
        picture = pictures(index)
        missing = index in no_field
        row = {
            "index": index + 1, "outcome": "no_field" if missing else "field", "ticks": index + 1,
            "scanout": None if missing or picture is None else {
                "capture_stage": "renderer_scanout", "width": 640, "height": 240,
                "rgb_sha256": hashlib.sha256(str(picture).encode()).hexdigest()},
            "audio": {**rate, "frames": 735, "incomplete": False, "segments": [{**rate, "frames": 735}],
                      "pcm_sha256": "a" * 64 if audible(index) else SILENT},
            "rdp_draws": {"targets": [{"physical": "0x00100000", "width": 320, "bytes_per_pixel": 2,
                                       "triangles": int(draws(index)), "texture_rectangles": 0,
                                       "fill_rectangles": 0}],
                          "unassigned": 0, "omitted": 0, "publications": 0},
        }
        if not missing:
            row["vi_memory"] = {"registers": [f"0x{control:08X}"] + ["0x00000000"] * 13,
                                "physical": "0x00000000", "length": 4, "sha256": "b" * 64}
        rows.append(row)
    stop = None
    if halt is not None:
        rows.append({"index": halt + 1, "outcome": "halted", "ticks": halt + 1, "scanout": None,
                     "audio": None, "rdp_draws": {"targets": [], "unassigned": 0, "omitted": 0,
                                                  "publications": 0}})
        stop = {"kind": "unsupported_instruction", "detail": "private detail",
                "pc": "0x0000000080001234", "ticks": halt + 1}
    frames = 735 * (fields if halt is None else halt)
    exact = {"name": "exact", "version": 1, "costs": {}}
    sound = any(r["audio"] and r["audio"]["pcm_sha256"] != SILENT for r in rows)
    if save:
        save["initial_sha256"] = hashlib.sha256(b"\xff" * save["bytes"]).hexdigest()
    return {"format": "pinch64-cartridge-run", "version": 2, "renderer": renderer, "halt": stop,
            "expansion_pak": False, "requested_fields": fields, "timing_contract": "exact",
            "timing": {"schema": 1, "requested": exact,
                       "effective": [{"event": "boot", "request": 0, "ticks": 0, "profile": dict(exact)}]},
            "audio": {"frames": frames, "incomplete": False,
                      "pcm_sha256": "c" * 64 if sound else hashlib.sha256(bytes(4 * frames)).hexdigest()},
            "cartridge_sha256": survey["identity"](rom)["sha256"], "save": save, "fields": rows}


class Images(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def identity(self, data):
        path = self.root / "image"
        path.write_bytes(data)
        return survey["identity"](path)

    def test_byte_orders_share_one_canonical_identity(self):
        expected = {"sha256": hashlib.sha256(image(b"SURVEY TITLE", version=2)).hexdigest(),
                    "title": "SURVEY TITLE", "revision": "2", "region": "NTSC-U"}
        for width in (1, 2, 4):
            self.assertEqual(self.identity(image(b"SURVEY TITLE", version=2, width=width)), expected)
        # As the emulator, a length need only be a whole number of swap units.
        self.assertEqual(self.identity(image(b"ODD") + b"\0")["title"], "ODD")
        self.assertEqual(self.identity(image(b"ODD", width=2) + b"\0\0")["title"], "ODD")
        for bad in (b"\x00" * 4096, image(b"SHORT")[:64], image(b"SHORT", width=2) + b"\0",
                    image(b"SHORT", width=4) + b"\0\0"):
            with self.assertRaises(ValueError):
                self.identity(bad)

    def test_oversized_input_is_refused_before_read(self):
        with patch.object(Path, "open") as opened, patch.object(os, "fstat") as stat:
            stat.return_value.st_size = 252 * 1024 * 1024 + 1
            with self.assertRaisesRegex(ValueError, "length"):
                survey["identity"](self.root / "image")
            opened.return_value.__enter__.return_value.read.assert_not_called()

    def test_header_text_and_regions(self):
        for code, region in ((b"NXXJ", "NTSC-J"), (b"NXXP", "PAL"), (b"NXXD", "PAL (D)"),
                             (b"NXXZ", "PAL (Z)"), (b"NXXB", "PAL-M (B)"), (b"\x01\0\0E", "NTSC-U"),
                             (b"\0\0\0\0", "Unspecified (00), NTSC default"),
                             (b"NXX\x7f", "Country code 7F")):
            self.assertEqual(self.identity(image(b"T", code))["region"], region)
        self.assertEqual(self.identity(image(b"  TWO\x00\x01 WORDS\x1b "))["title"], "TWO WORDS")
        self.assertEqual(self.identity(image(b"TWENTY CHARACTERS OK"))["title"], "TWENTY CHARACTERS OK")
        self.assertEqual(self.identity(image("ﾎﾟｹﾓﾝ".encode("shift_jis")))["title"], "ﾎﾟｹﾓﾝ")
        self.assertEqual(self.identity(image(b" \0 "))["title"], "Untitled image NXXE")
        self.assertEqual(self.identity(image(b"\xff\xfe", b"\0\0\0\0"))["title"],
                         "Untitled image 00000000")

    def test_controller_pak_matches_the_host_formatter(self):
        # SHA-256 of `pinch64_host::new_controller_pak(0x70696e63683634)` at a7274a8.
        card = survey["formatted_pak"]()
        self.assertEqual(hashlib.sha256(card).hexdigest(),
                         "aa8fd4aba426dd6bef902fa6e081a4c6df6a266418288fd54f882b66b8b817e6")
        self.assertEqual(hashlib.sha256(survey["formatted_pak"](0x2a)).hexdigest(),
                         "1c83412c38a426b8a57973e958b6192993ec4dc2bc1090e8d65d62c33384a6a2")
        self.assertEqual(len(card), 32768)

    def test_scripts_are_valid_and_wait_before_input(self):
        seen = set()
        for name, build, _, _ in survey["ROUTES"]:
            rows = [line.split() for line in build(FIELDS).splitlines()]
            numbers = [int(row[0]) for row in rows]
            self.assertEqual(numbers, sorted(set(numbers)), name)
            self.assertEqual(rows[0], ["0", "0x0000", "0", "0"])
            self.assertEqual(numbers[1], FIRST)
            self.assertLess(numbers[-1], FIELDS)
            for _, buttons, x, y in rows:
                self.assertEqual(int(buttons, 16) & ~0xff3f, 0)
                self.assertTrue(-128 <= int(x) <= 127 and -128 <= int(y) <= 127)
            seen.add(build(FIELDS))
            self.assertIn("0x1000", build(FIELDS))
            self.assertIn("0x8000", build(FIELDS))
        self.assertEqual(len(seen), len(survey["ROUTES"]))


class Identify(unittest.TestCase):
    # Precomputed over image(b"PRIVATE IDENTITY") in canonical byte order.
    digest = "49fef5295827ea18c51a50e0c7c9d28b72c069b2c05dc9914b3d1b44f77a47c9"
    row = {"id": "0007", "size": "4096", "sha1": "8e88f2f7174bf6d05ea9c58ec234a60c973a7b91",
           "md5": "8368ff2400c7edb7e88aeeb1397c29a2", "crc": "c91e8813", "sha256": "", "status": ""}
    manifest = {"system_id": "24", "version": "20260101-123456", "sha256": "a" * 64}

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.rom = Path(tmp.name) / "private name.z64"
        self.rom.write_bytes(image(b"PRIVATE IDENTITY"))

    def identify(self, rows, error=None):
        before = self.rom.read_bytes() if self.rom.exists() else None
        catalog = {"load_catalog": lambda root: (self.manifest, rows)}
        out = io.StringIO()
        argv = ["identify", str(self.rom)]
        with patch.object(runpy, "run_path", return_value=catalog), redirect_stdout(out):
            if error:
                with self.assertRaisesRegex(SystemExit, error) as caught:
                    survey["main"](argv)
                self.assertNotIn(str(self.rom), str(caught.exception))
                self.assertEqual(out.getvalue(), "")
            else:
                self.assertEqual(survey["main"](argv), 0)
        if before is not None:
            self.assertEqual(self.rom.read_bytes(), before)
        return out.getvalue()

    def test_consistent_matches_are_private_and_bound_to_the_accepted_source(self):
        for width in (1, 2, 4):
            self.rom.write_bytes(image(b"PRIVATE IDENTITY", width=width))
            for kind, sha256 in (("candidate", ""), ("direct", self.digest)):
                result = self.identify([dict(self.row, sha256=sha256)])
                self.assertEqual(json.loads(result), {
                    "system": "24", "dat_version": self.manifest["version"],
                    "dat_sha256": self.manifest["sha256"], "archive_id": "0007",
                    "image_sha256": self.digest, "result": kind, "dump_status": "unmarked",
                })

    def test_direct_match_keeps_its_independent_dump_status(self):
        for status in ("baddump", "verified"):
            match = json.loads(self.identify([dict(self.row, status=status, sha256=self.digest)]))
            self.assertEqual((match["result"], match["dump_status"]), ("direct", status))

    def test_synthetic_image_is_unknown_to_the_pinned_catalog(self):
        with self.assertRaisesRegex(SystemExit, "no matching"):
            survey["main"](["identify", str(self.rom)])

    def test_ambiguous_conflicting_and_changed_inputs_stay_unresolved(self):
        self.identify([self.row, dict(self.row, id="0008", sha256=self.digest)], "ambiguous")
        for field in ("size", "sha1", "sha256", "md5", "crc"):
            row = dict(self.row, sha256=self.digest)
            row[field] = "1" * len(row[field])
            self.identify([row], "conflicting")
        data = self.rom.read_bytes()
        for changed in (data + b"\0", data[:-1] + bytes([data[-1] ^ 1])):
            self.rom.write_bytes(changed)
            self.identify([self.row], "no matching")
        self.rom.write_bytes(data[:-1])
        self.identify([self.row], "invalid")
        self.rom.unlink()
        self.identify([self.row], "unreadable")


class Classify(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.rom = Path(tmp.name) / "image"
        self.rom.write_bytes(image(b"CLASSIFY"))

    def verdict(self, **changes):
        return survey["classify"](report(self.rom, **changes), FIELDS)

    def test_each_boundary(self):
        still = lambda index: 0
        passed, detail = self.verdict()
        self.assertTrue(passed)
        self.assertIn(f"RDP draws in 0 of the last {TAIL} requests and {TAIL} distinct pictures", detail)
        self.assertIn(f"{FIELDS} of {FIELDS} requests had non-zero audio, {FIELDS // 2} of them", detail)
        cases = (
            (dict(halt=40), "Halted at request 41: unsupported_instruction at PC 0x0000000080001234."),
            (dict(pictures=lambda index: None), "No picture"),
            (dict(pictures=lambda index: None, draws=lambda index: 1), "No picture"),
            # A still interlaced picture alternates between two scanouts.
            (dict(pictures=lambda index: index % 2), "and 2 distinct pictures"),
            (dict(no_field=range(FIRST, FIRST + GAP)), f"{GAP} consecutive requests without a field"),
            (dict(pictures=lambda index: min(index, FIELDS - TAIL)), "and 1 distinct pictures"),
            # VI gamma dither gives every field a new digest, even on a frozen picture.
            (dict(control=DITHERED), "No continued activity: RDP draws in 0"),
            (dict(control=PLAIN | 4), "and 0 distinct pictures"),
            (dict(control=DITHERED, draws=lambda index: index < FIELDS - TAIL), "No continued activity"),
            (dict(pictures=still, draws=lambda index: index == FIELDS - 1), f"RDP draws in 1 of the last"),
            (dict(audible=lambda index: index < FIELDS // 2), "all audio in the second half was zero"),
        )
        for changes, text in cases:
            passed, detail = self.verdict(**changes)
            self.assertFalse(passed, text)
            self.assertIn(text, detail)
            self.assertNotIn("private detail", detail)

    def test_tolerated_variation(self):
        still = lambda index: 0
        # Field gaps before input and just after, a short later gap, three tail pictures,
        # one late sound, gamma without dither, and drawing on a still or dithered
        # picture all pass.
        for changes in (dict(no_field=range(0, FIRST + GAP - 1)),
                        dict(no_field=range(FIRST, FIRST + GAP - 1)),
                        dict(pictures=lambda index: min(index, FIELDS - TAIL + 2)),
                        dict(audible=lambda index: index == FIELDS - 1),
                        dict(pictures=still, draws=lambda index: index >= FIELDS - 2),
                        dict(control=PLAIN | 8),
                        dict(control=DITHERED, draws=lambda index: 3)):
            self.assertTrue(self.verdict(**changes)[0], changes)

    def test_draws_of_every_kind_count(self):
        for kind in ("texture_rectangles", "fill_rectangles", "unassigned", "omitted"):
            authored = report(self.rom, pictures=lambda index: 0)
            for row in authored["fields"][-2:]:
                (row["rdp_draws"]["targets"][0] if "rect" in kind else row["rdp_draws"])[kind] = 1
            self.assertTrue(survey["classify"](authored, FIELDS)[0], kind)

    def test_reject_incomplete_reports(self):
        short = report(self.rom)
        short["fields"].pop()
        long = report(self.rom)
        long["fields"].append(long["fields"][0])
        undrawn = report(self.rom)
        del undrawn["fields"][3]["rdp_draws"]
        unprobed = report(self.rom)
        del unprobed["fields"][3]["vi_memory"]
        for bad in (short, long, {"fields": []}, {}):
            with self.assertRaises(ValueError):
                survey["classify"](bad, FIELDS)
        for bad in (undrawn, unprobed):
            with self.assertRaises(KeyError):
                survey["classify"](bad, FIELDS)


class Survey(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.cache = self.root / "records"
        self.exe = self.root / "pinch64"
        self.exe.write_bytes(b"program")
        self.easy = self.root / "private easy.z64"
        self.menu = self.root / "private menu.v64"
        self.stuck = self.root / "private stuck.n64"
        self.easy.write_bytes(image(b"EASY GAME", b"NEGE"))
        self.menu.write_bytes(image(b"MENU GAME", b"NMGP", 1, width=2))
        self.stuck.write_bytes(image(b"STUCK GAME", b"NSGJ", width=4))
        self.change = lambda command, result: None
        self.calls = []
        self.environment = patch.dict(os.environ)
        self.environment.start()
        self.addCleanup(self.environment.stop)
        for name in [name for name in os.environ if name.startswith("PINCH64_")]:
            del os.environ[name]

    def child(self, command, capture_output, timeout):
        self.calls.append(command)
        self.assertTrue(capture_output)
        self.assertEqual(timeout, 10)
        self.assertEqual(command[:6], [str(self.exe), "cartridge", "run", "--render", "--format", "json"])
        self.assertEqual(command[6], "--fields")
        self.assertEqual(command[8:11], ["--rdp-draws", "--vi-memory", "4"])
        fields = int(command[7])
        script = Path(command[command.index("--input") + 1]).read_bytes()
        rom = Path(command[-1])
        pak = "--controller-pak" in command
        if pak:
            card = Path(command[command.index("--controller-pak") + 1]).read_bytes()
            self.assertEqual(card, survey["formatted_pak"]())
        self.assertEqual(script, survey["ROUTES"][pak][1](fields).encode("ascii"))
        still = dict(pictures=lambda index: 0, fields=fields)
        if rom == self.menu:
            result = report(rom, save={"kind": "sram", "bytes": 32768},
                            **(dict(fields=fields) if pak else still))
        elif rom == self.stuck:
            result = report(rom, **({"halt": 7} if pak else still))
        else:
            result = report(rom, save={"kind": "eeprom", "bytes": 512}, fields=fields)
        result["input"] = {"source": "script", "script_sha256": hashlib.sha256(script).hexdigest()}
        if pak:
            result["paks"] = [{"kind": "controller", "initial_sha256": hashlib.sha256(card).hexdigest()},
                              None, None, None]
        result["expansion_pak"] = "--expansion-pak" in command
        result = self.change(command, result) or result
        failed = result.get("halt") is not None or result.get("format") == "pinch64-cartridge-startup"
        return subprocess.CompletedProcess(command, int(failed),
                                           json.dumps(result).encode(), b"private stderr")

    def run_survey(self, *roms, options=(), status=0, out="records.json"):
        self.calls.clear()
        target = self.root / out
        argv = ["run", "--fields", str(FIELDS), "--timeout", "10", "--cache", str(self.cache),
                "--out", str(target), "--build", BUILD, "--host", "Test host", "--renderer",
                "driver 1", "--date", "2026-12-15", *options, str(self.exe), *map(str, roms)]
        stdout, stderr = io.StringIO(), io.StringIO()
        with (patch.object(subprocess, "run", self.child), redirect_stdout(stdout),
              redirect_stderr(stderr)):
            result = survey["main"](argv)
        self.assertEqual(result, status, stderr.getvalue())
        text = target.read_text(encoding="utf-8")
        for private in ("private", str(self.root), ".z64", ".v64", ".n64"):
            self.assertNotIn(private, text + stdout.getvalue() + stderr.getvalue())
        return site["validate_inventory"](json.loads(text))["revisions"], stdout.getvalue(), stderr.getvalue()

    def test_routes_outcomes_and_public_records(self):
        records, out, _ = self.run_survey(self.stuck, self.menu, self.easy,
                                          options=["--expansion-pak"])
        self.assertEqual([len([c for c in self.calls if c[-1] == str(rom)])
                          for rom in (self.easy, self.menu, self.stuck)], [1, 2, 2])
        self.assertTrue(all("--expansion-pak" in call for call in self.calls))
        self.assertIn("1 failed, 2 passed ; 0 not surveyed", out)
        self.assertEqual(
            [(r["title"], r["revision"], r["region"], r["save_board"]) for r in records],
            [("EASY GAME", "0", "NTSC-U", "EEPROM 4 Kibit"), ("MENU GAME", "1", "PAL", "SRAM 32 KiB"),
             ("STUCK GAME", "0", "NTSC-J", None)])
        for record, rom in zip(records, (self.easy, self.menu, self.stuck)):
            self.assertEqual(record["sha256"], survey["identity"](rom)["sha256"])
            self.assertEqual(record["image"], "Privately held retail cartridge image")
            (seen,) = record["observations"]
            self.assertEqual(seen["id"], f"survey-{record['sha256'][:12]}-0123456-8mib")
            self.assertEqual((seen["build"], seen["host"], seen["tested_at"], seen["rdram_mib"]),
                             (BUILD, "Test host; renderer driver 1", "2026-12-15", 8))
            self.assertEqual(seen["evidence"], [])
        seen = [record["observations"][0] for record in records]
        self.assertEqual([(o["outcome"], o["level"]) for o in seen],
                         [("passed", "Boots"), ("passed", "Boots"), ("failed", None)])
        self.assertIn("Route start-a:", seen[0]["setup"])
        self.assertIn("Route varied-pak:", seen[1]["setup"])
        self.assertIn("Route start-a first ended failed: No continued activity", seen[1]["result"])
        self.assertTrue(seen[2]["result"].startswith("Halted at request 8:"))

    def test_resume_reuses_records_and_binds_the_recipe(self):
        def interrupt(command, result):
            if command[-1] == str(self.menu):
                raise KeyboardInterrupt

        self.change = interrupt
        with self.assertRaises(KeyboardInterrupt):
            self.run_survey(self.easy, self.menu)
        self.assertFalse((self.root / "records.json").exists())
        self.change = lambda *args: None
        records, out, _ = self.run_survey(self.menu, self.easy, options=["--date", "2026-12-16"])
        self.assertEqual({c[-1] for c in self.calls}, {str(self.menu)})
        self.assertIn("(reused)", out)
        self.assertEqual([r["observations"][0]["tested_at"] for r in records],
                         ["2026-12-15", "2026-12-16"])
        with self.assertRaises(SystemExit):
            self.run_survey(self.easy)
        self.assertEqual(self.calls, [])
        self.run_survey(self.stuck, out="stuck.json")
        self.run_survey(self.stuck, out="stuck again.json")
        self.assertEqual(self.calls, [])
        for index, damage in enumerate((b"{", b"[]", b'{"observations": [{"outcome": "timed out"}]}')):
            for record in self.cache.iterdir():
                record.write_bytes(damage)
            _, _, err = self.run_survey(self.stuck, out=f"damaged {index}.json", status=1)
            self.assertRegex(err, r"case 1/1 not surveyed: damaged checkpoint [0-9a-f]{64}\.json")
            self.assertEqual(self.calls, [])
        for record in self.cache.iterdir():
            record.unlink()
        for index, extra in enumerate((["--expansion-pak"], ["--host", "Other host"],
                                       ["--build", "f" * 40], ["--renderer", "driver 2"],
                                       ["--fields", str(FIELDS + 60)])):
            renderer = "driver 2" if "--renderer" in extra else "driver 1"
            self.change = lambda command, result: result.update(renderer=renderer)
            for again, calls in enumerate((1, 0)):
                self.run_survey(self.easy, options=extra, out=f"fresh {index} {again}.json")
                self.assertEqual(len(self.calls), calls, extra)
        self.change = lambda *args: None
        self.exe.write_bytes(b"another program")
        self.run_survey(self.easy, out="rebuilt.json")
        self.assertEqual(len(self.calls), 1)

    def test_duplicate_images_are_one_record(self):
        swapped = self.root / "private copy.n64"
        swapped.write_bytes(image(b"EASY GAME", b"NEGE", width=4))
        copies = [self.root / f"private copy {index}.z64" for index in range(8)]
        for copy in copies:
            copy.write_bytes(self.easy.read_bytes())
        records, out, err = self.run_survey(self.easy, swapped, *copies, options=["--jobs", "8"])
        self.assertEqual(len(records), 1)
        self.assertEqual(err, "")
        self.assertIn("1 passed ; 0 not surveyed", out)
        self.assertEqual(len(list(self.cache.iterdir())), 2)

    def test_optional_matches_include_cached_inputs_and_stay_private(self):
        self.easy.write_bytes(image(b"PRIVATE IDENTITY", width=4))
        self.run_survey(self.easy)
        self.assertNotIn("catalog_matches", json.loads((self.root / "records.json").read_bytes()))
        records = self.root / "matches.json"
        catalog = {"load_catalog": lambda root: (Identify.manifest, [Identify.row])}
        with patch.object(runpy, "run_path", return_value=catalog):
            self.run_survey(self.easy, self.menu, self.easy, options=["--matches"], out=records.name)
        self.assertEqual([command[-1] for command in self.calls], [str(self.menu)] * 2)
        data = json.loads(records.read_bytes())
        match, = data["catalog_matches"]
        self.assertEqual((match["archive_id"], match["result"], match["image_sha256"]),
                         ("0007", "candidate", Identify.digest))
        self.assertEqual(data["survey_sha1"][Identify.digest], Identify.row["sha1"])
        inventory = self.root / "inventory.json"
        inventory.write_bytes(b'{"version":1,"revisions":[]}')
        self.merge(inventory, records)
        published = inventory.read_text(encoding="utf-8")
        for key in ("catalog_matches", "survey_sha1", "archive_id", Identify.row["sha1"]):
            self.assertNotIn(key, published)

    def test_conflicting_match_cannot_be_inferred_from_an_existing_checkpoint(self):
        self.easy.write_bytes(image(b"PRIVATE IDENTITY"))
        self.run_survey(self.easy)
        conflict = dict(Identify.row, size="8192")
        catalog = {"load_catalog": lambda root: (Identify.manifest, [conflict])}
        with patch.object(runpy, "run_path", return_value=catalog):
            records, _, error = self.run_survey(self.easy, options=["--matches"], status=1, out="conflict.json")
        self.assertEqual(records, [])
        self.assertIn("conflicting catalog", error)
        self.assertEqual(json.loads((self.root / "conflict.json").read_bytes())["catalog_matches"], [])
        self.assertFalse(self.calls)

    def test_bad_dumps_excluded_before_boot_cache_reuse_and_merge(self):
        self.easy.write_bytes(image(b"PRIVATE IDENTITY", width=2))
        self.run_survey(self.easy)
        inventory = self.root / "inventory.json"
        empty = b'{"version":1,"revisions":[]}'
        inventory.write_bytes(empty)
        records = self.root / "records.json"
        legacy = self.root / "legacy.json"
        fragment = json.loads(records.read_bytes())
        legacy.write_bytes(survey["encoded"]({"version": 1, "revisions": fragment["revisions"]}))
        for invalid in (None, {}, {Identify.digest: "invalid"}):
            incomplete = self.root / "incomplete.json"
            incomplete.write_bytes(survey["encoded"](dict(fragment, survey_sha1=invalid)))
            with self.assertRaisesRegex(SystemExit, "SHA-1 data"):
                self.merge(inventory, incomplete)
            self.assertEqual(inventory.read_bytes(), empty)
        for digest in ("", Identify.digest):
            row = dict(Identify.row, status="baddump", sha256=digest)
            catalog = {"load_catalog": lambda root: (Identify.manifest, [row])}
            with patch.object(runpy, "run_path", return_value=catalog):
                for trial, options in (("reuse", []), ("fresh", ["--matches", "--expansion-pak"])):
                    result, _, error = self.run_survey(self.easy, options=options, status=1, out=trial + digest + ".json")
                    self.assertEqual(result, [])
                    self.assertIn("known bad dump", error)
                    self.assertFalse(self.calls)
                for source in ([records, legacy] if digest else [records]):
                    with self.assertRaisesRegex(SystemExit, "known bad dump"):
                        self.merge(inventory, source)
                    self.assertEqual(inventory.read_bytes(), empty)

    def test_timeouts_and_unusable_reports_claim_nothing(self):
        def timeout(command, result):
            raise subprocess.TimeoutExpired(command, 10)

        def other_renderer(command, result):
            result["renderer"] = "driver 2"

        def truncated(command, result):
            result["fields"].pop()

        def undrawn(command, result):
            del result["fields"][0]["rdp_draws"]

        def no_renderer(command, result):
            return {"format": "pinch64-cartridge-startup", "version": 1, "outcome": "error",
                    "stage": "renderer", "requests_attempted": 0}

        for index, (change, outcome) in enumerate(((timeout, "timed out"),
                                                   (other_renderer, "harness error"),
                                                   (truncated, "harness error"),
                                                   (undrawn, "harness error"),
                                                   (no_renderer, "harness error"))):
            self.change = change
            self.cache = self.root / f"records {index}"
            (record,), out, _ = self.run_survey(self.easy, out=f"out {index}.json")
            (seen,) = record["observations"]
            self.assertEqual((seen["outcome"], seen["level"], record["save_board"]),
                             (outcome, None, None))
            self.assertEqual(len(self.calls), 2)
            self.assertIn(f"1 {outcome}", out)
            self.assertEqual(list(self.cache.iterdir()), [])
        self.change = lambda *args: None
        (record,), out, _ = self.run_survey(self.easy, out="retried.json")
        self.assertEqual(record["observations"][0]["outcome"], "passed")

    def test_one_inconclusive_route_keeps_a_negative_retryable(self):
        inventory = self.root / "inventory.json"
        inventory.write_bytes(survey["encoded"]({"version": 1, "revisions": []}))
        for pak in (False, True):
            for reason in ("timed out", "harness error"):
                with self.subTest(pak=pak, reason=reason):
                    def mixed(command, result):
                        if ("--controller-pak" in command) != pak:
                            return {**result, **report(self.easy, halt=7)}
                        if reason == "timed out":
                            raise subprocess.TimeoutExpired(command, 10)
                        result["fields"].pop()

                    case = f"{pak}-{reason}"
                    self.cache = self.root / case
                    self.change = mixed
                    (record,), _, _ = self.run_survey(self.easy, out=case + ".json")
                    seen, = record["observations"]
                    self.assertEqual((seen["outcome"], seen["level"]), (reason, None))
                    self.assertIn("Halted at request 8", seen["result"])
                    self.assertIn("left out 1 unsettled",
                                  self.merge(inventory, self.root / (case + ".json")))
                    self.assertFalse(list(self.cache.iterdir()))

                    self.change = lambda command, result: None
                    retry, _, _ = self.run_survey(self.easy, out=case + "-retry.json")
                    self.assertEqual(len(self.calls), 1)
                    self.cache = self.root / (case + "-clean")
                    clean, _, _ = self.run_survey(self.easy, out=case + "-clean.json")
                    self.assertEqual(retry, clean)
                    self.assertEqual(retry[0]["observations"][0]["outcome"], "passed")

    def assert_retryable(self, name):
        self.cache = self.root / name
        (record,), _, _ = self.run_survey(self.easy, out=name + ".json")
        seen, = record["observations"]
        self.assertEqual((seen["outcome"], seen["level"], record["save_board"]),
                         ("harness error", None, None))
        self.assertEqual(len(self.calls), 2)
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_missing_pcm_cannot_turn_silence_into_boots(self):
        def silent(command, result):
            return {**result, **report(self.easy, audible=lambda _: False)}

        self.change = silent
        (record,), _, _ = self.run_survey(self.easy)
        self.assertEqual(record["observations"][0]["outcome"], "failed")
        self.assertEqual(len(self.calls), 2)
        self.assertEqual(len(list(self.cache.iterdir())), 1)

        def damaged(command, result):
            value = silent(command, result)
            value["fields"][-1]["audio"]["pcm_sha256"] = None
            return value

        self.change = damaged
        self.assert_retryable("damaged")
        inventory = self.root / "inventory.json"
        empty = b'{"version":1,"revisions":[]}'
        inventory.write_bytes(empty)
        self.assertIn("left out 1 unsettled", self.merge(inventory, self.root / "damaged.json"))
        self.assertEqual(inventory.read_bytes(), empty)

    def test_require_the_requested_run_and_bounded_evidence(self):
        for index, (path, value) in enumerate((
            (("version",), 3), (("version",), 2.0), (("requested_fields",), FIELDS - 1),
            (("expansion_pak",), True), (("expansion_pak",), 0),
            (("input", "source"), "default"), (("input", "script_sha256"), "a" * 64),
            (("render_scale",), 2), (("vi_gamma_dither",), False), (("engine",), "fast"),
            (("sd_card",), {}), (("buffered_eeprom",), True), (("is_viewer",), {}),
            (("roundtrip",), {"restored": True}), (("disk",), {}),
            (("cheats",), {"codes": 1}), (("state",), {}), (("pak_changes",), [{}]),
            (("save", "bytes"), 2**50), (("save", "initial_sha256"), hashlib.sha256(bytes(512)).hexdigest()),
            (("paks",), [{"kind": "rumble"}, None, None, None]),
            (("timing_contract",), "mixed"), (("timing", "schema"), True),
            (("timing", "requested", "costs"), {"other": 1}),
            (("timing", "effective", 0, "profile", "name"), "other"),
            (("timing", "effective", 0, "request"), 1), (("timing", "effective"), []),
            (("fields", -1, "index"), 1), (("fields", 0, "index"), True),
            (("fields", -1, "ticks"), -1), (("fields", 0, "outcome"), "halted"),
            (("fields", 1, "outcome"), "unknown"), (("fields", 0, "vi_memory", "length"), 3),
            (("fields", 0, "vi_memory", "registers", 0), "1"),
            (("fields", -1, "scanout", "rgb_sha256"), "z" * 64),
            (("fields", 0, "scanout", "width"), 65536),
            (("fields", -1, "rdp_draws", "omitted"), -1),
            (("fields", -1, "rdp_draws", "targets", 0, "triangles"), True),
            (("fields", -1, "audio", "frames"), 65535),
            (("fields", -1, "audio", "frames"), True), (("fields", -1, "audio", "segments"), []),
            (("fields", 0, "audio", "clocks_per_sample"), 0),
            (("fields", -1, "audio", "pcm_sha256"), "a" * 63),
            (("fields", 0, "audio", "incomplete"), True),
            (("audio", "frames"), 0), (("audio", "incomplete"), True),
            (("audio", "pcm_sha256"), None),
            (("audio", "pcm_sha256"), hashlib.sha256(bytes(4 * FIELDS * 735)).hexdigest()),
        )):
            def replace(command, result):
                for key in path[:-1]:
                    result = result[key]
                result[path[-1]] = value

            with self.subTest(path=path, value=value):
                self.change = replace
                self.assert_retryable(f"bad-run-{index}")

    def test_late_silence_requires_consistent_audio_segments(self):
        def inconsistent(command, result):
            value = report(self.easy, audible=lambda i: i < FIELDS // 2)
            value["fields"][-1]["audio"]["frames"] += 1
            value["audio"]["frames"] += 1
            return {**result, **value}

        self.change = inconsistent
        self.assert_retryable("inconsistent")

    def test_rate_and_segment_bounds_apply_even_when_frame_totals_match(self):
        for case in ("empty", "clock_hz", "clocks_per_sample"):
            def bad_rate(command, result):
                audio = result["fields"][-1]["audio"]
                segment = audio["segments"][0]
                if case == "empty":
                    audio["segments"].insert(0, dict(segment, frames=0))
                else:
                    audio[case] = segment[case] = 2**32 if case == "clock_hz" else 0x4001

            self.change = bad_rate
            with self.subTest(case=case):
                self.assert_retryable(case)

    def test_one_capture_must_have_the_summary_digest(self):
        def single(command, result):
            for row in result["fields"][:-1]:
                row["audio"] = None
            result["audio"]["frames"] = 735
            result["audio"]["pcm_sha256"] = summary

        self.change = single
        summary = "f" * 64
        self.assert_retryable("different")
        summary = "a" * 64
        (record,), _, _ = self.run_survey(self.easy)
        self.assertEqual(record["observations"][0]["level"], "Boots")

    def test_second_route_requires_the_original_formatted_card_on_one_port(self):
        for case in ("missing", "initial", "other-port"):
            def wrong_card(command, result):
                if "--controller-pak" not in command:
                    result["version"] = 0
                elif case == "missing":
                    del result["paks"]
                elif case == "initial":
                    result["paks"][0]["initial_sha256"] = "0" * 64
                else:
                    result["paks"][1] = {"kind": "rumble"}

            self.change = wrong_card
            with self.subTest(case=case):
                self.assert_retryable(case)

    def test_only_recognized_guest_stops_can_fail_a_route(self):
        for index, changes in enumerate(({"kind": "render"}, {"kind": "other"},
                                         {"kind": "stalled_unknown_delivered"},
                                         {"pc": "private"}, {"ticks": 7}, {"ticks": 8.0})):
            def stop(command, result):
                value = {**result, **report(self.easy, halt=7)}
                value["halt"].update(changes)
                return value

            self.change = stop
            with self.subTest(changes=changes):
                self.assert_retryable(f"bad-halt-{index}")

    def test_valid_second_route_can_pass_after_a_host_error(self):
        def retry(command, result):
            if "--controller-pak" not in command:
                value = {**result, **report(self.easy, halt=0)}
                value["halt"]["kind"] = "render"
                return value
            result["future"] = 1
            result["timing"]["effective"][0]["profile"]["extra"] = True
            result["fields"][0]["future"] = "private"

        self.change = retry
        (record,), _, _ = self.run_survey(self.easy)
        seen, = record["observations"]
        self.assertEqual((seen["outcome"], seen["level"]), ("passed", "Boots"))
        self.assertIn("harness error", seen["result"])
        self.assertEqual(len(self.calls), 2)
        self.run_survey(self.easy, out="resume.json")
        self.assertFalse(self.calls)

    def test_guest_halt_before_the_first_field(self):
        def stopped(command, result):
            value = {**result, **report(self.easy, halt=0)}
            value["halt"]["kind"] = "stalled_tlb_fault_delivered"
            return value

        child = self.child
        self.change = stopped

        def with_errors(*args, **kwargs):
            result = child(*args, **kwargs)
            result.stderr = b"--vi-memory: no VI field started\n" + extra
            return result

        self.child = with_errors
        extra = b"--other: private error\n"
        self.assert_retryable("other-failure")
        extra = b""
        (record,), _, _ = self.run_survey(self.easy)
        seen, = record["observations"]
        self.assertEqual(seen["outcome"], "failed")
        self.assertIn("stalled_tlb_fault_delivered", seen["result"])
        self.assertEqual(len(self.calls), 2)

    def test_old_reader_cannot_supply_a_checkpoint(self):
        original = Path.read_bytes

        def old_read(path):
            return b"earlier reader" if path == reader else original(path)

        for name in ("survey.py", "route_audio.py", "route_compare.py"):
            reader = Path(survey["__file__"]).with_name(name)
            with patch.object(Path, "read_bytes", old_read):
                self.run_survey(self.easy, out=reader.name + ".json")
            self.assertEqual(len(self.calls), 1)
        self.assertEqual(len(list(self.cache.iterdir())), 3)
        self.run_survey(self.easy, out="new.json")
        self.assertEqual(len(self.calls), 1)
        self.assertEqual(len(list(self.cache.iterdir())), 4)

    def test_invalid_boot_refusals_remain_retryable(self):
        refusal = {"format": "pinch64-cartridge-startup", "version": 1, "outcome": "error",
                   "stage": "boot", "requests_attempted": 0}
        for index, changes in enumerate(({"version": True}, {"version": 2}, {"outcome": "unsupported"},
                                         {"requests_attempted": False}, {"requests_attempted": 1})):
            self.change = lambda command, result: dict(refusal, **changes)
            with self.subTest(changes=changes):
                self.assert_retryable(f"bad-boot-{index}")
        child = self.child

        def successful(*args, **kwargs):
            result = child(*args, **kwargs)
            result.returncode = 0
            return result

        self.child = successful
        self.change = lambda command, result: refusal
        self.assert_retryable("zero-exit")

    def test_second_route_cannot_hide_a_wrong_cartridge(self):
        def mismatch(command, result):
            if "--controller-pak" not in command:
                return {**result, **report(self.easy, halt=7)}

        self.change = mismatch
        records, _, error = self.run_survey(self.menu, status=1)
        self.assertEqual(records, [])
        self.assertIn("another cartridge", error)

    def test_success_after_timeout_is_conclusive(self):
        def timeout(command, result):
            if "--controller-pak" not in command:
                raise subprocess.TimeoutExpired(command, 10)

        self.change = timeout
        (record,), _, _ = self.run_survey(self.easy)
        seen, = record["observations"]
        self.assertEqual((seen["outcome"], seen["level"]), ("passed", "Boots"))
        self.assertIn("timed out", seen["result"])
        self.run_survey(self.easy, out="retry.json")
        self.assertFalse(self.calls)

    def test_complete_report_with_failed_host_exit_is_not_cached(self):
        child = self.child

        def failed_exit(*args, **kwargs):
            result = child(*args, **kwargs)
            result.returncode = 1
            return result

        self.child = failed_exit
        (record,), out, _ = self.run_survey(self.easy)
        (seen,) = record["observations"]
        self.assertEqual((seen["outcome"], seen["level"], record["save_board"]),
                         ("harness error", None, None))
        self.assertIn("exit status 1", seen["result"])
        self.assertIn("1 harness error", out)
        self.assertEqual(len(self.calls), 2)
        self.assertEqual(list(self.cache.iterdir()), [])

        self.child = child
        (record,), _, _ = self.run_survey(self.easy, out="retry.json")
        self.assertEqual(record["observations"][0]["outcome"], "passed")

    def test_unobservable_vi_origin_excuses_only_its_own_exit(self):
        child = self.child
        problem = "--vi-memory: field 4 at 0x00FFFFFE+0x4 is not observable guest memory"
        log = "[INFO]: Found Vulkan GPU: private device"

        def unprobed(stderr, status=1):
            def run(*args, **kwargs):
                result = child(*args, **kwargs)
                report = json.loads(result.stdout)
                report["fields"][3]["vi_memory"].update(physical="0x00FFFFFE", sha256=None)
                report["fields"][3]["vi_memory"]["registers"][1] = "0x00FFFFFE"
                return subprocess.CompletedProcess(result.args, status, json.dumps(report).encode(),
                                                   "".join(f"{line}\n" for line in stderr).encode())
            return run

        self.child = unprobed([log, problem, log])
        (record,), _, _ = self.run_survey(self.easy)
        (seen,) = record["observations"]
        self.assertEqual((seen["outcome"], seen["level"]), ("passed", "Boots"))
        self.assertIn("VI origin 0x00FFFFFE left RDRAM at request 4.", seen["result"])
        self.assertEqual(len(self.calls), 1)

        for index, (stderr, status) in enumerate((
                ([log, problem, "--until-output: \"text\" did not appear"], 1),
                ([log], 1), ([], 1), ([problem.replace("field 4", "field 5")], 1),
                ([problem], 0))):
            shutil.rmtree(self.cache, ignore_errors=True)
            self.child = unprobed(stderr, status)
            (record,), _, _ = self.run_survey(self.easy, out=f"bad {index}.json")
            (seen,) = record["observations"]
            self.assertEqual((seen["outcome"], seen["level"]), ("harness error", None), stderr)
            self.assertEqual(list(self.cache.iterdir()), [])

    def test_boot_refusal_is_a_settled_failure(self):
        self.change = lambda command, result: {
            "format": "pinch64-cartridge-startup", "version": 1, "outcome": "error",
            "stage": "boot", "requests_attempted": 0}
        (record,), _, _ = self.run_survey(self.easy)
        (seen,) = record["observations"]
        self.assertEqual((seen["outcome"], seen["level"], record["save_board"]), ("failed", None, None))
        self.assertIn("refused at boot", seen["result"])
        self.run_survey(self.easy, out="again.json")
        self.assertEqual(self.calls, [])

    def test_unreadable_images_and_wrong_identity_fail_without_names(self):
        missing = self.root / "private missing.z64"
        bad = self.root / "private bad.z64"
        bad.write_bytes(b"\0" * 4096)
        records, _, err = self.run_survey(missing, bad, self.easy, status=1)
        self.assertEqual(len(records), 1)
        self.assertIn("case 1/3 not surveyed: FileNotFoundError", err)
        self.assertIn("case 2/3 not surveyed: invalid cartridge", err)
        self.change = lambda command, result: result.update(cartridge_sha256="0" * 64)
        self.cache = self.root / "other"
        records, _, err = self.run_survey(self.menu, status=1, out="other.json")
        self.assertEqual(records, [])
        self.assertIn("another cartridge", err)

    def test_reject_ambient_settings_and_invalid_arguments(self):
        for options in (["--build", "0123456"], ["--fields", "59"], ["--timeout", "0"],
                        ["--host", " "], ["--renderer", " "]):
            with self.assertRaises(SystemExit):
                self.run_survey(self.easy, options=options)
        for value in ("15 December", "20261215", "2026-13-01"):
            with self.assertRaises((SystemExit, ValueError)):
                self.run_survey(self.easy, options=["--date", value])
            self.assertEqual(self.calls, [])
        os.environ["PINCH64_RDP_DEFER"] = "0"
        with self.assertRaises(SystemExit):
            self.run_survey(self.easy)
        self.assertEqual(self.calls, [])

    def merge(self, inventory, records, evidence="https://example.com/survey"):
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(survey["main"](
                ["merge", "--evidence", evidence, str(inventory), str(records)]), 0)
        return out.getvalue()

    def test_merge_joins_by_digest_and_keeps_curated_entries(self):
        self.run_survey(self.easy, self.menu, self.stuck)
        digest = survey["identity"](self.easy)["sha256"]
        curated = {"title": "Easy Game: Curated", "revision": "1.0", "region": "NTSC-U",
                   "image": "Privately held retail cartridge image", "sha256": digest,
                   "save_board": "EEPROM 4 Kibit", "observations": []}
        undigested = {**curated, "title": "Menu Game", "sha256": None}
        inventory = self.root / "compatibility.json"
        inventory.write_bytes(survey["encoded"]({"version": 1, "revisions": [curated, undigested]}))
        inventory.chmod(0o644)
        files = sorted(path.name for path in self.root.iterdir())
        self.assertIn("added 3 observations and 2 revision entries; left out 0 unsettled",
                      self.merge(inventory, self.root / "records.json"))
        merged = site["validate_inventory"](json.loads(inventory.read_text(encoding="utf-8")))
        self.assertEqual([(r["title"], len(r["observations"])) for r in merged["revisions"]],
                         [("Easy Game: Curated", 1), ("Menu Game", 0), ("MENU GAME", 1),
                          ("STUCK GAME", 1)])
        self.assertEqual({tuple(o["evidence"]) for r in merged["revisions"] for o in r["observations"]},
                         {("https://example.com/survey",)})
        for bad in (["merge", str(inventory), str(inventory)],
                    ["merge", "--evidence", "http://example.com/", str(inventory), str(inventory)]):
            with self.assertRaises(SystemExit), redirect_stderr(io.StringIO()):
                survey["main"](bad)
        before = inventory.read_bytes()
        self.assertIn("added 0 observations and 0 revision entries",
                      self.merge(inventory, self.root / "records.json"))
        self.assertEqual(inventory.read_bytes(), before)
        self.assertEqual(inventory.stat().st_mode & 0o777, 0o644)
        self.assertEqual(sorted(path.name for path in self.root.iterdir()), files)

    def test_merge_rejects_conflicting_ids_before_publishing_any_records(self):
        self.run_survey(self.easy, self.menu)
        fragment = self.root / "records.json"
        easy, menu = json.loads(fragment.read_bytes())["revisions"]
        inventory = self.root / "inventory.json"
        empty = b'{"version": 1, "revisions": []}'
        inventory.write_bytes(empty)
        conflict = self.root / "conflict.json"
        for change in ({"host": "Another host"}, {"setup": "Other controls"},
                       {"outcome": "failed", "level": None}):
            with self.subTest(change=change):
                changed = {**easy, "observations": [{**easy["observations"][0], **change}]}
                conflict.write_bytes(survey["encoded"]({"version": 1, "revisions": [easy, menu, changed]}))
                with self.assertRaisesRegex(SystemExit, "conflicting observation"):
                    self.merge(inventory, conflict)
                self.assertEqual(inventory.read_bytes(), empty)

        self.merge(inventory, fragment)
        # Even a differently formatted file must remain untouched on reimport.
        inventory.write_bytes(json.dumps(json.loads(inventory.read_bytes())).encode())
        self.merge(inventory, fragment)
        self.assertNotIn(b"\n", inventory.read_bytes())
        before = inventory.read_bytes()
        conflict.write_bytes(survey["encoded"]({"version": 1, "revisions": [
            {**easy, "sha256": menu["sha256"]}]}))
        with self.assertRaisesRegex(SystemExit, "conflicting observation"):
            self.merge(inventory, conflict)
        self.assertEqual(inventory.read_bytes(), before)

    def test_merge_leaves_out_unsettled_records(self):
        def timeout(command, result):
            if command[-1] == str(self.menu):
                raise subprocess.TimeoutExpired(command, 10)

        self.change = timeout
        self.run_survey(self.easy, self.menu)
        inventory = self.root / "compatibility.json"
        inventory.write_bytes(survey["encoded"]({"version": 1, "revisions": []}))
        self.assertIn("added 1 observations and 1 revision entries; left out 1 unsettled",
                      self.merge(inventory, self.root / "records.json"))
        merged = json.loads(inventory.read_text(encoding="utf-8"))
        self.assertEqual([r["title"] for r in merged["revisions"]], ["EASY GAME"])

    def test_merge_preserves_the_shipped_inventory_bytes(self):
        shipped = Path(__file__).parents[2] / "docs" / "compatibility.json"
        inventory = self.root / "compatibility.json"
        inventory.write_bytes(shipped.read_bytes())
        empty = self.root / "empty.json"
        empty.write_bytes(survey["encoded"]({"version": 1, "revisions": []}))
        self.merge(inventory, empty)
        self.assertEqual(inventory.read_bytes(), shipped.read_bytes())


if __name__ == "__main__":
    unittest.main()
