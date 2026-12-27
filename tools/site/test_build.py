# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise public evidence boundaries and safe publication without network calls."""

import copy
import json
import re
import shutil
import subprocess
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


def summarized(label="early-test", platforms=None):
    """Return an inventory whose two editions share one player summary.

    The records are arranged so that the generator derives `label`.
    """
    data = inventory()
    second = copy.deepcopy(data["revisions"][0])
    second["region"] = "PAL"
    second["observations"] = [observation("case-after", "passed")]
    data["revisions"].append(second)
    for revision, edition in zip(data["revisions"], ("NTSC, v1.0", "PAL, v1.0")):
        revision["game"] = "authored-fixture"
        revision["edition"] = edition
    answer = lambda value: {"state": value, "note": "Recorded note.", "sources": ["case-after"]}
    data["games"] = [{
        "id": "authored-fixture", "title": "Authored fixture", "kind": "homebrew",
        "summary": "A one-sentence reason.", "answer": "A plain answer.", "sources": ["case-after"],
        "players": {"checked": 1, "max": 4, "note": "One player.", "sources": ["case-after"]},
        "saving": answer("with-setting"), "ending": answer("not-checked"),
        "before_you_start": [{"kind": "setting", "title": "Turn it on", "body": "Off by default.", "sources": ["case-after"]}],
        "platforms": platforms or [{"name": "Linux", "note": "Automated run.", "sources": ["case-after"]}],
    }]
    if label == "known-problem" and not platforms:
        data["games"][0]["platforms"][0].update(problem=True, sources=["case-before"])
    if label in ("playable", "playable-with-setting", "played-to-end"):
        game = data["games"][0]
        item = second["observations"][0]
        item.update(result="Scenario passed.", platform="Linux", adapter="Qt", level="Playable", limits="One session.",
                    default_settings=label == "playable")
        game["saving"] = answer("works")
        game["before_you_start"] = []
        if label == "playable-with-setting":
            game["before_you_start"] = [{"kind": "setting", "title": "Set memory",
                                         "body": "Select 8 MiB.", "sources": ["case-after"]}]
        if label == "played-to-end":
            item["level"] = "Verified through completion"
            game["ending"] = answer("reached")
    return data


def classes(elements, name):
    return [attrs for tag, attrs in elements if name in (attrs.get("class") or "").split()]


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
        observations = classes(elements, "observation")
        records = [item for revision in data["revisions"] for item in revision["observations"]]
        self.assertEqual(len(classes(elements, "game")), len(build.player_entries(data)))
        self.assertEqual(len(observations), len(records))
        self.assertEqual({attributes["id"] for attributes in observations}, {f'observation-{item["id"]}' for item in records})
        for item in records:
            if item.get("compared_with"):
                self.assertIn(f'href="#observation-{item["compared_with"]}"', source)
        self.assertIn("Privately held retail cartridge image", source)
        self.assertIn("<dt>Test date</dt><dd>Not recorded</dd>", source)

    def test_real_summaries_trace_to_observations_of_the_same_game(self):
        data = build.validate_inventory(build.read_json(build.ROOT / "docs/compatibility.json"))
        source = build.render_compatibility(data)
        for entry in build.player_entries(data):
            if not entry["summarized"]:
                self.assertTrue(entry["sources"], entry["title"])
                self.assertTrue(all(key.startswith("survey-") for key in entry["sources"]), entry["title"])
                self.assertEqual(entry["label"], "early-test")
                self.assertIn("automated", entry["summary"])
            start = source.index(f'id="{entry["anchor"]}"')
            game = source[start:source.index("</li>", source.index('class="game-permalink"', start))]
            for identifier in entry["sources"]:
                self.assertIn(f'href="#observation-{identifier}"', game)
                self.assertIn(f'id="observation-{identifier}"', game)
        summary = build.render_compatibility_summary(data, build.read_json(build.ROOT / "site/not-tried.json")["titles"])
        count = sum(entry["label"] == "playable" for entry in build.player_entries(data))
        earned = re.search(r"<strong>(No game|\d+ entr(?:y|ies)) (?:has|have) earned Playable", summary)
        self.assertIsNotNone(earned)
        self.assertEqual(0 if earned[1] == "No game" else int(earned[1].split()[0]), count)

    def test_revision_duplicates_keep_separate_observations_and_outcomes(self):
        data = inventory()
        second = copy.deepcopy(data["revisions"][0])
        second["region"] = "PAL"
        second["observations"] = [observation("case-after", "passed")]
        second["observations"][0]["compared_with"] = "case-before"
        data["revisions"].append(second)
        source = build.render_compatibility(build.validate_inventory(data))
        elements = Elements(source).elements
        self.assertEqual(len(classes(elements, "game")), 2)
        outcomes = {attrs["id"]: attrs["data-outcome"] for attrs in classes(elements, "observation")}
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
        game = classes(elements, "game")[0]
        self.assertIn(build.fold(title), game["data-search"])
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
        self.assertIn("Recorded level · Title/menu", source)
        self.assertIn("Scenario failed", source)
        self.assertNotIn("Highest level", source)
        observations.append(dict(observation("boot", "passed"), level="Boots"))
        source = build.render_compatibility(build.validate_inventory(data))
        self.assertIn("Recorded level · Boots", source)
        self.assertNotIn("Highest level", source)
        self.assertIn("Scenario passed", source)

    def test_misspelled_or_invented_levels_refuse_publication(self):
        for level in ("Playble", "title/menu", "Untested"):
            with self.subTest(level=level):
                data = inventory()
                data["revisions"][0]["observations"][0]["level"] = level
                with self.assertRaisesRegex(ValueError, r"case-before\.level.*recognized evidence level"):
                    build.validate_inventory(data)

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


