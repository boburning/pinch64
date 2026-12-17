# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise public evidence boundaries and safe publication without network calls."""

import copy
import json
import tempfile
import unittest
from html.parser import HTMLParser
from pathlib import Path
from unittest.mock import patch

import build


SOURCE = "a" * 40
TESTED = "b" * 40
WHEN = "2026-12-14T17:00:00Z"


def observation(identifier="case-before", outcome="failed"):
    return {
        "id": identifier, "origin": "project", "build": TESTED,
        "host": "Linux, software renderer", "adapter": "headless",
        "cpu": None, "rdram_mib": 4, "setup": "Erased save; virtual input.",
        "scenario": "Reach the title.", "level": "Title/menu", "outcome": outcome,
        "result": "The specified objective failed.", "limits": "No speed or audible output qualification.",
        "evidence": [f"{build.REPO}/issues/39#issuecomment-123"],
    }


def inventory():
    return {"version": 1, "revisions": [{
        "title": "Authored fixture", "revision": "1", "region": "NTSC", "sha256": None,
        "image": "Private source identity withheld", "save_board": "EEPROM",
        "observations": [observation()],
    }]}


def release(tag="v0.1.0", preview=False, published="2026-12-12T12:00:00Z", packages=True):
    return {
        "tag_name": tag, "name": tag, "draft": False, "prerelease": preview,
        "published_at": published, "html_url": f"{build.REPO}/releases/tag/{tag}",
        "assets": [{
            "label": "Pinch64 package: Linux x86-64", "name": "pinch64-linux.tar.gz",
            "state": "uploaded", "size": 1234,
            "browser_download_url": f"{build.REPO}/releases/download/{tag}/pinch64-linux.tar.gz",
        }] if packages else [],
    }


class Elements(HTMLParser):
    def __init__(self, source):
        super().__init__()
        self.elements = []
        self.feed(source)

    def handle_starttag(self, tag, attributes):
        self.elements.append((tag, dict(attributes)))


class Evidence(unittest.TestCase):
    def test_real_inventory_keeps_every_record_and_reference(self):
        data = build.validate_inventory(build.read_json(build.ROOT / "docs/compatibility.json"))
        source = build.render_compatibility(data)
        elements = Elements(source).elements
        games = [attributes for tag, attributes in elements if tag == "article"]
        observations = [attributes for tag, attributes in elements if tag == "details"]
        records = [item for revision in data["revisions"] for item in revision["observations"]]
        self.assertEqual(len(games), len(data["revisions"]))
        self.assertEqual(len(observations), len(records))
        self.assertEqual({attributes["id"] for attributes in observations}, {f'observation-{item["id"]}' for item in records})
        for item in records:
            if item.get("compared_with"):
                self.assertIn(f'href="#observation-{item["compared_with"]}"', source)
        self.assertIn("Privately held retail cartridge image", source)
        self.assertIn("<dt>Test date</dt><dd>Not recorded</dd>", source)
        self.assertNotIn(WHEN, source)

    def test_revision_duplicates_keep_separate_observations_and_outcomes(self):
        data = inventory()
        second = copy.deepcopy(data["revisions"][0])
        second["region"] = "PAL"
        second["observations"] = [observation("case-after", "passed")]
        second["observations"][0]["compared_with"] = "case-before"
        data["revisions"].append(second)
        source = build.render_compatibility(build.validate_inventory(data))
        elements = Elements(source).elements
        self.assertEqual(len([1 for tag, attrs in elements if tag == "article"]), 2)
        outcomes = {attrs["id"]: attrs["data-outcome"] for tag, attrs in elements if tag == "details"}
        self.assertEqual(outcomes, {"observation-case-before": "failed", "observation-case-after": "passed"})
        self.assertIn(f"{build.REPO}/commit/{TESTED}", source)

    def test_text_is_escaped_and_filter_attributes_keep_literal_values(self):
        data = inventory()
        title = '<script>alert("title")</script> & @@DOWNLOADS@@'
        data["revisions"][0]["title"] = title
        data["revisions"][0]["observations"][0]["result"] = '<img src=x onerror="alert(1)">'
        source = build.render_compatibility(build.validate_inventory(data))
        elements = Elements(source).elements
        self.assertFalse(any(tag in ("script", "img") for tag, attrs in elements))
        article = next(attrs for tag, attrs in elements if tag == "article")
        self.assertIn(title.lower(), article["data-search"])
        self.assertIn("&lt;script&gt;", source)
        self.assertIn("&lt;img", source)

    def test_unknown_values_and_explicit_test_date_are_not_inferred(self):
        data = inventory()
        item = data["revisions"][0]["observations"][0]
        item["build"] = None
        item["level"] = None
        item["tested_at"] = "2026-12-10"
        source = build.render_compatibility(build.validate_inventory(data))
        self.assertIn("No level established", source)
        self.assertIn("<dt>Tested build</dt><dd>Not recorded</dd>", source)
        self.assertIn('<time datetime="2026-12-10">2026-12-10</time>', source)
        self.assertNotIn(WHEN, source)

    def test_reached_level_is_distinct_from_scenario_outcome(self):
        data = inventory()
        observations = data["revisions"][0]["observations"]
        source = build.render_compatibility(build.validate_inventory(data))
        self.assertIn("Level reached · Title/menu", source)
        self.assertIn("Scenario failed", source)
        self.assertNotIn("Highest level", source)
        observations.append(dict(observation("boot", "passed"), level="Boots"))
        source = build.render_compatibility(build.validate_inventory(data))
        self.assertIn("across all revisions · <strong>Boots</strong>", source)
        self.assertIn("Scenario passed", source)

    def test_bad_evidence_and_broken_ids_refuse_publication(self):
        for url in ("javascript:alert(1)", "http://example.com/evidence", "https://user:secret@example.com/", "https://example.com/\nother"):
            with self.subTest(url=url):
                data = inventory()
                data["revisions"][0]["observations"][0]["evidence"] = [url]
                with self.assertRaises(ValueError):
                    build.validate_inventory(data)
        for change in ("duplicate", "dangling", "self", "unsafe-id"):
            with self.subTest(change=change):
                data = inventory()
                items = data["revisions"][0]["observations"]
                if change == "duplicate":
                    items.append(copy.deepcopy(items[0]))
                elif change == "dangling":
                    items[0]["compared_with"] = "missing"
                elif change == "self":
                    items[0]["compared_with"] = items[0]["id"]
                else:
                    items[0]["id"] = 'case" onclick="alert(1)'
                with self.assertRaises(ValueError):
                    build.validate_inventory(data)


