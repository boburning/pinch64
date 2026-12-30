# SPDX-License-Identifier: GPL-3.0-or-later
"""Keep survey and sweep identities aligned with the Rust cartridge loader."""

import hashlib
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch


identity = runpy.run_path(str(Path(__file__).with_name("survey.py")))["identity"]
cartridge = runpy.run_path(str(Path(__file__).with_name("sweep.py")))["cartridge"]
VECTORS = Path(__file__).resolve().parents[2] / "crates/pinch64-core/tests/fixtures/cartridge-layout.txt"


class CartridgeLayout(unittest.TestCase):
    def test_shared_cartridge_vectors(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "image"
            for line in VECTORS.read_text(encoding="ascii").splitlines():
                if line.startswith("#"):
                    continue
                signature, size, tail, expected = line.split()
                with self.subTest(vector=line):
                    # Leave the oversized negative control sparse.
                    with path.open("wb") as stream:
                        stream.write(bytes.fromhex(signature))
                        stream.seek(int(size) - 4)
                        stream.write(bytes.fromhex(tail))
                    if expected == "invalid":
                        with self.assertRaises(ValueError):
                            identity(path)
                        with self.assertRaises(ValueError):
                            cartridge(path)
                    else:
                        self.assertEqual(identity(path)["sha256"], expected)
                        raw = hashlib.sha256(path.read_bytes()).hexdigest()
                        self.assertEqual(cartridge(path), (raw, expected))

    def test_sweep_rejects_bad_open_sizes_before_reading(self):
        for size in (4095, 252 * 1024 * 1024 + 1):
            with self.subTest(size=size), tempfile.TemporaryDirectory() as folder:
                path = Path(folder) / "image"
                path.write_bytes(b"\x80\x37\x12\x40" + bytes(4092))
                other = Path(folder) / "opened"
                with other.open("wb") as image:
                    image.write(b"\x80\x37\x12\x40")
                    image.truncate(size)
                # The path looked valid. The file actually opened is not.
                with other.open("rb") as opened, patch.object(Path, "open", return_value=opened):
                    with patch.object(opened, "read", side_effect=AssertionError("unexpected read")):
                        with self.assertRaisesRegex(ValueError, "length"):
                            cartridge(path)

    def test_sweep_includes_the_exact_upper_bound(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "image"
            first = b"\x80\x37\x12\x40" + bytes(1024 * 1024 - 4)
            with path.open("wb") as image:
                image.write(first)
                image.truncate(252 * 1024 * 1024)
            expected = hashlib.sha256(first)
            zeros = bytes(1024 * 1024)
            for _ in range(251):
                expected.update(zeros)
            self.assertEqual(cartridge(path), (expected.hexdigest(), expected.hexdigest()))

    def test_sweep_streams_complete_swap_units_across_blocks(self):
        head, body, tail = b"\x80\x37\x12\x40", bytes(range(256)), b"\x01\x23\x45\x67"
        expected = hashlib.sha256(head + body * 4096 + tail).hexdigest()
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "image"
            for width in (2, 4):
                def swap(data):
                    return b"".join(data[i:i + width][::-1] for i in range(0, len(data), width))

                raw = swap(head) + swap(body) * 4096 + swap(tail)
                path.write_bytes(raw)
                self.assertEqual(cartridge(path), (hashlib.sha256(raw).hexdigest(), expected))

    def test_sweep_rejects_growth_truncation_and_failed_reads(self):
        for case in ("growth", "truncation", "error"):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as folder:
                path = Path(folder) / "image"
                path.write_bytes(b"\x80\x37\x12\x40" + bytes(4092))
                with path.open("rb") as opened, patch.object(Path, "open", return_value=opened):
                    read = opened.read

                    def change(size):
                        if opened.tell() == 0:
                            if case == "error":
                                raise OSError("interrupted read")
                            with open(path, "r+b") as writer:
                                writer.truncate(4097 if case == "growth" else 4095)
                        return read(size)

                    with patch.object(opened, "read", change):
                        with self.assertRaises(OSError if case == "error" else ValueError):
                            cartridge(path)
