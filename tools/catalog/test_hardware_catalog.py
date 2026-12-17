# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the hardware catalog validator on authored excerpts and the real files."""

import hashlib
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

SCRIPT = Path(__file__).with_name("hardware_catalog.py")
SPEC = importlib.util.spec_from_file_location("hardware_catalog", SCRIPT)
catalog = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(catalog)

A, B, C = "11" * 32, "22" * 32, "33" * 32
RUMBLE_ONE = "OptionalRumble,Empty,Empty,Empty"
RUMBLE_ALL = "OptionalRumble,OptionalRumble,OptionalRumble,OptionalRumble"


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()


MEMORY_CONTENT = sha(f"{A}\n{B}\n")
PAKS_CONTENT = sha(f"{A} {RUMBLE_ONE}\n{C} {RUMBLE_ALL}\n")


def key(digest):
    if digest.startswith("["):
        return digest
    return "[" + ", ".join(f"0x{digest[i:i + 2]}" for i in range(0, 64, 2)) + "]"


def rust(memory=(A, B), paks=((A, "PORT_ONE"), (C, "[AutoPak::OptionalRumble; 4]")), version=1):
    memory_rows = "\n".join(f"    {key(d)}, // note; with a semicolon;" for d in memory)
    pak_rows = "\n".join(f"    ({key(d)}, {ports})," for d, ports in paks)
    return f"""\
const QUOTE: u8 = b'"';
const NOTE: &str = "https://example.invalid/a;";
const REQUIRED_MEMORY_V{version}: &[[u8; 32]] = &[
{memory_rows}
];
/* A block comment; with a semicolon;
   still part of the comment */
const AUTO_PAKS_V1: &[([u8; 32], [AutoPak; 4])] = &[
{pak_rows}
];
const NAMED: [u8; 32] = {key(A)};
const PORT_ONE: [AutoPak; 4] = [
    AutoPak::OptionalRumble,
    AutoPak::Empty,
    AutoPak::Empty,
    AutoPak::Empty,
];
const EMPTY: [AutoPak; 4] = [AutoPak::Empty; 4];
"""