class Releases(unittest.TestCase):
    def test_no_releases_is_an_honest_source_build_route(self):
        source = build.render_downloads(build.public_releases([]))
        self.assertIn("No public releases", source)
        self.assertIn("frontend/qt/README.md", source)
        self.assertNotIn("/releases/latest", source)
        self.assertFalse(any("/releases/download/" in attrs.get("href", "") for tag, attrs in Elements(source).elements))

    def test_preview_is_separate_and_drafts_and_unmarked_assets_stay_private(self):
        draft = {"draft": True, "name": "Unannounced release", "private": "not-for-publication"}
        preview = release("v0.2-preview", True, "2026-12-14T12:00:00Z")
        preview["assets"].append({"name": "pinch64-source.zip", "label": None})
        preview["assets"].append({"name": "symbols.zip", "label": "Debug symbols"})
        values = build.public_releases([draft, release(), preview])
        source = build.render_downloads(values)
        self.assertIn("<h3>Stable</h3>", source)
        self.assertIn("<h3>Preview</h3>", source)
        self.assertIn("v0.2-preview", source)
        self.assertIn("v0.1.0", source)
        for secret in ("Unannounced", "not-for-publication", "pinch64-source.zip", "symbols.zip"):
            self.assertNotIn(secret, source + json.dumps(values))

    def test_publication_date_selects_release_and_keeps_older_package_explicit(self):
        previous = release("v1", published="2026-12-12T12:00:00Z")
        newer = release("v2", published="2026-12-13T12:00:00Z", packages=False)
        previous["created_at"] = "2026-12-14T12:00:00Z"
        source = build.render_downloads(build.public_releases([newer, previous]))
        self.assertIn("Newer release", source)
        self.assertIn("These downloads belong to v1", source)
        self.assertIn("/releases/download/v1/pinch64-linux.tar.gz", source)
        self.assertNotIn("/releases/download/v2/", source)

    def test_empty_or_unfinished_package_is_not_downloadable(self):
        for field, value in (("size", 0), ("state", "starter")):
            with self.subTest(field=field):
                data = release()
                data["assets"][0][field] = value
                source = build.render_downloads(build.public_releases([data]))
                self.assertIn("No application downloads are listed", source)
                self.assertNotIn("/releases/download/", source)

    def test_published_release_without_usable_packages_keeps_build_route(self):
        empty = release(packages=False)
        unmarked = release()
        unmarked["assets"][0]["label"] = "Debug symbols"
        unfinished = release()
        unfinished["assets"][0]["state"] = "starter"
        for data in (empty, unmarked, unfinished):
            with self.subTest(assets=data["assets"]):
                source = build.render_downloads(build.public_releases([data]))
                links = {attrs.get("href") for tag, attrs in Elements(source).elements if tag == "a"}
                self.assertIn(f"{build.REPO}/blob/main/frontend/qt/README.md", links)
                self.assertFalse(any("/releases/download/" in url for url in links))

    def test_remote_failures_and_ambiguous_metadata_are_not_empty_states(self):
        broken = [
            {"message": "API rate limit exceeded"},
            [dict(release(), draft="false")],
            [dict(release(), prerelease="false")],
            [dict(release(), published_at="2026-12-14")],
            [dict(release(), assets=None)],
            [release(), release()],
        ]
        for value in broken:
            with self.subTest(value=value):
                with self.assertRaises(ValueError):
                    build.public_releases(value)

    def test_package_links_cannot_leave_the_named_release(self):
        invalid = [
            "https://github.com/another/project/releases/download/v0.1.0/pinch64-linux.tar.gz",
            f"{build.REPO}/releases/download/v0.2.0/pinch64-linux.tar.gz",
            f"{build.REPO}/releases/download/v0.1.0/other.tar.gz",
            f"{build.REPO}/releases/download/v0.1.0/pinch64-linux.tar.gz?redirect=elsewhere",
            "javascript:alert(1)",
        ]
        for url in invalid:
            with self.subTest(url=url):
                data = release()
                data["assets"][0]["browser_download_url"] = url
                with self.assertRaises(ValueError):
                    build.public_releases([data])
        safe = release()
        safe["assets"][0]["label"] = 'Pinch64 package: Linux <img src=x onerror="alert(1)">'
        source = build.render_downloads(build.public_releases([safe]))
        self.assertFalse(any(tag == "img" for tag, attrs in Elements(source).elements))