class PlayerView(unittest.TestCase):
    @unittest.skipUnless(shutil.which("node"), "Node.js needed to run the browser matcher")
    def test_edition_search(self):
        subprocess.run(["node", Path(__file__).with_name("test_search.js")], check=True)

    def test_evidence_links_identify_the_test_and_keep_the_observation_id(self):
        data = summarized()
        check = data["revisions"][1]["observations"][0]
        check["tested_at"] = "2026-12-16"
        source = build.render_compatibility(build.validate_inventory(data))
        label = "Linux (PAL, v1.0) · Title/menu · 16 Dec 2026"
        link = f'<a href="#observation-case-after" aria-label="{label} · case-after">{label}</a>'
        self.assertEqual(source.count(link), 6)  # Answer, setting, players, saving, ending and platform.
        self.assertNotIn(">Test 1</a>", source)

        data = summarized()
        data["revisions"][1]["observations"].append(observation("also-passed", "passed"))
        data["games"][0]["platforms"][0]["sources"].append("also-passed")
        source = build.render_compatibility(build.validate_inventory(data))
        for key in ("case-after", "also-passed"):
            self.assertIn(f'>Linux (PAL, v1.0) · Title/menu · Scenario passed · {key}</a>', source)

    def test_records_without_player_fields_still_build(self):
        data = inventory()
        self.assertNotIn("games", data)
        source = build.render_compatibility(build.validate_inventory(data))
        self.assertIn(build.UNSUMMARIZED, source)
        self.assertIn('id="observation-case-before"', source)
        self.assertIn('data-label="early-test"', source)
        self.assertNotIn('data-label="known-problem"', source)
        self.assertIn("No game has earned Playable yet.", build.render_compatibility_summary(data))

    def test_every_label_shows_a_word_an_icon_and_its_promise(self):
        for label, (name, promise, symbol, tone) in build.LABELS.items():
            if label == "not-tried":
                continue
            with self.subTest(label=label):
                source = build.render_compatibility(build.validate_inventory(summarized(label)))
                heading = source[source.index('<div class="group-head"'):source.index("</div>", source.index('<div class="group-head"'))]
                self.assertIn(f'data-tone="{tone}"', heading)
                self.assertIn(f'href="#icon-{symbol}"', heading)
                self.assertIn(build.escape(name), heading)
                self.assertIn(build.escape(promise), heading)
                row = source[source.index('<span class="game-status">'):source.index('<span class="game-reason">')]
                self.assertIn(f'<strong>{build.escape(name)}</strong>', row)
                self.assertIn(f'href="#icon-{symbol}"', row)
        guide = build.render_compatibility_summary(inventory())
        for name, promise, symbol, tone in build.LABELS.values():
            self.assertIn(build.escape(promise), guide)

    def test_verdict_is_derived_from_labels(self):
        self.assertIn("No game has earned Playable yet.", build.render_compatibility_summary(build.validate_inventory(summarized("playable-with-setting"))))
        self.assertIn("No game has earned Playable yet.", build.render_compatibility_summary(build.validate_inventory(summarized("played-to-end"))))
        self.assertIn("1 entry has earned Playable.", build.render_compatibility_summary(build.validate_inventory(summarized("playable"))))
        data = summarized("playable")
        other = json.loads(json.dumps(data).replace("authored-fixture", "other-fixture")
                           .replace("Authored fixture", "Other fixture").replace("case-", "other-"))
        data["games"].extend(other["games"])
        data["revisions"].extend(other["revisions"])
        self.assertIn("2 entries have earned Playable.", build.render_compatibility_summary(build.validate_inventory(data)))

    def test_platform_scope_reads_as_a_list(self):
        entry = {"label": "early-test", "platforms": [
            {"name": name, "label": "early-test"} for name in ("Windows", "Linux", "libretro")]}
        self.assertIn("on Windows, Linux and libretro", build.render_status(entry))

    def test_labels_come_from_records_not_from_authors(self):
        for label in build.LABELS:
            if label == "not-tried":
                continue
            with self.subTest(label=label):
                game = build.validate_inventory(summarized(label))["games"][0]
                self.assertEqual(game["label"], label)
                self.assertEqual(game["platforms"][0]["label"], label)
        data = build.read_json(build.ROOT / "docs/compatibility.json")
        mario = next(game for game in data["games"] if game["id"] == "super-mario-64")
        mario["label"] = "playable-with-setting"
        with self.assertRaisesRegex(ValueError, "derived"):
            build.validate_inventory(data)

    def test_playable_outranks_an_ending_on_the_same_platform(self):
        data = summarized("playable")
        ending = dict(copy.deepcopy(data["revisions"][1]["observations"][0]), id="case-end",
                      level="Verified through completion")
        data["revisions"][1]["observations"].append(ending)
        game = data["games"][0]
        game["sources"].append("case-end")
        game["platforms"][0]["sources"].append("case-end")
        game["ending"] = {"state": "reached", "note": "Credits.", "sources": ["case-end"]}
        validated = build.validate_inventory(copy.deepcopy(data))
        self.assertEqual(validated["games"][0]["label"], "playable")
        self.assertIn("1 entry has earned Playable.", build.render_compatibility_summary(validated))
        game["ending"]["sources"] = ["case-after"]
        with self.assertRaisesRegex(ValueError, "must cite case-end for a reached ending"):
            build.validate_inventory(data)

    def test_failed_objectives_do_not_diagnose_startup(self):
        data = build.read_json(build.ROOT / "docs/compatibility.json")
        source = build.render_compatibility(build.validate_inventory(copy.deepcopy(data)))
        # The game started and drew the HUD. The enemy visibility scenario failed.
        label = "Linux · Reached boot · Scenario failed"
        key = "blob-enemy-visibility-8m"
        self.assertIn(f'<a href="#observation-{key}" aria-label="{label} · {key}">{label}', source)
        known = {item["id"]: item for revision in data["revisions"] for item in revision["observations"]}
        # These reached game code, then failed checksum and visibility checks.
        for identifier in ("juicin-ntsc-initialize", "blob-enemy-visibility-8m"):
            with self.subTest(identifier=identifier):
                platform = {"name": "Linux", "sources": [identifier]}
                self.assertEqual(build.derive_platform_label({}, platform, known), "early-test")
        for outcome in ("failed", "harness error", "timed out", "skipped"):
            with self.subTest(outcome=outcome):
                data = summarized(platforms=[{"name": "Linux", "note": "Test.", "sources": ["case-before"]}])
                data["revisions"][0]["observations"][0].update(level="Boots", outcome=outcome)
                self.assertEqual(build.validate_inventory(data)["games"][0]["label"], "early-test")
        data = summarized("known-problem")
        data["revisions"][0]["observations"][0]["outcome"] = "skipped"
        with self.assertRaisesRegex(ValueError, "without citing a failed observation"):
            build.validate_inventory(data)

    def test_a_problem_flag_must_be_newer_than_a_good_result(self):
        data = summarized("playable")
        pal = data["revisions"][1]["observations"]
        pal[0]["tested_at"] = "2026-12-10"
        pal.append(dict(observation("case-failure"), platform="Linux", tested_at="2026-12-01"))
        platform = data["games"][0]["platforms"][0]
        platform.update(problem=True, sources=["case-failure", "case-after"])
        with self.assertRaisesRegex(ValueError, "judge it again"):
            build.validate_inventory(copy.deepcopy(data))
        for failure, good, result in (
                ("2026-12-12", "2026-12-10", "known-problem"),
                ("2026-12-10T09:00:00Z", "2026-12-10T17:00:00Z", "judge it again"),
                ("2026-12-10 09:00:00Z", "2026-12-10t17:00:00+00:00", "judge it again"),
                ("2026-12-10", "2026-12-10T17:00:00Z", "known-problem"),
                (None, "2026-12-10", "judge it again"),
                ("2026-12-12", None, "needs tested_at")):
            case = copy.deepcopy(data)
            case["revisions"][1]["observations"][1]["tested_at"] = failure
            case["revisions"][1]["observations"][0]["tested_at"] = good
            with self.subTest(failure=failure, good=good):
                if result == "known-problem":
                    self.assertEqual(build.validate_inventory(case)["games"][0]["label"], result)
                else:
                    with self.assertRaisesRegex(ValueError, result):
                        build.validate_inventory(case)

    def test_platform_notes_cover_a_single_distinct_edition(self):
        data = summarized("playable")
        platforms = data["games"][0]["platforms"]
        platforms.append({"name": "Linux", "note": "NTSC only.", "problem": True, "sources": ["case-before"]})
        data["revisions"][0]["observations"][0].update(platform="Linux", tested_at="2026-12-15")
        game = build.validate_inventory(copy.deepcopy(data))["games"][0]
        self.assertEqual([p["label"] for p in game["platforms"]], ["playable", "known-problem"])
        self.assertEqual(game["label"], "playable")
        platforms[1]["sources"].append("case-after")
        with self.assertRaisesRegex(ValueError, "split .* by edition"):
            build.validate_inventory(copy.deepcopy(data))
        platforms[1]["sources"] = ["case-after"]
        with self.assertRaisesRegex(ValueError, "twice for the same edition"):
            build.validate_inventory(data)

    def test_wrong_platform_cannot_supply_a_problem(self):
        data = summarized("known-problem")
        data["revisions"][0]["observations"][0]["platform"] = "Windows"
        with self.assertRaisesRegex(ValueError, "case-before .*'Linux'"):
            build.validate_inventory(data)

    def test_legacy_evidence_maps_to_only_one_setup(self):
        data = summarized("playable")
        data["revisions"][1]["observations"].append(dict(observation("legacy"), compared_with="case-after"))
        platforms = data["games"][0]["platforms"]
        platforms.append({"name": "Windows", "note": "Title only.", "sources": ["legacy"]})
        for _ in range(2):
            self.assertEqual(build.validate_inventory(copy.deepcopy(data))["games"][0]["label"], "playable")
            platforms.reverse()
        platforms[0]["sources"].append("legacy")
        with self.assertRaisesRegex(ValueError, "cannot use legacy"):
            build.validate_inventory(data)

    def test_a_failed_recheck_needs_review_even_when_uncited(self):
        data = summarized("playable")
        game = data["games"][0]
        pal = data["revisions"][1]["observations"]
        pal[0]["tested_at"] = "2026-12-10"
        failed = dict(observation("failed-recheck"), tested_at="2026-12-11", adapter="Qt", platform="Linux")
        pal.append(failed)
        with self.assertRaisesRegex(ValueError, "failed-recheck conflicts with case-after"):
            build.validate_inventory(copy.deepcopy(data))
        failed["scenario"] = "Different objective."
        build.validate_inventory(copy.deepcopy(data))
        failed["compared_with"] = "case-after"
        with self.assertRaisesRegex(ValueError, "failed-recheck conflicts with case-after"):
            build.validate_inventory(copy.deepcopy(data))
        failed["platform"] = "Windows"
        build.validate_inventory(copy.deepcopy(data))
        failed["platform"] = "Linux"
        game["platforms"][0]["sources"].append("failed-recheck")
        with self.assertRaisesRegex(ValueError, "failed-recheck conflicts with case-after"):
            build.validate_inventory(copy.deepcopy(data))
        game["before_you_start"].append({"kind": "caution", "title": "Different mode",
                                        "body": "Avoid the second mode.", "sources": ["case-after", "failed-recheck"]})
        platform = build.validate_inventory(data)["games"][0]["platforms"][0]
        self.assertEqual(platform["label"], "playable")
        self.assertEqual(build.platform_evidence(platform, {item["id"]: item for item in pal}), [pal[0]])

    def test_matched_timeout_requires_review_on_the_original_setup(self):
        data = summarized("playable")
        game = data["games"][0]
        runs = data["revisions"][1]["observations"]
        runs[0].update(tested_at="2026-12-10", rdram_mib=4)
        runs.append(dict(runs[0], id="timeout", tested_at="2026-12-11", outcome="timed out", compared_with="case-after"))
        with self.assertRaisesRegex(ValueError, "timeout conflicts with case-after"):
            build.validate_inventory(copy.deepcopy(data))
        runs.append(dict(runs[0], id="retry", tested_at="2026-12-12"))
        for claim in (game, game["players"], game["saving"], game["platforms"][0]):
            claim["sources"].append("retry")
        build.validate_inventory(copy.deepcopy(data))
        for field, value in (("host", "Other host"), ("rdram_mib", 8), ("cpu", "Other engine")):
            with self.subTest(field=field):
                runs[2][field] = value
                with self.assertRaisesRegex(ValueError, "timeout conflicts with case-after"):
                    build.validate_inventory(copy.deepcopy(data))
                runs[2][field] = runs[0][field]

    def test_problem_date_and_build_are_separate_from_dated_recheck(self):
        data = summarized("known-problem")
        items = data["revisions"][0]["observations"]
        items[0].pop("tested_at", None)
        items.append(dict(observation("recheck", "passed"), tested_at="2026-12-14", build="c" * 40))
        data["games"][0]["platforms"][0]["sources"].append("recheck")
        source = build.render_compatibility(build.validate_inventory(data))
        self.assertIn("Problem date unknown · Build bbbbbbbb · Last check", source)
        self.assertIn("14 Dec 2026</time> · Build cccccccc", source)

    def test_a_survey_cannot_support_player_claims(self):
        for label in ("playable", "played-to-end"):
            with self.subTest(label=label):
                data = json.loads(json.dumps(summarized(label)).replace("case-after", "survey-only"))
                with self.assertRaisesRegex(ValueError, "survey"):
                    build.validate_inventory(data)
        for field in ("players", "saving", "platforms"):
            with self.subTest(field=field):
                data = summarized()
                data["revisions"][1]["observations"].append(dict(observation("survey-test", "passed"), level="Boots"))
                claim = data["games"][0][field]
                (claim[0] if field == "platforms" else claim)["sources"] = ["survey-test"]
                with self.assertRaises(ValueError):
                    build.validate_inventory(data)

    def test_later_workaround_does_not_resolve_a_failed_default_recheck(self):
        data = summarized("playable")
        game = data["games"][0]
        pal = data["revisions"][1]["observations"]
        pal[0]["tested_at"] = "2026-12-10"
        pal.append(dict(pal[0], id="retry", tested_at="2026-12-11", outcome="failed"))
        pal.append(dict(pal[0], id="workaround", tested_at="2026-12-12", default_settings=False))
        for part in (game, game["players"], game["saving"], game["platforms"][0]):
            part["sources"].append("workaround")
        game["before_you_start"] = [{"kind": "setting", "title": "Use 8 MiB", "body": "Require more memory.",
                                     "sources": ["workaround"]}]
        with self.assertRaisesRegex(ValueError, "retry conflicts with case-after"):
            build.validate_inventory(copy.deepcopy(data))
        pal[2]["default_settings"] = True
        self.assertEqual(build.validate_inventory(data)["games"][0]["label"], "playable")

    def test_a_good_result_needs_the_summary_to_cite_it(self):
        data = summarized("playable")
        data["games"][0]["sources"] = ["case-before"]
        with self.assertRaisesRegex(ValueError, "must cite case-after in its summary sources"):
            build.validate_inventory(data)
        data = summarized("playable")
        data["games"][0]["saving"]["sources"] = ["case-before", "case-after"]
        data["games"][0]["saving"]["state"] = "not-checked"
        with self.assertRaisesRegex(ValueError, "must cite case-after for a working save"):
            build.validate_inventory(data)

    def test_a_game_with_nothing_to_save_can_be_playable(self):
        data = summarized("playable")
        data["games"][0]["saving"]["state"] = "not-applicable"
        for revision in data["revisions"]:
            with self.assertRaisesRegex(ValueError, "an edition with a save_board"):
                build.validate_inventory(copy.deepcopy(data))
            revision["save_board"] = None
        self.assertEqual(build.validate_inventory(copy.deepcopy(data))["games"][0]["label"], "playable")
        data["games"][0]["saving"]["sources"] = ["case-before"]
        with self.assertRaisesRegex(ValueError, "must cite case-after for a working save, or for nothing to save"):
            build.validate_inventory(data)

    def test_headline_prefers_a_good_result_then_a_problem(self):
        pick = lambda *labels: build.best_label(labels)
        self.assertEqual(pick("known-problem", "playable-with-setting"), "playable-with-setting")
        self.assertEqual(pick("played-to-end", "playable"), "playable")
        self.assertEqual(pick("early-test", "known-problem"), "known-problem")
        self.assertEqual(pick("early-test"), "early-test")

    def test_a_qualifying_record_cannot_be_left_unshown(self):
        data = summarized("playable")
        data["games"][0]["platforms"][0]["sources"] = ["case-before"]
        with self.assertRaisesRegex(ValueError, "must list case-after"):
            build.validate_inventory(data)
        data = summarized("playable")
        data["games"][0]["players"]["sources"] = ["case-before"]
        with self.assertRaisesRegex(ValueError, "must cite case-after"):
            build.validate_inventory(data)

    def test_completion_badge_needs_evidence_even_under_early_test(self):
        data = summarized("early-test")
        data["games"][0]["ending"]["state"] = "reached"
        with self.assertRaisesRegex(ValueError, "verified completion"):
            build.validate_inventory(data)

    def test_unrelated_survey_does_not_refresh_a_summary(self):
        data = summarized()
        items = data["revisions"][1]["observations"]
        items[0]["tested_at"] = "2026-12-14"
        items.append(dict(observation("survey-newer"), tested_at="2026-12-16"))
        self.assertEqual(build.player_entries(build.validate_inventory(data))[0]["last_checked"].isoformat(), "2026-12-14")

    def test_header_aliases_and_unicode(self):
        self.assertEqual(build.fold("日本語"), "日本語")
        for header, title in build.SEARCH_ALIASES.items():
            data = inventory()
            data["revisions"][0]["title"] = header
            self.assertIn(build.fold(title), build.search_text(build.player_entries(data)[0]))
            with self.assertRaisesRegex(ValueError, "recorded result"):
                build.validate_not_tried({"version": 1, "titles": [{"title": title}]}, data)

    def test_qualification_needs_a_matching_record(self):
        data = summarized("playable")
        del data["revisions"][1]["observations"][0]["platform"]
        with self.assertRaisesRegex(ValueError, "needs a platform"):
            build.validate_inventory(data)
        expected = {
            "platform": (dict(platform="Windows"), "cannot use case-after as evidence for platform 'Linux'"),
            "level": (dict(level="Boots"), "early-test"),
            "outcome": (dict(outcome="failed"), "early-test"),
            "defaults": (dict(default_settings=False), "must cite case-after for the setting"),
            "evidence": (dict(evidence=[]), "early-test"),
            "adapter": (dict(adapter="headless rdp"), "early-test"),
            "defaults unknown": ({}, "must say whether it used default_settings"),
        }
        for name, (change, result) in expected.items():
            data = summarized("playable")
            data["revisions"][1]["observations"][0].update(change)
            if name == "outcome":
                data["games"][0]["saving"]["state"] = "not-checked"
            if name == "defaults unknown":
                del data["revisions"][1]["observations"][0]["default_settings"]
            with self.subTest(change=name):
                if result in build.LABELS:
                    self.assertEqual(build.validate_inventory(data)["games"][0]["label"], result)
                else:
                    with self.assertRaisesRegex(ValueError, re.escape(result)):
                        build.validate_inventory(data)
        data = summarized("playable-with-setting")
        data["games"][0]["before_you_start"][0]["sources"] = ["case-before"]
        with self.assertRaisesRegex(ValueError, "must cite case-after for the setting"):
            build.validate_inventory(data)

    def test_survey_failure_is_not_a_diagnosis(self):
        data = inventory()
        data["revisions"][0].update(title="MARIOKART64", observations=[dict(observation("survey-example"), level=None)])
        entry, = build.player_entries(build.validate_inventory(data))
        self.assertEqual(entry["label"], "early-test")
        self.assertEqual(entry["sources"], ["survey-example"])
        self.assertIn("automated", entry["summary"])
        with self.assertRaisesRegex(ValueError, "recorded result"):
            build.validate_not_tried({"version": 1, "titles": [{"title": "Mario Kart 64"}]}, data)

    def test_editions_group_into_one_game_with_every_observation(self):
        data = build.validate_inventory(summarized())
        source = build.render_compatibility(data)
        elements = Elements(source).elements
        games = classes(elements, "game")
        self.assertEqual([attrs["id"] for attrs in games], ["game-authored-fixture"])
        self.assertIn("Homebrew · 2 editions", source)
        self.assertIn("NTSC, v1.0", source)
        self.assertIn("PAL, v1.0", source)
        self.assertEqual(len(classes(elements, "observation")), 2)
        self.assertIn("1 of 4 players checked", source)
        self.assertIn("Saves with a setting", source)
        self.assertIn("Turn it on", source)

    def test_history_lists_dated_checks_newest_first_and_names_changes(self):
        data = summarized()
        first, = data["revisions"][0]["observations"]
        first.update(tested_at="2026-12-01", scenario="First <try>.")
        pal = data["revisions"][1]["observations"]
        pal[0].update(tested_at="2026-12-09T10:00:00Z", scenario="Other edition.", compared_with="case-before")
        pal.append(dict(observation("case-rerun", "failed"), tested_at="2026-12-09T18:00:00Z",
                        scenario="Same scenario.", compared_with="case-after"))
        pal.append(dict(observation("case-same", "timed out on PAL"), tested_at="2026-12-09", scenario="Same scenario.",
                        compared_with="case-rerun"))
        pal.append(dict(observation("case-undated"), scenario="Undated."))
        source = build.render_compatibility(build.validate_inventory(copy.deepcopy(data)))
        history = source[source.index('<div class="game-part game-history">'):]
        history = history[:history.index("</div>")]
        order = [history.index(f'<span class="record-id">{name}</span>')
                 for name in ("case-rerun", "case-after", "case-same", "case-before")]
        self.assertEqual(order, sorted(order))
        self.assertLess(history.index("9 Dec 2026"), history.index("1 Dec 2026"))
        self.assertIn("First &lt;try&gt;.", history)
        self.assertIn("Timed out on PAL", history)
        self.assertIn('data-tone="warn">Compared with <a href="#observation-case-after">case-after</a>, which worked.', history)
        # Not compared: NTSC to PAL crosses editions; timed out is neither passed nor failed.
        self.assertEqual(history.count("Compared with"), 1)
        pal[1]["outcome"], pal[0]["outcome"] = "passed", "failed"
        pal[0]["compared_with"] = None
        pal[1]["compared_with"] = "case-after"
        data["games"][0]["saving"]["state"] = "not-checked"
        source = build.render_compatibility(build.validate_inventory(data))
        self.assertIn('data-tone="good">Compared with <a href="#observation-case-after">case-after</a>, which failed.', source)
        self.assertNotIn("Undated.", history)
        self.assertIn("1 check has no recorded date.", history)

    def test_history_is_left_out_without_dated_checks(self):
        source = build.render_compatibility(build.validate_inventory(summarized()))
        self.assertNotIn("game-history", source)

    def test_differing_platform_results_sit_beside_the_headline(self):
        platforms = [
            {"name": "Linux", "problem": True, "note": "Lost scores.", "sources": ["case-before"]},
            {"name": "libretro", "note": "Kept scores.", "sources": ["case-after"]},
        ]
        source = build.render_compatibility(build.validate_inventory(summarized("known-problem", platforms)))
        self.assertIn("<strong>Known problem</strong> on Linux", source)
        self.assertIn("Early test only on libretro", source)

    def test_filtered_answers_keep_title_terms_but_never_cross_editions(self):
        data = summarized(platforms=[
            {"name": "Linux", "problem": True, "note": "Lost scores.", "sources": ["case-before"]},
            {"name": "Windows", "note": "Kept scores.", "sources": ["case-after"]},
        ])
        first, second = data["revisions"]
        first.update(edition="Alpha", title="First")
        second.update(edition="Beta", title="Second")
        header = build.render_compatibility(build.validate_inventory(data)).split("</summary>")[0]
        linux, windows = classes(Elements(header).elements, "platform-result")
        for result, platform, edition, other, label in (
            (linux, "Linux", "alpha", "beta", "known-problem"),
            (windows, "Windows", "beta", "alpha", "early-test"),
        ):
            self.assertIn("authored fixture", result["data-search"])
            self.assertIn(edition, result["data-search"])
            self.assertNotIn(other, result["data-search"])
            self.assertEqual(result["data-platform"], platform)
            self.assertEqual(result["data-label"], label)
        self.assertNotEqual(linux["data-revision"], windows["data-revision"])

    def test_matching_setting_and_date_are_rendered_with_their_own_result(self):
        data = summarized("playable-with-setting")
        data["revisions"][1]["observations"][0].update(tested_at="2026-12-10")
        data["revisions"][0]["observations"][0].update(tested_at="2026-12-11")
        data["games"][0]["platforms"].append(
            {"name": "Windows", "problem": True, "note": "Blocked.", "sources": ["case-before"]})
        source = build.render_compatibility(build.validate_inventory(data))
        header = source.split("</summary>")[0]
        windows, linux = header.split('class="platform-result"')[1:]
        self.assertIn("11 Dec 2026", windows)
        self.assertNotIn("8 MiB", windows)
        self.assertIn("10 Dec 2026", linux)
        self.assertNotIn("11 Dec 2026", linux)
        self.assertIn("Select 8 MiB.", linux)
        self.assertIn("Build " + TESTED[:8], linux)

    def test_promotion_preserves_links_and_rejects_ambiguous_aliases(self):
        data = summarized()
        raw = copy.deepcopy(data["revisions"])
        for revision in raw:
            del revision["game"], revision["edition"]
        old = {entry["anchor"] for entry in build.player_entries({"revisions": raw})}
        source = build.render_compatibility(build.validate_inventory(data))
        ids = [item["id"] for item in classes(Elements(source).elements, "record-revision")]
        self.assertCountEqual(ids, old)
        raw[0].update(sha256="a" * 64)
        raw[1].update(sha256="a" * 8 + "b" * 56, region=raw[0]["region"])
        with self.assertRaisesRegex(ValueError, "ambiguous revision link"):
            build.player_entries({"revisions": raw})

    def test_mixed_survey_results_and_twin_names(self):
        data = inventory()
        first = data["revisions"][0]
        first.update(sha256="a" * 64, observations=[dict(observation("survey-a", "passed"), level="Boots"),
                                                    observation("survey-b")])
        data["revisions"].append(dict(first, sha256="b" * 64, observations=[observation("survey-c")]))
        source = build.render_compatibility(build.validate_inventory(data))
        self.assertIn("Mixed automated results", source)
        self.assertNotIn("game-answers", source)
        names = [item["aria-label"] for item in classes(Elements(source).elements, "game-row")]
        self.assertEqual(len(set(names)), 2)
        self.assertTrue(all("NTSC" in name and "image" in name for name in names))

    def test_invalid_summaries_refuse_publication(self):
        changes = {
            "foreign source": lambda data: data["games"][0]["saving"].update(sources=["elsewhere"]),
            "missing source": lambda data: data["games"][0].update(sources=[]),
            "authored label": lambda data: data["games"][0].update(label="early-test"),
            "authored platform label": lambda data: data["games"][0]["platforms"][0].update(label="early-test"),
            "problem without a failure": lambda data: data["games"][0]["platforms"][0].update(problem=True),
            "unknown game": lambda data: data["revisions"][0].update(game="nothing"),
            "edition without game": lambda data: (data["revisions"][1].pop("game"), None),
            "problem flag not true": lambda data: data["games"][0]["platforms"][0].update(problem=False),
            "too many players": lambda data: data["games"][0]["players"].update(checked=5),
            "game without players": lambda data: data["games"][0].pop("players"),
            "saving from a failed check": lambda data: data["games"][0]["saving"].update(sources=["case-before"]),
            "saving setting not listed": lambda data: data["games"][0].update(before_you_start=[]),
            "reserved game id": lambda data: [data["games"][0].update(id="record-1")]
                                             + [revision.update(game="record-1") for revision in data["revisions"][:2]],
            "default settings as text": lambda data: data["revisions"][1]["observations"][0].update(default_settings="yes"),
        }
        for name, change in changes.items():
            with self.subTest(change=name):
                data = summarized()
                data["revisions"].append(dict(copy.deepcopy(inventory()["revisions"][0]), title="Elsewhere",
                                              observations=[observation("elsewhere", "passed")]))
                build.validate_inventory(copy.deepcopy(data))
                change(data)
                with self.assertRaises(ValueError):
                    build.validate_inventory(data)

    def test_unsummarized_anchors_survive_a_new_check_of_another_dump(self):
        data = inventory()
        data["revisions"][0]["sha256"] = "a" * 64
        twin = copy.deepcopy(data["revisions"][0])
        twin["sha256"] = "b" * 64
        twin["observations"] = [dict(observation("twin"), tested_at="2026-12-01")]
        data["revisions"].append(twin)
        anchors = lambda: {entry["revisions"][0]["sha256"]: entry["anchor"] for entry in build.player_entries(data)}
        before = anchors()
        self.assertEqual(len(set(before.values())), 2)
        data["revisions"][0]["observations"][0]["tested_at"] = "2026-12-10"
        self.assertEqual(anchors(), before)

    def test_untried_titles_read_as_unknown_never_broken(self):
        data = build.validate_inventory(summarized())
        untried = build.validate_not_tried({"version": 1, "titles": [{"title": "Mario Kart 64", "players": 4}]}, data)
        source = build.render_compatibility(data, untried)
        row = source[source.index('id="game-mario-kart-64"'):]
        row = row[:row.index("</li>")]
        self.assertIn("Not tried yet", row)
        self.assertIn("Unknown, not broken.", row)
        self.assertIn("0 of 4 players checked", row)
        for broken in ("Known problem", "Doesn’t start", "failed"):
            self.assertNotIn(broken, row)
        self.assertIn("1 well-known game has not been tried.", build.render_compatibility_summary(data, untried))
        for title in ("Authored Fixture", "authored fixture"):
            with self.subTest(title=title), self.assertRaises(ValueError):
                build.validate_not_tried({"version": 1, "titles": [{"title": title}]}, data)
        build.validate_not_tried(build.read_json(build.ROOT / "site/not-tried.json"),
                                 build.validate_inventory(build.read_json(build.ROOT / "docs/compatibility.json")))

    def test_search_without_a_match_says_unknown_not_broken(self):
        template = (build.ROOT / "site/index.html").read_text(encoding="utf-8")
        empty = template[template.index('id="filter-empty"'):template.index("</div>", template.index('id="filter-empty"'))]
        self.assertIn("unknown, not broken", empty)
        script = (build.ROOT / "site/app.js").read_text(encoding="utf-8")
        self.assertIn("unknown, not broken", script)


