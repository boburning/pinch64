# SPDX-License-Identifier: GPL-3.0-or-later
"""A location is a checked annotation of this round, never a skip reason."""

import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import walk


class LocationTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.rom = Path(scratch.name) / "image.z64"
        # The code is at ELF +0x100, not at the low bits of its guest PC.
        self.base = 0xFFFFFFFF80001200
        self.elf = b"\x7fELF\x02\x02".ljust(0x104, b"\0") + bytes.fromhex("10800008")
        self.image = bytes.fromhex("803712400000000080001200").ljust(0x1500, b"\0") + self.elf
        self.rom.write_bytes(self.image)
        self.report = {
            "cartridge_sha256": hashlib.sha256(self.image).hexdigest(),
            "halt": {"kind": "unsupported_instruction", "pc": "0xFFFFFFFF80001204",
                     "detail": "word 0x10800008"},
        }
        self.segment = {
            "Type": {"Name": "PT_LOAD"}, "Offset": 256, "VirtualAddress": self.base,
            "PhysicalAddress": self.base, "FileSize": 8, "MemSize": 16, "Flags": {"Value": 5},
        }
        self.section = {
            "Index": 2, "Type": {"Name": "SHT_PROGBITS"}, "Flags": {"Value": 6},
            "Address": self.base, "Offset": 256, "Size": 8,
        }
        self.function = {
            "Type": {"Name": "Function"}, "Name": {"Name": "example::check"},
            "Section": {"Value": 2}, "Value": self.base, "Size": 8,
        }
        self.metadata = {
            "ElfHeader": {"Type": "Executable (0x2)", "Machine": {"Name": "EM_MIPS"},
                          "Entry": self.base},
            "ProgramHeaders": [{"ProgramHeader": self.segment}],
            "Sections": [{"Section": self.section}],
            "Symbols": [{"Symbol": self.function}],
        }

    def inspect(self, command, *, stdin, **options):
        self.assertEqual(command[-1], "-")
        self.assertEqual(stdin.read(), self.elf)
        return subprocess.CompletedProcess(command, 0, json.dumps([self.metadata]), "")

    def locate(self):
        with patch.object(walk, "run_command", side_effect=self.inspect):
            return walk.stop_location(self.report, self.rom, "llvm-readobj")

    def test_resolves_the_last_word_of_the_only_covered_function(self):
        self.assertEqual(self.locate(), ("example::check", 4, 0x1604))

    def test_other_round_no_elf_and_changed_word(self):
        self.rom.write_bytes(self.image[:-1] + b"\x09")
        with patch.object(walk, "run_command") as run:
            self.assertIsNone(walk.stop_location(self.report, self.rom, "llvm-readobj"))
            self.report["cartridge_sha256"] = None
            self.assertIsNone(walk.stop_location(self.report, self.rom, "llvm-readobj"))
            self.rom.write_bytes(self.image[:0x1500])
            self.report["cartridge_sha256"] = hashlib.sha256(self.rom.read_bytes()).hexdigest()
            self.assertIsNone(walk.stop_location(self.report, self.rom, "llvm-readobj"))
            run.assert_not_called()
        self.rom.write_bytes(self.image)
        self.report["cartridge_sha256"] = hashlib.sha256(self.image).hexdigest()
        self.report["halt"]["detail"] = "word 0x10800009"
        self.assertIsNone(self.locate())

    def test_only_cpu_instruction_stops_have_a_checked_word(self):
        stop = self.report["halt"]
        for halt in (None, dict(stop, kind="rsp_unsupported_instruction"),
                     dict(stop, detail=None), dict(stop, pc="0xFFFFFFFF80001205")):
            self.report["halt"] = halt
            self.assertIsNone(self.locate())

    def test_rejects_ambiguous_and_unmapped_locations(self):
        for key, entry in (("ProgramHeaders", "ProgramHeader"), ("Symbols", "Symbol")):
            with self.subTest(key=key):
                duplicate = dict(self.metadata[key][0][entry])
                self.metadata[key].append({entry: duplicate})
                self.assertIsNone(self.locate())
                self.metadata[key].pop()
        for record, field, value in [
            (self.segment, "FileSize", 4),  # zero-fill tail
            (self.segment, "Flags", {"Value": 4}),
            (self.segment, "PhysicalAddress", self.base + 4),
            (self.section, "Offset", 260),
            (self.section, "Flags", {"Value": 2}),
            (self.function, "Size", 4),  # end is exclusive
            (self.function, "Size", 16),
            (self.function, "Section", {"Value": 3}),
            (self.function, "Name", {"Name": ""}),
            (self.metadata["ElfHeader"], "Entry", self.base + 4),
            (self.metadata["ElfHeader"], "Entry", self.base & 0xFFFFFFFF),
            (self.metadata["ElfHeader"], "Machine", {"Name": "EM_386"}),
            (self.section, "Size", 12),  # beyond the file-backed segment
            (self.section, "Flags", {"Value": 0x806}),  # SHF_COMPRESSED
            (self.function, "Value", self.base + 1),  # not a MIPS instruction boundary
            (self.segment, "MemSize", False),
            (self.segment, "FileSize", 8.0),
            (self.segment, "Offset", -1),
        ]:
            with self.subTest(field=field), patch.dict(record, {field: value}):
                self.assertIsNone(self.locate())

    def test_a_second_loads_zero_fill_can_mask_the_instruction(self):
        overlay = dict(self.segment, VirtualAddress=self.base + 4, PhysicalAddress=self.base + 4,
                       FileSize=0, MemSize=4)
        self.metadata["ProgramHeaders"].append({"ProgramHeader": overlay})
        self.assertIsNone(self.locate())

    def test_an_unavailable_reader_or_invalid_metadata_supplies_no_location(self):
        for failure in (SystemExit("reader unavailable"),
                        subprocess.CompletedProcess([], 1, "", "reader failed"),
                        subprocess.CompletedProcess([], 0, "invalid", ""),
                        subprocess.CompletedProcess([], 0, "[{}]", "")):
            with self.subTest(failure=failure), patch.object(walk, "run_command", side_effect=[failure]):
                self.assertIsNone(walk.stop_location(self.report, self.rom, "llvm-readobj"))
