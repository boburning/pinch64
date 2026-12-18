# SPDX-License-Identifier: GPL-3.0-or-later
"""Small, authored inputs for the offline M64 runner. No downloads, game or GPU."""
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import runpy
import stat
import struct
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import zipfile


spec = importlib.util.spec_from_file_location("m64", Path(__file__).with_name("m64.py"))
m64 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m64)
replay = m64.replay
ZERO = bytes(4)
SPIN = bytes.fromhex("c0005000")
FORWARD = bytes.fromhex("80005000")
EXTREME = bytes.fromhex("201a807f")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def movie(count=4, data=ZERO * 2 + SPIN + EXTREME, plugin=b"TAS Input Plugin 0.6"):
    header = bytearray(1024)
    header[:8] = b"M64\x1a\x03\0\0\0"
    header[12] = 93  # The VI count is deliberately unrelated to the sample count.
    header[20:22] = b"\x3c\x01"
    header[24:28] = count.to_bytes(4, "little")
    header[28] = 2
    header[32] = 1
    header[196:200] = b"TEST"
    header[228:234] = b"abcdE\0"
    header[418:418+len(plugin)] = plugin
    return bytes(header) + data


def archive(raw, name="test.m64", *, extra=False, mode=stat.S_IFREG, method=zipfile.ZIP_DEFLATED):
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as z:
        entry = zipfile.ZipInfo(name)
        entry.external_attr = (mode | 0o600) << 16
        z.writestr(entry, raw, compress_type=method)
        if extra:
            z.writestr("other.m64", raw)
    return out.getvalue()


class RecordingTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "local"

    def inspect(self, raw, pin=None):
        self.path.write_bytes(raw)
        return m64.inspect(self.path, pin)

    def test_zip_and_raw_use_the_whole_member_pin_but_only_declared_samples(self):
        for tail in (160, 113912, 516800):
            raw = movie() + b"\xff" * tail
            for content in (raw, archive(raw), archive(raw, method=zipfile.ZIP_STORED)):
                data, samples, info = self.inspect(content, sha(raw))
                self.assertEqual(data, raw)
                self.assertEqual(samples, [ZERO, ZERO, SPIN, EXTREME])
                self.assertEqual(info["trailing_bytes"], tail)
                self.assertEqual(info["vis"], 93)
                self.assertEqual(info["prefix_sha256"], sha(raw[1024:1040]))
                self.assertEqual(self.path.read_bytes(), content)
            for content in (raw[:-1]+b"!", archive(raw[:-1]+b"!")):
                with self.assertRaisesRegex(ValueError, "SHA-256"):
                    self.inspect(content, sha(raw))
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                self.inspect(archive(raw), sha(archive(raw)))

    def test_nrage_vertical_and_extreme_axes_are_not_inverted_or_clamped(self):
        raw = movie(3, bytes.fromhex("10000081 00007f80 201a807f"), b"N-Rage\x60s Direct-Input8 1.60")
        samples = self.inspect(raw)[1]
        boot = replay.Boot("a"*64, None, True)
        self.assertEqual(replay.poll_script(samples, boot), (
            "poll-input-v1\nprogram " + "a"*64 + "\nstart boot expansion-pak\n"
            "0 0x1000 0 -127\n1 0x0000 127 -128\n2 0x201a -128 127\nend 3\n").encode())
        limited = movie(2049, ZERO * 2048 + b"\xff"*4)
        self.assertEqual(self.inspect(limited)[1], [ZERO]*2048)

    def test_reject_invalid_flags_start_lengths_events_and_unknown_plugin(self):
        for offset, value in ((0, 0), (4, 2), (20, 50), (21, 2), (22, 1), (23, 1),
                              (28, 1), (29, 1), (30, 1), (32, 3), (33, 1), (34, 1),
                              (35, 1), (36, 1), (234, 1), (1025, 64), (1025, 128)):
            raw = bytearray(movie())
            raw[offset] = value
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                self.inspect(raw)
        for raw in (movie(0), movie(5), movie(0xffffffff), movie()[:-1], movie()+b"!",
                    movie()[:1023], movie(plugin=b"unknown"), bytes(4194305)):
            with self.assertRaises(ValueError):
                self.inspect(raw)

    def test_reject_unsafe_multiple_or_misdeclared_members_without_extraction(self):
        raw = movie()
        bad = [archive(raw, n) for n in ("../file.m64", "/file.m64", "a\\b.m64", "a:b.m64",
                                          "dir/a.m64", "x.py", "x.m64\n.m64")]
        bad.extend([archive(raw, mode=stat.S_IFLNK), archive(raw, extra=True),
                    archive(raw, method=zipfile.ZIP_BZIP2), archive(bytes(4194305)),
                    archive(raw)[:-1], archive(raw)+b"!", archive(raw).replace(b"test.", b"tes\0.")])
        # Lie in both headers. The declared member can be smaller than the deflate output.
        for local, central, replacement in ((22, 24, (1024).to_bytes(4, "little")),
                                            (14, 16, b"abcd"), (6, 8, b"\x01\0")):
            data = bytearray(archive(raw))
            i = data.index(b"PK\x01\x02") + central
            data[local:local+len(replacement)] = data[i:i+len(replacement)] = replacement
            bad.append(data)
        for i, data in enumerate(bad):
            with self.subTest(i=i), self.assertRaises((ValueError, zipfile.BadZipFile)):
                self.inspect(data)
        self.assertEqual(list(self.path.parent.iterdir()), [self.path])

    def test_controls_preserve_unrelated_bits_and_inclusive_endpoints(self):
        samples = [SPIN]*270
        self.assertEqual(m64.cleared(samples, "B", 260, 266),
                         [SPIN]*260 + [FORWARD]*7 + [SPIN]*3)
        self.assertEqual(samples, [SPIN]*270)
        wet = [bytes.fromhex(h) for h in ("c00081ff", "8000817f", "c00081ff")]
        self.assertEqual(m64.cleared(wet, "X", 0, 1),
                         [bytes.fromhex("c00000ff"), bytes.fromhex("8000007f"), wet[2]])
        self.assertEqual(m64.cleared([EXTREME], "R", 0, 0), [bytes.fromhex("200a807f")])
        self.assertEqual(m64.cleared([SPIN], "A", 0, 0), [bytes.fromhex("40005000")])
        for field, a, b in (("X", -1, 0), ("A", 1, 0), ("A", 1, 3), ("R", 0, 1), ("Z", 0, 0)):
            with self.assertRaises(ValueError):
                m64.cleared(wet, field, a, b)

    def test_catalog_identity_and_header_are_independent(self):
        # A byte-swapped, independently hashed toy image. Matching metadata
        # without a verified direct catalog association is insufficient.
        rom = bytearray(4096)
        rom[:4] = bytes.fromhex("80371240")
        rom[16:20] = b"abcd"
        rom[32:36] = b"TEST"
        rom[62] = 69
        swapped = bytearray(len(rom))
        swapped[1::2], swapped[::2] = rom[::2], rom[1::2]
        self.path.write_bytes(swapped)
        survey = runpy.run_path(str(Path(__file__).with_name("survey.py")))
        row = dict(size="4096", id="1234", status="verified", sha256=sha(rom),
                   sha1=hashlib.sha1(rom, usedforsecurity=False).hexdigest(), md5="", crc="")
        manifest = dict(system_id="N64", version="test", sha256="x")
        survey["catalog"] = lambda: (manifest, [row])
        with patch.object(m64.runpy, "run_path", return_value=survey):
            self.assertEqual(m64.game(self.path, "1234", movie()), sha(rom))
            with self.assertRaises(ValueError):
                m64.game(self.path, "1235", movie())
            for offset in (196, 228, 232):
                raw = bytearray(movie())
                raw[offset] ^= 1
                with self.assertRaisesRegex(ValueError, "disagrees"):
                    m64.game(self.path, "1234", raw)
            row["status"] = "baddump"
            with self.assertRaises(ValueError):
                m64.game(self.path, "1234", movie())
            row.update(status="verified", sha256="")
            with self.assertRaises(ValueError):
                m64.game(self.path, "1234", movie())


class PairTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.boot = replay.Boot("b" * 64, None)
        self.source = self.root / "download"
        self.source.write_bytes(archive(movie()))

    def invoke(self, name, edit=lambda label, report: None, baseline=None):
        case = (sha(movie()), "1234", "none", 5, ("B", 2, 2), replay.Expected(2, 3, 4, 3))
        args = SimpleNamespace(case="example", trial=None, expansion_pak=False, changes=False,
                               sha256=None, movie=self.source, baseline=baseline,
                               run=[self.root / "exe", self.root / "game", self.root / name])
        self.edit = edit
        with patch.dict(m64.CASES, example=case), patch.object(m64, "game", return_value=self.boot.game), \
                patch.object(replay.subprocess, "run", self.simulate):
            return m64.probe(args)

    def simulate(self, command, *, stdout, stderr, timeout):
        script = command[command.index("--poll-input") + 1].read_bytes()
        path = command[command.index("--scanout") + 1]
        control = path.stem.startswith("control")
        button = "8000" if control else "c000"
        self.assertEqual(script, (f"poll-input-v1\nprogram {self.boot.game}\nstart boot\n"
                                  f"2 0x{button} 80 0\n3 0x201a -128 127\nend 4\n").encode())
        move = FORWARD if control else SPIN
        # Request 1 offers the next distinct value but the guest waits until
        # request 2. Only the original consumes the final word at request 4.
        offers = [ZERO, move, move, EXTREME, EXTREME]
        fields = []
        for i, count in enumerate([2, 0, 1, 0, int(not control)]):
            poll = dict(count=count, bytes=list(offers[i]), guest_ticks=i*10+9) if count else None
            if i == 0:
                poll["first"] = dict(bytes=list(ZERO), guest_ticks=1)
            rgb = b"" if not i else b"red" if i < 3 or control else b"tan"
            shot = dict(capture_stage="renderer_scanout", width=int(bool(i)), height=int(bool(i)),
                        rgb_sha256=sha(rgb))
            fields.append(dict(index=i+1, outcome="field", ticks=(i+1)*10, audio=None,
                               polls=[poll, None, None, None], scanout=shot))
        path.write_bytes(b"P6\n1 1\n255\n" + rgb)
        report = dict(format="pinch64-cartridge-run", version=2, expansion_pak=False, halt=None,
                      renderer="test", cartridge_sha256=self.boot.game, requested_fields=5,
                      fields=fields, scanout_written=True, save=None, save_written=False,
                      eeprom_activity=None, state_digest=sha(b"state"),
                      audio=dict(frames=0, pcm_sha256=sha(b""), incomplete=False),
                      input=dict(source="poll_script", consumed=3 if control else 4,
                                 script_sha256=sha(script), error=None),
                      input_sha256=sha(b"".join(b"\1" + w + bytes(15) for w in offers)))
        self.edit(path.stem, report)
        stdout.write(json.dumps(report).encode())
        return SimpleNamespace(returncode=0)

    def test_frozen_pair_with_different_cadences_and_compatible_double(self):
        base = self.invoke("base")
        runs = base["runs"]
        self.assertEqual(runs["positive"]["received_sha256"], sha(ZERO*2 + SPIN + EXTREME))
        self.assertEqual(runs["control"]["received_sha256"], sha(ZERO*2 + FORWARD))
        self.assertEqual(runs["control-repeat"]["counts_sha256"], sha(bytes([2, 0, 1, 0, 0])))
        self.assertEqual(base["result"], "inspect_scenes_privately")
        self.invoke("same", baseline=self.root / "base")
        with self.assertRaises(FileExistsError):
            self.invoke("same")
        (self.root / "base" / "control.poll").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "frozen inputs"):
            self.invoke("altered", baseline=self.root / "base")

    def test_incorrect_input_and_missing_or_ambiguous_evidence(self):
        def corrupt(label, report):
            report["fields"][2]["polls"][0]["bytes"][0] = 128
        with self.assertRaisesRegex(ValueError, "request 2: .*sample 2"):
            self.invoke("wrong", corrupt)
        for i, change in enumerate((dict(expansion_pak=True), dict(save={}), dict(save_written=True),
                                    dict(audio={"incomplete": True}), dict(paks=[]))):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.invoke(f"bad{i}", lambda label, r: r.update(change))

    def test_frozen_same_bytes_changed_time_and_final_state(self):
        self.invoke("base")
        def early(label, report):
            report["fields"][0]["polls"][0]["first"]["guest_ticks"] = 2
        with self.assertRaisesRegex(ValueError, "request 0: changed polls"):
            self.invoke("drift", early, self.root / "base")
        def different(label, report):
            if label == "control-repeat":
                report["state_digest"] = sha(b"different")
        with self.assertRaisesRegex(ValueError, "changed state_digest"):
            self.invoke("drift2", different)