class Releases(unittest.TestCase):
    def player_release(self):
        data = release("v0.1.0-preview.9", preview=True, packages=False)
        assets = (
            ("Pinch64-0.1.0-preview.9-Windows-x64.zip", "Pinch64 package: Windows x64 player"),
            ("Pinch64-0.1.0-preview.9-Linux-x64.AppImage", "Pinch64 package: Linux x64 AppImage"),
            ("Pinch64-0.1.0-preview.9-Linux-x64.tar.gz", "Pinch64 package: Linux x64 archive"),
            ("Pinch64-RetroArch-core-0.1.0-preview.9-Windows-x64.zip", "Pinch64 package: Windows x64 libretro core"),
            ("Pinch64-RetroArch-core-0.1.0-preview.9-Linux-x64.zip", "Pinch64 package: Linux x64 libretro core"),
            ("Pinch64-0.1.0-preview.9-source.tar.gz", None),
            ("Pinch64-0.1.0-preview.9-AppImage-runtime-source.tar.gz", "AppImage runtime sources"),
            ("Pinch64-0.1.0-preview.9-debug-symbols.zip", "Libretro core debugging symbols"),
            ("SHA256SUMS", None),
        )
        data["assets"] = [{"name": name, "label": label, "state": "uploaded", "size": 1234,
                           "browser_download_url": f'{build.REPO}/releases/download/{data["tag_name"]}/{name}'}
                          for name, label in assets]
        return data

    def test_approved_players_lead_and_linux_archive_and_cores_stay_visible(self):
        data = self.player_release()
        _, source = build.render_downloads(build.public_releases([data]))
        anchors = [attrs for tag, attrs in Elements(source).elements if tag == "a"]
        primary = [item["href"] for item in anchors if item.get("class") == "button"]
        secondary = [item["href"] for item in anchors if item.get("class") == "button secondary"]
        self.assertEqual(primary, [item["browser_download_url"] for item in data["assets"][:2]])
        self.assertEqual(secondary, [item["browser_download_url"] for item in data["assets"][2:5]])
        self.assertLess(source.index("Standalone player"), source.index("Windows x64 player"))
        self.assertLess(source.index("Linux x64 AppImage"), source.index("Without FUSE: extract the archive"))
        self.assertLess(source.index("Linux x64 archive"), source.index("RetroArch and other libretro frontends"))
        self.assertIn("File details", source)
        self.assertIn("source archives and checksums", source)
        self.assertIn("double-click <code>pinch64.exe</code>", source)
        self.assertIn("Allow the file to run as a program", source)
        self.assertIn("run <code>./bin/pinch64</code> there", source)
        self.assertIn(f'{build.REPO}/blob/{data["tag_name"]}/tools/package/PLAYER.md', [item["href"] for item in anchors])
        for asset in data["assets"][5:]:
            self.assertNotIn(asset["name"], source)

    def test_new_release_names_do_not_replace_explicit_package_approval(self):
        data = self.player_release()
        for asset in data["assets"]:
            asset["label"] = None
        action, source = build.render_downloads(build.public_releases([data]))
        self.assertEqual(action, "Build from source")
        self.assertIn("No application downloads are listed", source)
        self.assertNotIn("/releases/download/", source)

    def test_source_symbols_and_checksums_cannot_be_mislabelled_as_applications(self):
        data = self.player_release()
        data["assets"] = data["assets"][5:]
        for name in ("type2-runtime-fedfad51acc2.tar.gz", "fuse-3.15.0.tar.xz", "squashfuse-0.5.2.tar.gz",
                     "zstd-1.5.7.tar.gz", "musl-1.2.5.tar.gz", "alpine-musl-1.2.5-r12.tar.gz"):
            data["assets"].append({"name": name, "size": 1234, "state": "uploaded",
                                   "browser_download_url": f'{build.REPO}/releases/download/{data["tag_name"]}/{name}'})
        for asset in data["assets"]:
            asset["label"] = "Pinch64 package: Windows x64 player"
        action, source = build.render_downloads(build.public_releases([data]))
        self.assertEqual(action, "Build from source")
        self.assertNotIn("/releases/download/", source)

    def test_missing_platform_is_explained_without_borrowing_an_older_package(self):
        older = self.player_release()
        newer = release("v0.1.0-preview.10", preview=True, published="2026-12-15T12:00:00Z")
        newer["assets"] = [{"name": "Pinch64-0.1.0-preview.10-Windows-x64.zip",
                             "label": "Pinch64 package: Windows x64 player", "state": "uploaded", "size": 1234,
                             "browser_download_url": f"{build.REPO}/releases/download/v0.1.0-preview.10/Pinch64-0.1.0-preview.10-Windows-x64.zip"}]
        _, source = build.render_downloads(build.public_releases([older, newer]))
        self.assertIn("No Linux player package is listed for this release", source)
        self.assertNotIn("/releases/download/v0.1.0-preview.9/", source)
        self.assertNotIn("FUSE", source)
        self.assertEqual(source.count("/releases/download/"), 1)

    def test_cores_alone_get_no_player_guide_or_start_hint(self):
        data = self.player_release()
        data["assets"] = data["assets"][3:5]
        _, source = build.render_downloads(build.public_releases([data]))
        self.assertEqual(source.count("/releases/download/"), 2)
        for text in ("PLAYER.md", "pinch64.exe", "FUSE"):
            self.assertNotIn(text, source)

    def test_linux_archive_only_is_available_without_claiming_an_appimage(self):
        data = self.player_release()
        data["assets"] = [data["assets"][2]]
        _, source = build.render_downloads(build.public_releases([data]))
        self.assertIn("No Windows player package is listed for this release", source)
        self.assertIn("No Linux AppImage is listed for this release", source)
        self.assertIn("Without FUSE: extract the archive", source)
        self.assertIn("/tools/package/PLAYER.md", source)
        self.assertNotIn("pinch64.exe", source)
        self.assertIn(data["assets"][0]["browser_download_url"], source)
        self.assertFalse(any(attrs.get("class") == "button" for tag, attrs in Elements(source).elements if tag == "a"))

    def test_old_approved_names_and_other_formats_remain_accessible(self):
        data = release()
        for name, label in (("pinch64-player-123456abcdef-x86_64-pc-windows-msvc.zip", "Windows x86-64"),
                            ("pinch64-libretro-123456abcdef-x86_64-unknown-linux-gnu.zip", "Linux x86-64"),
                            ("pinch64-linux.rpm", "Linux RPM")):
            data["assets"].append({"name": name, "label": "Pinch64 package: " + label,
                                   "size": 1234, "state": "uploaded",
                                   "browser_download_url": f"{build.REPO}/releases/download/v0.1.0/{name}"})
        _, source = build.render_downloads(build.public_releases([data]))
        self.assertIn("Standalone player", source)
        self.assertIn("RetroArch and other libretro frontends", source)
        self.assertIn("Other approved packages", source)
        for asset in data["assets"]:
            self.assertIn(asset["browser_download_url"], source)
        self.assertEqual(source.count("/releases/download/"), 4)

    def test_no_releases_is_an_honest_source_build_route(self):
        action, source = build.render_downloads(build.public_releases([]))
        self.assertEqual(action, "Build from source")
        self.assertIn("No public releases", source)
        self.assertIn("tools/package/README.md#build-the-desktop-player", source)
        self.assertNotIn("/releases/latest", source)
        self.assertFalse(any("/releases/download/" in attrs.get("href", "") for tag, attrs in Elements(source).elements))

    def test_preview_is_separate_and_drafts_and_unmarked_assets_stay_private(self):
        draft = {"draft": True, "name": "Unannounced release", "private": "not-for-publication"}
        preview = release("v0.2-preview", True, "2026-12-14T12:00:00Z")
        preview["assets"].append({"name": "pinch64-source.zip", "label": None})
        preview["assets"].append({"name": "symbols.zip", "label": "Debug symbols"})
        values = build.public_releases([draft, release(), preview])
        action, source = build.render_downloads(values)
        self.assertEqual(action, "View downloads")
        self.assertIn("<h3>Stable</h3>", source)
        self.assertIn("<h3>Preview</h3>", source)
        self.assertLess(source.index("<h3>Stable</h3>"), source.index("<h3>Preview</h3>"))
        self.assertIn("v0.2-preview", source)
        self.assertIn("v0.1.0", source)
        for secret in ("Unannounced", "not-for-publication", "pinch64-source.zip", "symbols.zip"):
            self.assertNotIn(secret, source + json.dumps(values))

    def test_publication_date_selects_release_and_keeps_older_package_explicit(self):
        previous = release("v1", published="2026-12-12T12:00:00Z")
        newer = release("v2", published="2026-12-13T12:00:00Z", packages=False)
        previous["created_at"] = "2026-12-14T12:00:00Z"
        _, source = build.render_downloads(build.public_releases([newer, previous]))
        self.assertLess(source.index("Newer release"), source.index("/releases/download/"))
        self.assertIn("These downloads belong to v1", source)
        self.assertIn("/releases/download/v1/pinch64-linux.tar.gz", source)
        self.assertNotIn("/releases/download/v2/", source)
        self.assertIn("/blob/v1/tools/package/PLAYER.md", source)
        self.assertNotIn("/blob/v2/", source)

    def test_a_newer_sources_release_does_not_hide_or_warn_about_packages(self):
        preview = release("v0.1.0-preview.4", True, "2026-12-13T12:00:00Z")
        sources = release("qt-sources-6.12.1", True, "2026-12-14T12:00:00Z", packages=False)
        _, source = build.render_downloads(build.public_releases([sources, preview]))
        self.assertNotIn("Newer release", source)
        self.assertNotIn("qt-sources", source)
        self.assertIn("/releases/download/v0.1.0-preview.4/", source)

    def test_withdrawing_an_asset_only_exposes_still_approved_packages(self):
        previous = release("v1")
        latest = release("v2", published="2026-12-14T12:00:00Z")
        for exposed in ("v2", "v1", None):
            action, source = build.render_downloads(build.public_releases([previous, latest]))
            if exposed is None:
                self.assertEqual(action, "Build from source")
                self.assertNotIn("/releases/download/", source)
                self.assertNotIn("download-channel", source)
            else:
                self.assertIn(f"/releases/download/{exposed}/", source)
                self.assertEqual(source.count("/releases/download/"), 1)
                (latest if exposed == "v2" else previous)["assets"][0]["label"] = None

    def test_empty_or_unfinished_package_is_not_downloadable(self):
        for field, value in (("size", 0), ("state", "starter")):
            with self.subTest(field=field):
                data = release()
                data["assets"][0][field] = value
                action, source = build.render_downloads(build.public_releases([data]))
                self.assertEqual(action, "Build from source")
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
                _, source = build.render_downloads(build.public_releases([data]))
                links = {attrs.get("href") for tag, attrs in Elements(source).elements if tag == "a"}
                self.assertIn(f"{build.REPO}/blob/main/tools/package/README.md#build-the-desktop-player", links)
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
        _, source = build.render_downloads(build.public_releases([safe]))
        self.assertFalse(any(tag == "img" for tag, attrs in Elements(source).elements))


