# SPDX-License-Identifier: GPL-3.0-or-later
"""Pin release identities without freezing the size of a live inventory."""

import csv
import io
import json
import tempfile
import unittest
from pathlib import Path

import build
import catalog
from test_build import SOURCE, WHEN, inventory, observation


def game(number="0007", name="Demo (USA)", digest="a" * 64):
    strong = f'sha256="{digest}"' if digest is not None else ""
    return (f'<game id="{number}" name="{name}" cloneofid="0001">'
            '<category>Games</category><category>Demos</category>'
            f'<rom name="{name}.z64" size="4096" crc="12345678" md5="{"b" * 32}" '
            f'sha1="{"c" * 40}" {strong} status="verified"/></game>')


def dat(games):
    return ('<datafile><header><id>24</id><name>Nintendo - Nintendo 64 (BigEndian)</name>'
            f'<version>20261112-143258</version></header>{games}</datafile>').encode()


def exported(data):
    return list(csv.DictReader(io.StringIO(data.decode("utf-8-sig"))))


class Catalog(unittest.TestCase):
    def test_full_names_reserve_even_unrecorded_and_pending_editions(self):
        _, rows = catalog.parse_dat(dat(game() + game("8", "Demo (USA) (Rev 1)", "d" * 64)
                                        + game("9", "Demo (USA) (LodgeNet)", None)))
        revision = dict(inventory()["revisions"][0], sha256="a" * 64)
        self.assertEqual(build.edition_index(rows, [revision]), {
            "demo (usa)": "game-" + build.record_id(revision),
            "demo (usa) (rev 1)": "unrecorded",
            "demo (usa) (lodgenet)": "pending",
        })
        with self.assertRaisesRegex(ValueError, "Ambiguous"):
            build.edition_index(rows + [dict(rows[0], sha256="")], [revision])

    def test_wrong_scope_empty_partial_duplicate_and_conflicting_data(self):
        valid = dat(game())
        for invalid in (b"not xml", dat(""), valid.replace(b">24<", b">83<"),
                        valid.replace(b"BigEndian", b"LittleEndian"), dat(game() * 2),
                        dat(game(digest="")), dat(game(digest="1234")), dat(game(name="")),
                        valid.replace(b"4096", b"0"), valid.replace(b"12345678", b"?"),
                        dat(game() + game("8").replace('size="4096"', 'size="8192"'))):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                catalog.parse_dat(invalid)

    def test_aliases_categories_gaps_and_unlinked_records(self):
        _, rows = catalog.parse_dat(dat(game(digest="A" * 64) + game("8", "Alias, The")
                                        + game("9", "Demo (Europe)", "d" * 64)
                                        + game("10", "Demo (USA) (Rev 1)", None)))
        revisions = [dict(sha256="a" * 64, observations=[observation()]), dict(sha256=None, observations=[])]
        totals, aliases, data = catalog.report(rows, revisions, lambda r: "record")
        self.assertEqual(aliases, {"a" * 64: ["Alias, The", "Demo (USA)"]})
        self.assertEqual((totals["linked_revisions"], totals["linked_observations"], totals["unlinked_revisions"]),
                         (1, 1, 1))
        self.assertIn("0007 -> 0001", totals["missing_parents"])
        records = exported(data)
        self.assertEqual([r["evidence"] for r in records],
                         [catalog.LINKED, catalog.ABSENT, catalog.LINKED, catalog.PENDING])
        self.assertEqual(records[2]["archive_id"], "0007")
        self.assertEqual(records[2]["categories"], "Games; Demos")
        self.assertEqual(records[3]["record"], "")
        self.assertEqual(records[1]["observations"], "")
        with self.assertRaises(ValueError):
            catalog.report([dict(rows[0], name="=1+1")], revisions, str)

    def test_preview_exposes_renames_and_identity_changes(self):
        _, before = catalog.parse_dat(dat(game() + game("08")))
        _, after = catalog.parse_dat(dat(game(name="New") + game("09") + game("08", digest="d" * 64)))
        diff = list(catalog.changes(before, after, {"a" * 64: "known"}))
        self.assertIn("[name, filename]", diff[0])
        self.assertIn("known -> known", diff[0])
        self.assertIn("known -> none", diff[1])
        self.assertIn("[added]", diff[2])
        self.assertIn("[removed]", list(catalog.changes(after, before, {}))[2])

    def test_build_tracks_inventory_and_preserves_previous_site_on_error(self):
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            (root / "docs").mkdir()
            (root / "site/catalog").mkdir(parents=True)
            for f in ("index.html", "style.css", "app.js", "not-tried.json"):
                (root / "site" / f).write_bytes((build.ROOT / "site" / f).read_bytes())
            rel = root / "releases.json"
            rel.write_text("[]", encoding="utf-8")
            output = root / "target/site"
            source = root / "site/catalog/n64-big-endian.dat"
            data = inventory()
            revision = data["revisions"][0]
            revision["sha256"] = "a" * 64

            def generate():
                (root / "docs/compatibility.json").write_text(json.dumps(data), encoding="utf-8")
                return build.build_site(root, rel, SOURCE, output, WHEN)

            def pin(games):
                source.write_bytes(dat(games))
                meta = dict(name=catalog.SYSTEM, system_id="24", version="20261112-143258", file=source.name,
                            sha256=build.hashlib.sha256(source.read_bytes()).hexdigest())
                (source.parent / "manifest.json").write_text(json.dumps(meta), encoding="utf-8")

            pin(game())
            first = generate()
            report = output / "n64.csv"
            initial = report.read_bytes()
            anchor = "#game-" + build.record_id(revision)
            self.assertTrue(exported(initial)[0]["record"].endswith(anchor))
            self.assertIn('id="' + anchor[1:] + '"', (output / "index.html").read_text(encoding="utf-8"))
            revision["observations"].append(observation("second"))
            self.assertEqual(generate()["catalog"]["linked_observations"], 2)
            self.assertEqual(exported(report.read_bytes())[0]["observations"], "2")
            revision["observations"].pop()
            generate()
            self.assertEqual(initial, report.read_bytes())
            pin(game(name="New &amp; rare (USA) (Rev 2)"))
            self.assertEqual(first["compatibility_sha256"], generate()["compatibility_sha256"])
            page = (output / "index.html").read_text(encoding="utf-8")
            self.assertRegex(page, r'data-search="[^"]*new rare usa rev 2')
            self.assertIn("New &amp; rare (USA) (Rev 2)", page)
            pin(game(digest="d" * 64))
            self.assertEqual(generate()["catalog"]["linked_revisions"], 0)
            self.assertNotIn("new rare", (output / "index.html").read_text(encoding="utf-8"))
            previous = report.read_bytes()
            source.write_bytes(b"")
            with self.assertRaisesRegex(ValueError, "checksum"):
                generate()
            self.assertEqual(previous, report.read_bytes())

    def test_reviewed_identity_is_scoped_to_the_source_and_observed_digest(self):
        manifest, rows = catalog.load_catalog(build.ROOT)
        revisions = build.read_json(build.ROOT / "docs/compatibility.json")["revisions"]
        original = next(r for r in rows if r["id"] == "0351")
        digest = "b7a2db013ff1e0628fec4dd87399eb01ede4a3f185be2e7653ff2e072bf42f6c"
        revision = next(r for r in revisions if r["sha256"] == digest)
        resolved = catalog.reviewed_rows(manifest, rows, revisions)
        self.assertEqual([r["id"] for a, r in zip(rows, resolved) if a != r], ["0351"])
        self.assertEqual(original["sha256"], "")
        index = build.edition_index(resolved, revisions)
        self.assertEqual(index["john romero's daikatana (usa)"], "game-" + build.record_id(revision))
        totals, _, report = catalog.report(resolved, revisions, build.record_id)
        prior, _, _ = catalog.report(rows, revisions, build.record_id)
        self.assertEqual(totals["linked_observations"] - prior["linked_observations"],
                         len(revision["observations"]))
        entry, = [r for r in exported(report) if r["reviewed_sha256"]]
        self.assertEqual((entry["archive_id"], entry["sha256"], entry["reviewed_sha256"]), ("0351", "", digest))

        for changed in (dict(manifest, sha256="0" * 64), dict(manifest, system_id="25")):
            self.assertEqual(catalog.reviewed_rows(changed, rows, revisions), rows)
        self.assertEqual(catalog.reviewed_rows(manifest, rows, []), rows)
        for source, evidence in (([original], [dict(revision, sha256="e" * 64)]),
                                 ([dict(original, sha256="f" * 64)], revisions),
                                 ([original, dict(original, id="9999")], revisions)):
            with self.assertRaisesRegex(ValueError, "Conflicting reviewed identity"):
                catalog.reviewed_rows(manifest, source, evidence)

    def test_checked_in_catalog_builds_from_current_public_records(self):
        _, rows = catalog.load_catalog(build.ROOT)
        data = build.validate_inventory(build.read_json(build.ROOT / "docs/compatibility.json"))
        revisions = data["revisions"]
        totals, aliases, report = catalog.report(rows, revisions, build.record_id)
        self.assertEqual(len(rows), totals["linked_archives"] + totals["no_record"] + totals["pending"])
        self.assertEqual(len(revisions), len(aliases) + totals["unlinked_revisions"])
        self.assertEqual(len(rows), len(exported(report)))
        observed = {r["sha256"] for r in revisions if r["sha256"] and r["observations"]}
        self.assertEqual(set(aliases), observed & {r["sha256"] for r in rows})
