# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the hardware catalog validator on authored excerpts and the real files."""

import contextlib
import hashlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location(
    "hardware_catalog", Path(__file__).with_name("hardware_catalog.py")
)
catalog = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(catalog)

A, B, C = "11" * 32, "22" * 32, "33" * 32


def key(digest):
    return "[" + ", ".join(f"0x{digest[i:i + 2]}" for i in range(0, 64, 2)) + "]"


def rust(memory=(A, B), paks=((A, "PORT_ONE"), (C, "[AutoPak::OptionalRumble; 4]")), version=1):
    memory_rows = "\n".join(f"    {key(d)}, // note" for d in memory)
    pak_rows = "\n".join(f"    ({key(d)}, {ports})," for d, ports in paks)
    return f"""\
const NAMED: [u8; 32] = {key(A)};
const PORT_ONE: [AutoPak; 4] = [
    AutoPak::OptionalRumble,
    AutoPak::Empty,
    AutoPak::Empty,
    AutoPak::Empty,
];
const EMPTY: [AutoPak; 4] = [AutoPak::Empty; 4];
const REQUIRED_MEMORY_V{version}: &[[u8; 32]] = &[
{memory_rows}
];
const AUTO_PAKS_V1: &[([u8; 32], [AutoPak; 4])] = &[
{pak_rows}
];
"""


def doc(memory=(("Alpha", A), ("Beta", B)), paks=(("Alpha rumble", None), ("Gamma", C)), version=1):
    def records(entries):
        text = ""
        for title, digest in entries:
            identity = (
                f"Use the [same image](#alpha)." if digest is None
                else f"Asset, 4,096 bytes,\n  SHA-256 `{digest}`."
            )
            text += f"### {title}\n\n- **Identity.** {identity}\n- **Evidence.** `{C}`\n\n"
        return text

    return f"""\
# Research

## Expansion Pak requirements

The resolver embeds [memory requirements
v{version}](../crates/pinch64-host/src/cartridge.rs). Keys are ordered.

{records(memory)}## Controller accessory recommendations

The resolver embeds [controller accessory recommendations
v1](../crates/pinch64-host/src/cartridge.rs).

{records(paks)}## Other

### Unrelated

- **Identity.** `{B}`
"""


def check(rust_text, doc_text):
    return catalog.build(catalog.parse_rust(rust_text), catalog.parse_doc(doc_text))