class Publication(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name) / "checkout"
        (self.root / "docs").mkdir(parents=True)
        (self.root / "site").mkdir()
        shutil.copytree(build.ROOT / "site/catalog", self.root / "site/catalog")
        self.inventory_path = self.root / "docs/compatibility.json"
        self.inventory_path.write_text(json.dumps(inventory()), encoding="utf-8")
        self.releases_path = Path(self.temporary.name) / "releases.json"
        self.releases_path.write_text("[]", encoding="utf-8")
        (self.root / "site/not-tried.json").write_text('{"version": 1, "titles": [{"title": "Mario Kart 64", "players": 4}]}', encoding="utf-8")
        (self.root / "site/index.html").write_bytes((build.ROOT / "site/index.html").read_bytes())
        for name in ("catalog.html", "catalog.js"):
            shutil.copyfile(build.ROOT / "site" / name, self.root / "site" / name)
        (self.root / "site/style.css").write_text("body { color: black; }", encoding="utf-8")
        (self.root / "site/app.js").write_text('"use strict";', encoding="utf-8")
        self.output = self.root / "target/public-site"

    def generate(self, output=None):
        return build.build_site(self.root, self.releases_path, SOURCE, output or self.output, WHEN)

    def snapshot(self):
        return {path.name: path.read_bytes() for path in self.output.iterdir()}

    def test_inventory_alone_can_promote_the_first_playable_game(self):
        for label, verdict in (("early-test", "No game has earned Playable yet."),
                               ("playable", "1 entry has earned Playable.")):
            self.inventory_path.write_text(json.dumps(summarized(label)), encoding="utf-8")
            metadata = self.generate()
            source = self.snapshot()["index.html"].decode()
            self.assertNotRegex(source, r"@@[A-Z_]+@@")
            self.assertIn(verdict, source)
            self.assertIn("Showing all 2 entries.", source)  # One reviewed entry plus the untried fixture.
            self.assertIn(f'data-label="{label}"', source)
            self.assertIn('href="#observation-case-after"', source)
            self.assertIn('id="observation-case-after"', source)
            self.assertEqual(metadata["player_entries"], 1)
            self.assertEqual(metadata["observations"], 2)

    def test_package_label_controls_navigation_and_downloads_together(self):
        preview = release("v1-preview", preview=True)
        preview["assets"][0]["label"] = "Pinch64 package: Linux libretro core"
        for records, action in (([], "Build from source"), ([preview], "View preview"),
                                ([preview, release()], "View downloads"), ([release(packages=False)], "Build from source")):
            self.releases_path.write_text(json.dumps(records), encoding="utf-8")
            self.generate()
            source = self.snapshot()["index.html"].decode()
            self.assertIn(f'<a href="#downloads">{action}</a>', source)
            self.assertIn(f'<h2 id="downloads-heading">{action}</h2>', source)
            self.assertEqual(source.count(f'href="{build.REPO}/releases"'), 1)
            self.assertEqual(source.count("tools/package/README.md#build-the-desktop-player"), 1)
            if action == "Build from source":
                self.assertNotIn("/releases/download/", source)
            elif action == "View preview":
                self.assertNotIn("<h3>Stable</h3>", source)
                self.assertIn("Linux libretro core", source)
                self.assertNotIn("desktop player", source)

    def test_asset_digest_is_optional_but_changes_the_release_snapshot(self):
        data = release()
        hashes = set()
        for digest in (None, "sha256:" + "a" * 64, "sha256:" + "b" * 64):
            data["assets"][0]["digest"] = digest
            self.releases_path.write_text(json.dumps([data]), encoding="utf-8")
            hashes.add(self.generate()["release_snapshot_sha256"])
            source = self.snapshot()["index.html"].decode()
            if digest:
                self.assertIn(f"SHA-256 <code>{digest[7:]}</code>", source)
            else:
                self.assertNotIn("SHA-256 <code>", source)
        self.assertEqual(len(hashes), 3)
        previous = self.snapshot()
        data["assets"][0]["digest"] = "sha256:broken"
        self.releases_path.write_text(json.dumps([data]), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "asset.digest"):
            self.generate()
        self.assertEqual(previous, self.snapshot())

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
        template = self.root / "site/index.html"
        valid = template.read_text(encoding="utf-8")
        # Missing required tokens must not mask an extra, unknown token.
        for invalid in ("@@UNKNOWN@@", valid + "@@UNKNOWN@@"):
            template.write_text(invalid, encoding="utf-8")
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
