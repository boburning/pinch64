# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic evidence for manually reviewed modifications."""

import unittest

import build
from test_build import observation, summarized


def modified(kind="hack", label="early-test"):
    data = summarized(label)
    data["games"][0].update(kind=kind, title="Example project")
    for index, revision in enumerate(data["revisions"]):
        revision["observations"][0]["tested_at"] = "2026-12-16"
        revision.update(region="NTSC", revision="1.0", sha256="ab"[index] * 64,
                        image="https://example.org/project/releases/1.0",
                        edition=f"1.0 case {index}", edition_note="Example author. Preparation unverified.")
    return data


class ModifiedGames(unittest.TestCase):
    def test_different_results_stay_with_their_edition(self):
        for kind, title, edition in (("hack", "ROM hack", "1.0 rebuild"),
                                     ("translation", "Fan translation", "2.0"),
                                     ("randomizer", "Randomizer", "1.0 seed B")):
            with self.subTest(kind=kind):
                data = modified(kind, "playable")
                first, second = data["revisions"]
                first["edition"] = "1.0 seed A" if kind == "randomizer" else "1.0"
                second["edition"] = edition
                if kind == "translation":
                    second.update(revision="2.0", image="https://example.org/project/releases/2.0")
                data["games"][0]["platforms"].append(dict(name="Linux", note="Blocked.",
                                                         problem=True, sources=["case-before"]))
                unknown = dict(first, sha256="c" * 64, observations=[observation("unknown")])
                for key in ("game", "edition", "edition_note"):
                    del unknown[key]
                data["revisions"].append(unknown)
                reviewed, other = build.player_entries(build.validate_inventory(data))
                self.assertEqual([(place["revision"]["sha256"], place["label"]) for place in reviewed["platforms"]],
                                 [("b" * 64, "playable"), ("a" * 64, "known-problem")])
                self.assertEqual((other["label"], other["summarized"]), ("early-test", False))
                markup = build.render_entry(reviewed)
                self.assertIn(title, markup)
                self.assertIn(f'href="{second["image"]}"', markup)
                self.assertIn(second["edition_note"], markup)
                self.assertIn("Output SHA-256", markup)
                self.assertIn(f"Playable on Linux · {edition}", markup)
                self.assertIn(f'Known problem on Linux · {first["edition"]}', markup)
                self.assertNotIn("c" * 64, markup)

    def test_require_distinguishable_outputs_and_reviewed_provenance(self):
        for changes in ({"sha256": None}, {"sha256": "b" * 64}, {"sha256": "B" * 64},
                        {"revision": None}, {"image": "Private source"}, {"image": "http://example.org/"},
                        {"edition": "1.0 CASE 1"}, {"edition_note": None}, {"observations": []},
                        {"observations": [observation("survey-unreviewed")]}):
            with self.subTest(changes=changes):
                data = modified()
                data["revisions"][0].update(changes)
                with self.assertRaises(ValueError):
                    build.validate_inventory(data)

    def test_early_failure_does_not_claim_a_player(self):
        data = modified("translation", "known-problem")
        data["revisions"].pop()
        data["revisions"][0]["observations"][0]["level"] = None
        game = data["games"][0]
        game.update(sources=["case-before"], before_you_start=[])
        game["players"].update(checked=0, max=1, note="Startup failed.", sources=["case-before"])
        for field in ("saving", "ending"):
            game[field].update(state="not-checked", sources=["case-before"])
        source = build.render_compatibility(build.validate_inventory(data))
        self.assertIn("Players not checked", source)
        self.assertNotIn("Single player checked", source)
        for invalid in (modified(label="playable"), modified(label="played-to-end"), summarized()):
            invalid["games"][0]["players"]["checked"] = 0
            with self.assertRaisesRegex(ValueError, "players.checked"):
                build.validate_inventory(invalid)