class Publication(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name) / "checkout"
        (self.root / "docs").mkdir(parents=True)
        (self.root / "site").mkdir()
        self.inventory_path = self.root / "docs/compatibility.json"
        self.inventory_path.write_text(json.dumps(inventory()), encoding="utf-8")
        self.releases_path = Path(self.temporary.name) / "releases.json"
        self.releases_path.write_text("[]", encoding="utf-8")
        (self.root / "site/index.html").write_text(
            '<!doctype html><html><body data-source="@@SOURCE_REVISION@@">@@DOWNLOADS@@@@COMPATIBILITY@@@@REFRESH@@</body></html>',
            encoding="utf-8",
        )
        (self.root / "site/style.css").write_text("body { color: black; }", encoding="utf-8")
        (self.root / "site/app.js").write_text('"use strict";', encoding="utf-8")
        self.output = self.root / "target/public-site"

    def generate(self, output=None):
        return build.build_site(self.root, self.releases_path, SOURCE, output or self.output, WHEN)

    def snapshot(self):
        return {path.name: path.read_bytes() for path in self.output.iterdir()}

    def test_reproducible_output_and_literal_tokens_in_evidence(self):
        data = inventory()
        data["revisions"][0]["observations"][0]["result"] = "@@DOWNLOADS@@ is recorded literal text."
        self.inventory_path.write_text(json.dumps(data), encoding="utf-8")
        metadata = self.generate()
        first = self.snapshot()
        self.generate()
        self.assertEqual(first, self.snapshot())
        self.assertEqual(set(first), build.GENERATED_FILES)
        self.assertEqual(metadata["source_revision"], SOURCE)
        self.assertEqual(metadata["observations"], 1)
        source = first["index.html"].decode()
        self.assertIn("@@DOWNLOADS@@ is recorded literal text.", source)
        self.assertIn(f"/commit/{TESTED}", source)
        self.assertIn(f"/commit/{SOURCE}", source)

    def test_invalid_input_preserves_the_last_output(self):
        self.generate()
        previous = self.snapshot()
        self.releases_path.write_text('{"message":"unavailable"}', encoding="utf-8")
        with self.assertRaises(ValueError):
            self.generate()
        self.assertEqual(previous, self.snapshot())
        self.releases_path.write_text("[]", encoding="utf-8")
        (self.root / "site/index.html").write_text("@@UNKNOWN@@", encoding="utf-8")
        with self.assertRaises(ValueError):
            self.generate()
        self.assertEqual(previous, self.snapshot())

    def test_failed_final_replacement_restores_previous_output(self):
        self.generate()
        previous = self.snapshot()
        replace = build.os.replace

        def refuse_new(source, destination):
            if Path(source).name == "new":
                raise OSError("simulated publication failure")
            return replace(source, destination)

        with patch.object(build.os, "replace", side_effect=refuse_new):
            with self.assertRaises(OSError):
                self.generate()
        self.assertEqual(previous, self.snapshot())

    def test_source_and_unowned_directories_cannot_be_replaced(self):
        for output in (self.root, self.root.parent, self.root / "docs", self.root / "site", self.root / "target"):
            with self.subTest(output=output):
                with self.assertRaises(ValueError):
                    self.generate(output)
        self.output.mkdir(parents=True)
        (self.output / "valuable.txt").write_text("keep", encoding="utf-8")
        with self.assertRaises(ValueError):
            self.generate()
        self.assertEqual((self.output / "valuable.txt").read_text(), "keep")

    def test_duplicate_json_keys_are_rejected(self):
        self.releases_path.write_text('[{"draft":true,"draft":false}]', encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
            self.generate()


if __name__ == "__main__":
    unittest.main()