class CatalogTest(unittest.TestCase):
    def test_matching_excerpts_give_canonical_rows(self):
        rows, by_key, problems = check(rust(), doc())
        self.assertEqual(problems, [])
        self.assertEqual(
            catalog.canonical(rows),
            f"memory-requirements v1\n{A} Alpha\n{B} Beta\n"
            "controller-accessories v1\n"
            f"{A} OptionalRumble,Empty,Empty,Empty Alpha rumble\n"
            f"{C} OptionalRumble,OptionalRumble,OptionalRumble,OptionalRumble Gamma\n",
        )
        self.assertEqual([r["title"] for r in by_key[A]], ["Alpha", "Alpha rumble"])
        self.assertEqual(by_key[A][1]["size"], 4096)

    def test_named_key_and_trailing_comment_parse(self):
        text = rust().replace(f"    {key(A)}, // note", "    NAMED,", 1)
        self.assertEqual(check(text, doc())[2], [])

    def test_order_and_duplicates_are_reported(self):
        for memory in ((B, A), (A, A)):
            with self.subTest(memory=memory):
                problems = check(rust(memory=memory), doc())[2]
                self.assertIn("memory-requirements: keys are not strictly ordered and unique", problems)

    def test_table_and_records_must_be_the_same_set(self):
        problems = check(rust(memory=(A,)), doc())[2]
        self.assertEqual(problems, ["memory-requirements: record 'Beta' is not in the table"])
        problems = check(rust(), doc(memory=(("Alpha", A),)))[2]
        self.assertEqual(problems, [f"memory-requirements: {B} has no record"])

    def test_changed_digest_is_reported(self):
        problems = check(rust(), doc(memory=(("Alpha", A), ("Beta", C))))[2]
        self.assertIn(f"memory-requirements: {B} has no record", problems)
        self.assertIn("memory-requirements: record 'Beta' is not in the table", problems)

    def test_alias_records_are_reported(self):
        problems = check(rust(), doc(memory=(("Alpha", A), ("Beta", B), ("Again", B))))[2]
        self.assertEqual(
            problems, [f"memory-requirements: {B} has records 'Beta' and 'Again'"]
        )

    def test_record_without_one_digest_is_reported(self):
        both = doc(memory=(("Alpha", A), ("Beta", f"{B}` or `{C}")))
        self.assertIn(
            "memory-requirements: record 'Beta' names no single digest", check(rust(), both)[2]
        )
        broken = doc().replace("(#alpha)", "(#missing)")
        self.assertIn(
            "controller-accessories: record 'Alpha rumble' names no single digest",
            check(rust(), broken)[2],
        )

    def test_versions_must_agree(self):
        problems = check(rust(version=2), doc())[2]
        self.assertEqual(problems, ["memory-requirements: Rust v2, documentation v1"])

    def test_entry_must_recommend_something(self):
        problems = check(rust(paks=((A, "PORT_ONE"), (C, "EMPTY"))), doc())[2]
        self.assertEqual(problems, [f"controller-accessories: {C} recommends nothing"])

    def test_missing_or_doubled_table_is_an_error(self):
        with self.assertRaisesRegex(ValueError, "missing tables AUTO_PAKS"):
            catalog.parse_rust(rust().split("const AUTO_PAKS_V1")[0])
        doubled = rust() + rust(version=2).split("const EMPTY")[1].split("const AUTO")[0]
        with self.assertRaisesRegex(ValueError, "more than one version"):
            catalog.parse_rust(doubled)

    def test_byte_orders_normalize_to_the_same_digest(self):
        z64 = bytes([0x80, 0x37, 0x12, 0x40]) + bytes(range(252))
        v64 = b"".join(z64[i:i + 2][::-1] for i in range(0, len(z64), 2))
        n64 = b"".join(z64[i:i + 4][::-1] for i in range(0, len(z64), 4))
        expected = hashlib.sha256(z64).hexdigest()
        for image in (z64, v64, n64):
            self.assertEqual(catalog.normalized_digest(image), expected)
        self.assertIsNone(catalog.normalized_digest(b"\0\0\0\0" + z64[4:]))
        self.assertIsNone(catalog.normalized_digest(v64 + b"\0"))

    def test_images_reproduce_records_by_title_and_size(self):
        z64 = bytes([0x80, 0x37, 0x12, 0x40]) + bytes(4092)
        digest = hashlib.sha256(z64).hexdigest()
        _, by_key, problems = check(rust(memory=(A, digest)), doc(memory=(("Alpha", A), ("Image", digest))))
        self.assertEqual(problems, [])
        with tempfile.TemporaryDirectory() as directory:
            swapped = b"".join(z64[i:i + 2][::-1] for i in range(0, len(z64), 2))
            Path(directory, "private-name.v64").write_bytes(swapped)
            Path(directory, "other.bin").write_bytes(b"not an image")
            lines, problems = catalog.reproduce(Path(directory), by_key)
            self.assertEqual(problems, [])
            self.assertIn(f"reproduced {digest} Image", lines)
            self.assertIn(f"absent {A} Alpha / Alpha rumble", lines)
            self.assertFalse(any("private-name" in line for line in lines))
            by_key[digest][0]["size"] = 8192
            self.assertEqual(
                catalog.reproduce(Path(directory), by_key)[1],
                ["Image: 4096 bytes, documented [8192]"],
            )

    def test_repository_catalog_matches_its_records(self):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            status = catalog.main([])
        self.assertEqual(status, 0, output.getvalue())
        lines = output.getvalue().splitlines()
        self.assertEqual(lines[0], "memory-requirements v1")
        self.assertTrue(lines[-1].startswith("catalog sha256 "))
        again = io.StringIO()
        with contextlib.redirect_stdout(again):
            catalog.main([])
        self.assertEqual(again.getvalue(), output.getvalue())


if __name__ == "__main__":
    unittest.main()
