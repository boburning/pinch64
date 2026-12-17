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
from test_build import Elements, SOURCE, WHEN, inventory, observation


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
        self.assertEqual(catalog.report(rows, [revision], build.record_id).index, {
            "demo (usa)": "game-" + build.record_id(revision),
            "demo (usa) (rev 1)": "unrecorded",
            "demo (usa) (lodgenet)": "pending",
            "demo (usa).z64": "game-" + build.record_id(revision),
            "demo (usa) (rev 1).z64": "unrecorded",
            "demo (usa) (lodgenet).z64": "pending",
        })
        with self.assertRaisesRegex(ValueError, "Ambiguous"):
            catalog.report(rows + [dict(rows[0], id="11", sha256="")], [revision], build.record_id)

    def test_actual_filename_and_cross_archive_conflicts(self):
        _, rows = catalog.parse_dat(dat(game().replace(".z64", " (Fixed).z64") + game("8", "Other")))
        index = catalog.report(rows, [], str).index
        self.assertEqual(index["demo (usa) (fixed).z64"], "unrecorded")
        self.assertNotIn("demo (usa).z64", index)
        for field, value in (("filename", "Demo (USA)"), ("filename", "DEMO (USA) (Fixed).z64"),
                             ("name", "demo (usa) (fixed).z64")):
            with self.subTest(field=field, value=value), self.assertRaisesRegex(ValueError, "Ambiguous"):
                catalog.report([rows[0], {**rows[1], field: value}], [], str)

    def test_bad_dumps_are_diagnostic_only_even_with_a_hash(self):
        _, rows = catalog.parse_dat(dat((game() + game("8", "Other", None)).replace("verified", "baddump")))
        report = catalog.report(rows, [], str)
        self.assertEqual(set(report.index.values()), {"bad-dump"})
        self.assertEqual(report.totals["known_bad"], 2)
        self.assertEqual(report.totals["pending"] + report.totals["no_record"], 0)
        for row in exported(report.csv):
            self.assertEqual((row["evidence"], row["record"]), (catalog.DIAGNOSTIC, ""))
        with self.assertRaisesRegex(ValueError, "known bad dump"):
            catalog.report(rows, [dict(sha256="a" * 64, observations=[observation()])], str)
        with self.assertRaisesRegex(ValueError, "known bad dump"):
            catalog.report(rows, [], str, {"8": "8"})

    def test_bad_dump_alias_cannot_borrow_a_verified_identity(self):
        bad = game("8", "Other", None).replace("verified", "baddump")
        for games in (game() + bad, bad + game(), game().replace('status="verified"', '') + bad):
            with self.subTest(games=games), self.assertRaisesRegex(ValueError, "Conflicting bad dump status"):
                catalog.parse_dat(dat(games))

    def test_wrong_scope_empty_partial_duplicate_and_conflicting_data(self):
        valid = dat(game())
        for invalid in (b"not xml", dat(""), valid.replace(b">24<", b">83<"),
                        valid.replace(b"BigEndian", b"LittleEndian"), dat(game() * 2),
                        dat(game(digest="")), dat(game(digest="1234")), dat(game(name="")),
                        valid.replace(b"verified", b"newstatus"),
                        valid.replace(b"4096", b"0"), valid.replace(b"12345678", b"?"),
                        dat(game() + game("8").replace('size="4096"', 'size="8192"'))):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                catalog.parse_dat(invalid)

    def test_aliases_categories_gaps_and_unlinked_records(self):
        _, rows = catalog.parse_dat(dat(game(digest="A" * 64) + game("8", "Alias, The")
                                        + game("9", "Demo (Europe)", "d" * 64)
                                        + game("10", "Demo (USA) (Rev 1)", None)))
        revisions = [dict(sha256="a" * 64, observations=[observation()]), dict(sha256=None, observations=[])]
        result = catalog.report(rows, revisions, lambda r: "record", {"0007": "0007", "8": "0007", "9": "9"})
        totals, aliases, data = result.totals, result.aliases, result.csv
        self.assertEqual((totals["retail_editions"], totals["recorded_retail_editions"]), (3, 2))
        self.assertEqual((totals["retail_titles"], totals["recorded_retail_titles"]), (2, 1))
        self.assertEqual(aliases, {"a" * 64: ["Alias, The", "Demo (USA)"]})
        self.assertEqual((totals["linked_revisions"], totals["linked_observations"], totals["unlinked_revisions"]),
                         (1, 1, 1))
        self.assertIn("0007 -> 0001", totals["missing_parents"])
        records = exported(data)
        self.assertEqual([r["evidence"] for r in records],
                         [catalog.LINKED, catalog.ABSENT, catalog.LINKED, catalog.PENDING])
        self.assertEqual(records[2]["archive_id"], "0007")
        self.assertEqual([r["retail_family_id"] for r in records], ["0007", "9", "0007", ""])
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
            for f in ("index.html", "style.css", "app.js", "not-tried.json", "catalog.html", "catalog.js"):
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
            self.assertIn("New &amp; rare (USA) (Rev 2)", (output / "catalog.html").read_text(encoding="utf-8"))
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
        result = catalog.report(resolved, revisions, build.record_id)
        index = result.index
        self.assertEqual(index["john romero's daikatana (usa)"], "game-" + build.record_id(revision))
        totals, report = result.totals, result.csv
        prior = catalog.report(rows, revisions, build.record_id).totals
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
        manifest, rows = catalog.load_catalog(build.ROOT)
        data = build.validate_inventory(build.read_json(build.ROOT / "docs/compatibility.json"))
        revisions = data["revisions"]
        rows = catalog.reviewed_rows(manifest, rows, revisions)
        groups = catalog.retail_groups(build.ROOT, rows, manifest["sha256"])
        result = catalog.report(rows, revisions, build.record_id, groups)
        totals, aliases, report = result.totals, result.aliases, result.csv
        self.assertEqual(len(rows), totals["linked_archives"] + totals["no_record"]
                         + totals["pending"] + totals["known_bad"])
        for row in rows:
            name, filename = [row[key].lower().replace("’", "'") for key in ("name", "filename")]
            self.assertEqual(result.index[name], result.index[filename])
            self.assertEqual(result.index[name] == "bad-dump", row["status"] == "baddump")
        self.assertEqual(len(revisions), len(aliases) + totals["unlinked_revisions"])
        self.assertEqual(len(rows), len(exported(report)))
        observed = {r["sha256"] for r in revisions if r["sha256"] and r["observations"]}
        self.assertEqual(set(aliases), observed & {r["sha256"] for r in rows})

    def test_static_catalog_links_resolve_to_the_same_records_as_the_csv(self):
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            rel, out = root / "releases.json", root / "target/site"
            rel.write_text("[]", encoding="utf-8")
            totals = build.build_site(build.ROOT, rel, SOURCE, out, WHEN)["catalog"]
            items = Elements((out / "catalog.html").read_text(encoding="utf-8")).elements
            home = Elements((out / "index.html").read_text(encoding="utf-8")).elements
            rows = exported((out / "n64.csv").read_bytes())
        ids = {a["id"] for _, a in home if "id" in a}
        anchors = [a["href"].split("#")[1] for tag, a in items
                   if tag == "a" and a.get("href", "").startswith("index.html#game-")]
        records = [r["record"].split("#")[1] for r in rows if r["record"]]
        self.assertTrue(set(anchors) <= ids)
        self.assertEqual(len(anchors), len(records) + sum(totals["projects"].values()))
        self.assertEqual(anchors[-len(records):], records)
        self.assertEqual([a["id"] for tag, a in items if tag == "li" and "data-result" in a],
                         ["archive-" + row["archive_id"] for row in rows])
