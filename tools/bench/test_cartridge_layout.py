# SPDX-License-Identifier: GPL-3.0-or-later
"""Keep catalog identity aligned with the Rust cartridge loader."""

from pathlib import Path
import runpy
import tempfile
import unittest


identity = runpy.run_path(str(Path(__file__).with_name("survey.py")))["identity"]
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
                    else:
                        self.assertEqual(identity(path)["sha256"], expected)