def doc(
    memory=(("Alpha", A), ("Beta", B)),
    paks=(("Alpha rumble", None), ("Gamma", C)),
    version=1,
    memory_content=MEMORY_CONTENT,
):
    def records(entries):
        text = ""
        for title, digest in entries:
            identity = (
                "Use the [same image](#alpha)." if digest is None
                else f"Asset, 4,096 bytes,\n  SHA-256 `{digest}`."
            )
            text += (
                f"### {title}\n\n- **Identity.** {identity}\n"
                f"- **Evidence.** See [above](#alpha) and `{C}`, 8 bytes.\n\n"
            )
        return text

    return f"""\
# Research

## Expansion Pak requirements

The resolver embeds [memory requirements
v{version}](../crates/pinch64-host/src/cartridge.rs). Keys are ordered.
Content SHA-256 `{memory_content}`.

{records(memory)}## Controller accessory recommendations

The resolver embeds [controller accessory recommendations
v1](../crates/pinch64-host/src/cartridge.rs).
Content SHA-256 `{PAKS_CONTENT}`.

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
            f"memory-requirements v1 content {MEMORY_CONTENT}\n{A} Alpha\n{B} Beta\n"
            f"controller-accessories v1 content {PAKS_CONTENT}\n"
            f"{A} {RUMBLE_ONE} Alpha rumble\n{C} {RUMBLE_ALL} Gamma\n",
        )
        self.assertEqual([r["title"] for r in by_key[A]], ["Alpha", "Alpha rumble"])
        self.assertEqual(by_key[A][1]["size"], 4096)

    def test_named_key_parses(self):
        text = rust().replace(f"    {key(A)}, // note; with a semicolon;", "    NAMED,", 1)
        self.assertEqual(check(text, doc())[2], [])

    def test_order_and_duplicates_are_reported(self):
        for memory in ((B, A), (A, A)):
            with self.subTest(memory=memory):
                problems = check(rust(memory=memory), doc())[2]
                self.assertIn(
                    "memory-requirements: keys are not strictly ordered and unique", problems
                )

    def test_table_and_records_must_be_the_same_set(self):
        problems = check(rust(memory=(A,)), doc(memory_content=sha(f"{A}\n")))[2]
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
        with self.assertRaisesRegex(ValueError, "records 'Beta' and 'Beta' share an anchor"):
            catalog.parse_doc(doc(memory=(("Alpha", A), ("Beta", B), ("Beta", B))))
        # Other sections may repeat titles, and fenced examples are not records.
        other = doc() + f"\n### Unrelated\n\n### Alpha\n\n- **Identity.** `{C}`, 8 bytes.\n"
        self.assertEqual(check(rust(), other)[2], [])
        fenced = doc().replace(
            "Keys are ordered.\n", "Keys are ordered.\n\n```md\n### Example\n```\n", 1
        )
        self.assertEqual(check(rust(), fenced)[2], [])

    def test_records_must_state_their_size(self):
        unformatted = doc().replace("Asset, 4,096 bytes", "Asset, 4096 bytes", 1)
        self.assertIn(
            "memory-requirements: record 'Alpha' states no size like '4,096 bytes'",
            check(rust(), unformatted)[2],
        )

    def test_changed_value_needs_a_documented_content_digest(self):
        text = rust(paks=((A, "PORT_ONE"), (C, "[AutoPak::ControllerSave; 4]")))
        changed = sha(f"{A} {RUMBLE_ONE}\n{C} " + ",".join(["ControllerSave"] * 4) + "\n")
        self.assertEqual(
            check(text, doc())[2],
            [f"controller-accessories: content SHA-256 {changed}, documentation {PAKS_CONTENT}"],
        )

    def test_identity_bullet_is_found_by_label(self):
        moved = doc().replace(
            "### Beta\n\n- **Identity.**", f"### Beta\n\n- **Evidence.** `{C}`.\n- **Identity.**"
        )
        self.assertEqual(check(rust(), moved)[2], [])
        missing = doc().replace("### Beta\n\n- **Identity.**", "### Beta\n\n- **Source.**")
        self.assertIn(
            "memory-requirements: record 'Beta' has 0 identity bullets", check(rust(), missing)[2]
        )

    def test_record_without_one_digest_is_reported(self):
        both = doc(memory=(("Alpha", A), ("Beta", f"{B}` or `{C}")))
        self.assertIn(
            "memory-requirements: record 'Beta' names no single digest", check(rust(), both)[2]
        )
        broken = doc().replace("[same image](#alpha)", "[same image](#missing)")
        self.assertIn(
            "controller-accessories: record 'Alpha rumble' names no single digest",
            check(rust(), broken)[2],
        )

    def test_versions_must_agree(self):
        problems = check(rust(version=2), doc())[2]
        self.assertEqual(problems, ["memory-requirements: Rust v2, documentation v1"])

    def test_entries_must_be_well_formed(self):
        four = f"controller-accessories: {A} does not recommend four ports"
        cases = (
            ((A, "EMPTY"), four),
            ((A, "[AutoPak::OptionalRumble; 3]"), four),
            (("[0x11; 31]", "PORT_ONE"), "controller-accessories: key is not 32 bytes"),
            ((A, "PORT_ONE, PORT_ONE"), "controller-accessories: entry is not a (key, ports) pair"),
            ((A, "[0x01; 4]"), four),
            ((A, "(" + ", ".join(["AutoPak::OptionalRumble"] * 4) + ")"), four),
        )
        for entry, expected in cases:
            with self.subTest(entry=entry):
                problems = check(rust(paks=(entry, (C, "PORT_ONE"))), doc())[2]
                self.assertIn(expected, problems)

    def test_unparseable_or_missing_tables_name_the_cause(self):
        with self.assertRaisesRegex(ValueError, "AUTO_PAKS has 0 versions"):
            catalog.parse_rust(rust().split("/* A block")[0])
        doubled = rust() + "const REQUIRED_MEMORY_V2: &[[u8; 32]] = &[];\n"
        with self.assertRaisesRegex(ValueError, "REQUIRED_MEMORY has 2 versions"):
            catalog.parse_rust(doubled)
        broken = rust().replace("PORT_ONE),", "PORT_ONE + 1),", 1)
        with self.assertRaisesRegex(ValueError, "AUTO_PAKS_V1: unrecognized Rust"):
            catalog.parse_rust(broken)
        with self.assertRaisesRegex(ValueError, "AUTO_PAKS_V1: unknown name OTHER"):
            catalog.parse_rust(rust().replace("PORT_ONE),", "OTHER),", 1))
        with self.assertRaisesRegex(ValueError, "expression ends early"):
            catalog.parse_value(["[", "0x01", ","], lambda name: None)

    def test_byte_orders_normalize_to_the_same_digest(self):
        z64 = bytes([0x80, 0x37, 0x12, 0x40]) + bytes(range(256)) * 16
        v64 = b"".join(z64[i:i + 2][::-1] for i in range(0, len(z64), 2))
        n64 = b"".join(z64[i:i + 4][::-1] for i in range(0, len(z64), 4))
        expected = hashlib.sha256(z64).hexdigest()
        for image in (z64, v64, n64):
            self.assertEqual(catalog.normalized_digest(image), expected)
        self.assertIsNone(catalog.normalized_digest(b"\0\0\0\0" + z64[4:]))
        self.assertIsNone(catalog.normalized_digest(v64 + b"\0"))
        self.assertIsNone(catalog.normalized_digest(z64[:0xFFC]))

    def test_images_reproduce_records_by_title_and_size(self):
        z64 = bytes([0x80, 0x37, 0x12, 0x40]) + bytes(4092)
        digest = hashlib.sha256(z64).hexdigest()
        memory_doc = doc(
            memory=(("Alpha", A), ("Image", digest)), memory_content=sha(f"{A}\n{digest}\n")
        )
        _, by_key, problems = check(rust(memory=(A, digest)), memory_doc)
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

    def test_image_failures_never_name_files(self):
        z64 = bytes([0x80, 0x37, 0x12, 0x40]) + bytes(4092)
        _, by_key, _ = check(rust(), doc())
        with tempfile.TemporaryDirectory() as directory:
            Path(directory, "private-name.z64").write_bytes(z64)
            with open(Path(directory, "private-huge.z64"), "wb") as huge:
                huge.truncate(catalog.IMAGE_BYTES[1] + 1)
            real = Path.read_bytes

            def refuse(path):
                if path.name == "private-huge.z64":
                    raise AssertionError("read an image outside the size bounds")
                if path.name == "private-name.z64":
                    raise PermissionError(13, "denied", str(path))
                return real(path)

            with mock.patch.object(Path, "read_bytes", refuse):
                lines, problems = catalog.reproduce(Path(directory), by_key)
            self.assertEqual(problems, ["files that could not be read: 1"])
            self.assertFalse(any("private" in line for line in lines + problems))
            gone = str(Path(directory, "private-gone"))
            missing = subprocess.run(
                [sys.executable, "-I", str(SCRIPT), "--images", gone],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(missing.returncode, 1)
            self.assertNotIn("private", missing.stdout + missing.stderr)
            self.assertIn("images directory not found or unreadable", missing.stdout)

    def test_repository_catalog_matches_its_records_across_processes(self):
        outputs = []
        for seed in ("1", "2"):
            result = subprocess.run(
                [sys.executable, "-I", str(SCRIPT)],
                capture_output=True,
                text=True,
                env={**os.environ, "PYTHONHASHSEED": seed},
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            outputs.append(result.stdout)
        self.assertEqual(outputs[0], outputs[1])
        self.assertTrue(outputs[0].startswith("memory-requirements v1 content "))


if __name__ == "__main__":
    unittest.main()
