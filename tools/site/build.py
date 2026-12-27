# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the public site from reviewed records and a fetched release snapshot.

No network calls or third-party Python packages are needed. Publication, including
the decision to retain the last deployment after failure, belongs to the workflow.
"""

import argparse
import hashlib
import html
import json
import os
import re
import runpy
import sys
import tempfile
import unicodedata
from collections import Counter
from datetime import date, datetime, timezone
from pathlib import Path
from urllib.parse import unquote, urlsplit


REPO = "https://github.com/boburning/pinch64"
ROOT = Path(__file__).resolve().parents[2]
PACKAGE_LABEL = "Pinch64 package:"
PRODUCER = "pinch64-public-site/v1"
GENERATED_FILES = {"index.html", "catalog.html", "catalog.js", "style.css", "app.js", "site.json", ".nojekyll", "n64.csv"}
SHA = re.compile(r"[0-9a-f]{40}\Z")
HASH = re.compile(r"[0-9a-f]{64}\Z")
IDENTIFIER = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]*\Z")


def fail(message):
    raise ValueError(message)


def text(value, where, nullable=False):
    if value is None and nullable:
        return value
    if not isinstance(value, str) or not value.strip():
        fail(f"{where} must be a nonempty string" + (" or null" if nullable else ""))
    return value


def record(value, where):
    if not isinstance(value, dict):
        fail(f"{where} must be an object")
    return value


def sequence(value, where):
    if not isinstance(value, list):
        fail(f"{where} must be an array")
    return value


def unique_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            fail(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(path):
    def invalid_constant(value):
        fail(f"invalid JSON constant: {value}")

    with path.open(encoding="utf-8") as stream:
        return json.load(stream, object_pairs_hook=unique_keys, parse_constant=invalid_constant)


def https_url(value, where):
    text(value, where)
    if any(char.isspace() or ord(char) < 32 for char in value) or "\\" in value:
        fail(f"{where} must be an HTTPS URL without whitespace or backslashes")
    parts = urlsplit(value)
    if parts.scheme != "https" or not parts.hostname or parts.username or parts.password:
        fail(f"{where} must be an HTTPS URL without credentials")
    return value


def release_url(value, tail, where):
    https_url(value, where)
    parts = urlsplit(value)
    decoded = unquote(parts.path)
    if (
        parts.netloc != "github.com"
        or parts.query
        or parts.fragment
        or decoded != f"/boburning/pinch64/releases/{tail}"
        or any(part in (".", "..") for part in decoded.split("/"))
        or "\\" in decoded
        or any(ord(char) < 32 for char in decoded)
    ):
        fail(f"{where} must identify this repository's release or asset")
    return value


def timestamp(value, where):
    text(value, where)
    try:
        parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError:
        fail(f"{where} must be an ISO timestamp with a timezone")
    if parsed.tzinfo is None:
        fail(f"{where} must include a timezone")
    return parsed.astimezone(timezone.utc)


DATE_ONLY = re.compile(r"\d{4}-\d{2}-\d{2}")


def test_date(value, where):
    if value is None:
        return
    text(value, where)
    if DATE_ONLY.fullmatch(value):
        date.fromisoformat(value)
    else:
        timestamp(value, where)


# Player-facing labels, in the order the page presents them. A finished game
# that is also Playable shows as Playable, so Played to the end follows it. Each label is a
# promise to a player; docs/TESTING.md defines what Playable takes.
LABELS = {
    "playable": ("Playable", "A full session on default settings ran at full speed with sound, and any saved progress was still there after closing and reopening Pinch64.", "check", "good"),
    "playable-with-setting": ("Playable with a setting", "Like Playable, once you change the setting listed under Before you start.", "sliders", "tune"),
    "played-to-end": ("Played to the end", "Someone finished the game in Pinch64 on the platform shown.", "flag", "good"),
    "early-test": ("Early test only", "Only limited checks are recorded. Open a title for the result.", "flask", "early"),
    "known-problem": ("Known problem", "Someone found a specific problem. Read what it is before you start.", "alert", "warn"),
    "not-tried": ("Not tried yet", "Nobody has recorded a result. That means unknown, not broken.", "dashed", "unknown"),
}
SAVING = {
    "works": ("Saves and resumes", "check", "good"),
    "with-setting": ("Saves with a setting", "sliders", "tune"),
    "problem": ("Save problem", "alert", "warn"),
    "not-checked": ("Saving not checked", "dashed", "unknown"),
    "not-applicable": ("Nothing to save", "minus", "neutral"),
}
ENDING = {
    "reached": ("Played to the end", "flag", "good"),
    "not-checked": ("Ending not checked", "dashed", "unknown"),
    "not-applicable": ("No ending to reach", "minus", "neutral"),
}
MODIFICATIONS = {"hack": "ROM hack", "translation": "Fan translation", "randomizer": "Randomizer"}
KINDS = {"retail": "Retail game", "homebrew": "Homebrew", "test program": "Test program", **MODIFICATIONS}
PREPARATION = {"setting": "sliders", "accessory": "cartridge", "caution": "alert"}
GAME_ID = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*\Z")


def sources(value, where, known):
    """Require at least one observation ID belonging to the same game."""
    if not sequence(value, f"{where}.sources"):
        fail(f"{where}.sources must name at least one observation")
    for identifier in value:
        if identifier not in known:
            fail(f"{where}.sources names {identifier!r}, which is not an observation of this game")
    return value


QUALIFYING_LEVELS = ("Playable", "Verified through completion")
# docs/TESTING.md#compatibility-evidence-levels defines this vocabulary.
# An observation with no established level uses null, not a new label.
EVIDENCE_LEVELS = ("Boots", "Title/menu", "Gameplay demonstrated", *QUALIFYING_LEVELS)


def qualifying_label(item, name):
    """Only an interactive pass on this platform can support a player claim."""
    if not (item["level"] in QUALIFYING_LEVELS and item["outcome"] == "passed"
            and item.get("platform") == name and item["build"] and item["host"] and item["evidence"]
            and item["adapter"] and "headless" not in item["adapter"].casefold()):
        return None
    if item["level"] == "Verified through completion":
        return "played-to-end"
    if type(item.get("default_settings")) is not bool:
        fail(f"{item['id']} must say whether it used default_settings")
    return "playable" if item["default_settings"] else "playable-with-setting"


def platform_evidence(platform, known):
    """A date for a verdict must come from a run supporting that verdict."""
    cited = [known[key] for key in platform["sources"]]
    if platform["label"] == "early-test":
        return cited
    if platform["label"] == "known-problem":
        return [item for item in cited if item["outcome"] == "failed"]
    return [item for item in cited if qualifying_label(item, platform["name"]) == platform["label"]]


def check_rechecks(game, platform, qualifying, observations):
    """Look beyond the summary for conflicting checks of this edition."""
    # A new workaround cannot clear a failed recheck of the defaults.
    def same_claim(a, b):
        return all(a.get(field) == b.get(field) for field in
                   ("scenario", "level", "default_settings", "setup", "adapter", "rdram_mib", "cpu", "host"))

    for failure in observations:
        if failure["outcome"] not in ("failed", "timed out", "timeout") or failure["id"].startswith("survey-"):
            continue
        key = failure["id"]
        same_platform = key in platform["sources"] or failure.get("platform") == platform["name"]
        for item in qualifying:
            linked = failure.get("compared_with") == item["id"] or item.get("compared_with") == key
            if not linked and not (same_platform and failure["scenario"] and failure["scenario"] == item["scenario"]):
                continue
            if failure.get("tested_at") and any(
                    good.get("tested_at") and tested_before(failure, good) and same_claim(good, item)
                    for good in qualifying):
                continue
            # A reviewed setting or caution can explain why the two outcomes differ.
            if key in platform["sources"] and any(
                    note["kind"] in ("setting", "caution") and key in note["sources"] and item["id"] in note["sources"]
                    for note in game.get("before_you_start", [])):
                continue
            fail(f"{key} conflicts with {item['id']} on {platform['name']}. "
                 "Review the problem or cite both checks in a setting or caution.")


def derive_platform_label(game, platform, known):
    """Work out one edition and platform's label from its cited observations.

    Playable and completion results come only from a qualifying observation
    on this platform, which the summary and related answers must cite.
    A known problem is the contributor's judgment: it cites a failed
    observation no older than any qualifying one, so a newer good result
    forces the flag to be judged again. A failed objective after reaching
    Boots cannot diagnose a startup failure.
    """
    name, cited = platform["name"], [known[item] for item in platform["sources"]]
    qualifying = []
    labels = set()
    for observation in cited:
        label = qualifying_label(observation, name)
        if not label:
            continue
        qualifying.append(observation)
        labels.add(label)
        identifier = observation["id"]
        if identifier not in game["sources"]:
            fail(f"{game['id']} must cite {identifier} in its summary sources")
        if observation["level"] == "Verified through completion":
            if game["ending"]["state"] != "reached" or identifier not in game["ending"]["sources"]:
                fail(f"{game['id']} must cite {identifier} for a reached ending")
            continue
        defaults = observation["default_settings"]
        if identifier not in game.get("players", {}).get("sources", []):
            fail(f"{game['id']} must cite {identifier} for players")
        saved = ("works", "not-applicable") if defaults else ("works", "with-setting", "not-applicable")
        if identifier not in game["saving"]["sources"] or game["saving"]["state"] not in saved:
            fail(f"{game['id']} must cite {identifier} for a working save, or for nothing to save")
        if not defaults and not any(item["kind"] == "setting" and identifier in item["sources"]
                                    for item in game.get("before_you_start", [])):
            fail(f"{game['id']} must cite {identifier} for the setting under before_you_start")
    if platform.get("problem"):
        failures = [item for item in cited if item["outcome"] == "failed"]
        if not failures:
            fail(f"{game['id']} marks a problem on {name} without citing a failed observation")
        for item in qualifying:
            if not item.get("tested_at"):
                fail(f"{game['id']} marks a problem on {name}, so {item['id']} needs tested_at")
        if qualifying and not any(item.get("tested_at") and not any(tested_before(item, newer) for newer in qualifying)
                                  for item in failures):
            fail(f"{game['id']} marks a problem on {name} older than its newest qualifying record; judge it again")
        return "known-problem"
    if qualifying:
        check_rechecks(game, platform, qualifying, known.values())
    return best_label(labels)


def best_label(labels):
    """Lead with the best result anywhere, else a known problem, else early checks."""
    for label in ("playable", "playable-with-setting", "played-to-end", "known-problem"):
        if label in labels:
            return label
    return "early-test"


def validate_games(value, revisions):
    """Validate optional player summaries and derive their labels in place.

    Version 1 inventories without summaries stay valid. Run it once per
    loaded inventory: the derived labels it writes are refused as authored
    labels on a second pass.
    """
    games = {}
    for index, game in enumerate(sequence(value, "games")):
        where = f"game {index + 1}"
        record(game, where)
        identifier = text(game.get("id"), f"{where}.id")
        if not GAME_ID.fullmatch(identifier) or identifier.startswith("record-") or identifier in games:
            fail(f"invalid, reserved or duplicate game ID: {identifier}")
        if game.get("kind") not in KINDS:
            fail(f"game {identifier}.kind must be one of {', '.join(KINDS)}")
        games[identifier] = game
    owned = {identifier: {} for identifier in games}
    revision_of = {}
    modified_editions = set()
    for index, revision in enumerate(revisions):
        where = f"revision {index + 1}"
        if "game" not in revision:
            for key in ("edition", "edition_note"):
                if key in revision:
                    fail(f"{where}.{key} requires {where}.game")
            continue
        game = text(revision["game"], f"{where}.game")
        if game not in games:
            fail(f"{where}.game names unknown game {game!r}")
        text(revision.get("edition"), f"{where}.edition")
        modified = games[game]["kind"] in MODIFICATIONS
        if modified:
            # Versions, rebuilds and seeds can share a title and version string.
            # Identify the actual output and give each a distinct display name.
            if revision["sha256"] is None:
                fail(f"{where} needs the modified output SHA-256")
            text(revision["revision"], f"{where}.revision")
            https_url(revision["image"], f"{where}.image")
            key = (game, fold(revision["edition"]))
            if key in modified_editions:
                fail(f"{where} needs a distinct edition name for {game}")
            modified_editions.add(key)
            if not revision["observations"] or any(item["id"].startswith("survey-") for item in revision["observations"]):
                fail(f"{where} needs manual observations for modified software")
        if modified or "edition_note" in revision:
            text(revision.get("edition_note"), f"{where}.edition_note")
        for item in revision["observations"]:
            owned[game][item["id"]] = item
            revision_of[item["id"]] = index
    for identifier, game in games.items():
        where = f"game {identifier}"
        if not owned[identifier]:
            fail(f"{where} has no revision entry")
        for key in ("title", "summary", "answer"):
            text(game.get(key), f"{where}.{key}")
        if "label" in game:
            fail(f"{where}.label is derived from the records; remove it")
        known = owned[identifier]
        sources(game.get("sources"), where, known)
        if "players" not in game and game["kind"] != "test program":
            fail(f"{where}.players is required for a game")
        if "players" in game:
            players = record(game["players"], f"{where}.players")
            checked, maximum = players.get("checked"), players.get("max")
            # An early failure may prevent testing even one player.
            minimum = 0 if game["kind"] in MODIFICATIONS and not any(
                item["level"] in QUALIFYING_LEVELS and item["outcome"] == "passed" for item in known.values()
            ) else 1
            if type(checked) is not int or checked < minimum:
                fail(f"{where}.players.checked must be an integer of at least {minimum}")
            if maximum is not None and (type(maximum) is not int or maximum < max(1, checked)):
                fail(f"{where}.players.max must be null or a positive integer at least as large as the checked count")
            text(players.get("note"), f"{where}.players.note")
            sources(players.get("sources"), f"{where}.players", known)
            if any(key.startswith("survey-") for key in players["sources"]):
                fail(f"{where}.players cannot use a survey as evidence")
        for key, states in (("saving", SAVING), ("ending", ENDING)):
            answer = record(game.get(key), f"{where}.{key}")
            if answer.get("state") not in states:
                fail(f"{where}.{key}.state must be one of {', '.join(states)}")
            text(answer.get("note"), f"{where}.{key}.note")
            sources(answer.get("sources"), f"{where}.{key}", known)
            if answer["state"] in ("works", "with-setting", "reached") and not any(
                    not item.startswith("survey-") and known[item]["outcome"] == "passed" for item in answer["sources"]):
                fail(f"{where}.{key} claims {answer['state']} without a passed observation")
        for item in sequence(game.get("before_you_start", []), f"{where}.before_you_start"):
            record(item, f"{where} preparation")
            if item.get("kind") not in PREPARATION:
                fail(f"{where} preparation kind must be one of {', '.join(PREPARATION)}")
            text(item.get("title"), f"{where} preparation.title")
            text(item.get("body"), f"{where} preparation.body")
            sources(item.get("sources"), f"{where} preparation", known)
        if game["saving"]["state"] == "with-setting" and not any(
                item["kind"] == "setting" for item in game.get("before_you_start", [])):
            fail(f"{where}.saving needs the setting under before_you_start")
        if game["saving"]["state"] == "not-applicable" and any(
                revision.get("game") == identifier and revision.get("save_board") for revision in revisions):
            fail(f"{where} has an edition with a save_board, so saving can't be not-applicable")
        scopes = set()
        platform_of = {key: item["platform"] for key, item in known.items() if "platform" in item}
        for platform in sequence(game.get("platforms"), f"{where}.platforms"):
            record(platform, f"{where} platform")
            name = text(platform.get("name"), f"{where} platform.name")
            if "label" in platform:
                fail(f"{where} platform {name!r} label is derived from the records; remove it")
            if "problem" in platform and platform["problem"] is not True:
                fail(f"{where} platform {name!r} problem must be true when present")
            text(platform.get("note"), f"{where} platform.note")
            keys = sources(platform.get("sources"), f"{where} platform {name!r}", known)
            index = revision_of[keys[0]]
            if (name, index) in scopes:
                fail(f"{where} lists platform {name!r} twice for the same edition")
            scopes.add((name, index))
            for key in keys:
                if revision_of[key] != index:
                    fail(f"{where} must split {name!r} notes by edition")
                if key.startswith("survey-") or platform_of.setdefault(key, name) != name:
                    fail(f"{where} cannot use {key} as evidence for platform {name!r}")
        # Resolve every legacy citation before checking comparisons, so a link
        # to another setup cannot disqualify this one based on input order.
        for platform in game["platforms"]:
            name = platform["name"]
            index = revision_of[platform["sources"][0]]
            edition = {item["id"]: item for item in revisions[index]["observations"]
                       if platform_of.get(item["id"], name) == name}
            platform["label"] = derive_platform_label(game, platform, edition)
        if game["ending"]["state"] == "reached" and not any(
                qualifying_label(known[key], platform["name"]) == "played-to-end"
                for platform in game["platforms"]
                for key in set(game["ending"]["sources"]).intersection(platform["sources"])):
            fail(f"{where} needs verified completion evidence for its ending")
        if not scopes:
            fail(f"{where}.platforms must name where it was tried")
        for observation in known.values():
            if (observation.get("platform") and qualifying_label(observation, observation["platform"])
                    and not any(observation["id"] in platform["sources"] for platform in game["platforms"]
                                if platform["name"] == observation["platform"])):
                fail(f"{where} must list {observation['id']} under platform {observation['platform']!r}")
        game["label"] = best_label({platform["label"] for platform in game["platforms"]})
    return games


def validate_inventory(value):
    record(value, "compatibility inventory")
    if type(value.get("version")) is not int or value["version"] != 1:
        fail("compatibility inventory must use version 1")
    ids = set()
    digests = set()
    comparisons = []
    revision_fields = ("revision", "region", "image", "save_board")
    observation_fields = ("origin", "host", "adapter", "cpu", "setup", "scenario", "result", "limits")
    for index, revision in enumerate(sequence(value.get("revisions"), "revisions")):
        where = f"revision {index + 1}"
        record(revision, where)
        text(revision.get("title"), f"{where}.title")
        for key in revision_fields:
            if key not in revision:
                fail(f"{where}.{key} is missing")
            text(revision[key], f"{where}.{key}", nullable=True)
        if "sha256" not in revision:
            fail(f"{where}.sha256 is missing")
        digest = revision["sha256"]
        if digest is not None and (not isinstance(digest, str) or not HASH.fullmatch(digest)):
            fail(f"{where}.sha256 must be a SHA-256 or null")
        if digest is not None:
            if digest in digests:
                fail(f"{where} repeats a SHA-256. Group observations of the same image together")
            digests.add(digest)
        if revision["image"] and revision["image"].startswith("https:"):
            https_url(revision["image"], f"{where}.image")
        for observation in sequence(revision.get("observations"), f"{where}.observations"):
            record(observation, f"{where} observation")
            identifier = text(observation.get("id"), f"{where} observation.id")
            if not IDENTIFIER.fullmatch(identifier) or identifier in ids:
                fail(f"invalid or duplicate observation ID: {identifier}")
            ids.add(identifier)
            for key in observation_fields:
                if key not in observation:
                    fail(f"{identifier}.{key} is missing")
                text(observation[key], f"{identifier}.{key}", nullable=True)
            for key in ("build", "level", "rdram_mib"):
                if key not in observation:
                    fail(f"{identifier}.{key} is missing")
            build = observation["build"]
            if build is not None and (not isinstance(build, str) or not SHA.fullmatch(build)):
                fail(f"{identifier}.build must be an exact commit SHA or null")
            text(observation["level"], f"{identifier}.level", nullable=True)
            if observation["level"] is not None and observation["level"] not in EVIDENCE_LEVELS:
                fail(f"{identifier}.level must be a recognized evidence level or null")
            text(observation.get("outcome"), f"{identifier}.outcome")
            if observation["level"] in QUALIFYING_LEVELS and observation["outcome"] == "passed":
                if identifier.startswith("survey-"):
                    fail(f"{identifier} cannot supply player qualification from a survey")
                if "platform" not in observation:
                    fail(f"{identifier} needs a platform for player qualification")
            memory = observation["rdram_mib"]
            if memory is not None and (type(memory) is not int or memory <= 0):
                fail(f"{identifier}.rdram_mib must be a positive integer or null")
            for url in sequence(observation.get("evidence"), f"{identifier}.evidence"):
                https_url(url, f"{identifier}.evidence")
            compared = observation.get("compared_with")
            if compared is not None:
                text(compared, f"{identifier}.compared_with")
                comparisons.append((identifier, compared))
            test_date(observation.get("tested_at"), f"{identifier}.tested_at")
            if "platform" in observation:
                text(observation["platform"], f"{identifier}.platform")
            if "default_settings" in observation and type(observation["default_settings"]) is not bool:
                fail(f"{identifier}.default_settings must be true or false")
    for identifier, compared in comparisons:
        if compared not in ids or compared == identifier:
            fail(f"{identifier}.compared_with must name a different existing observation")
    validate_games(value.get("games", []), value["revisions"])
    return value


# Cartridge headers used for search only. Keep every original revision intact.
SEARCH_ALIASES = {
    "Super Mario 64": "SM64",
    "MARIOKART64": "MK64",
    "The Legend of Zelda: Ocarina of Time": "OoT",
    "GOLDENEYE": "GoldenEye 007",
    "ZELDA MAJORA'S MASK": "The Legend of Zelda: Majora’s Mask",
    "SMASH BROTHERS": "Super Smash Bros.",
    "Kirby64": "Kirby 64: The Crystal Shards",
    "CONKER BFD": "Conker’s Bad Fur Day",
}


def validate_not_tried(value, inventory):
    """Validate the curated list of well-known titles that have no record."""
    record(value, "not-tried list")
    if type(value.get("version")) is not int or value["version"] != 1:
        fail("not-tried list must use version 1")
    def key(title):
        return fold(title).replace(" ", "")

    recorded = {key(entry["title"]) for entry in player_entries(inventory)}
    recorded.update(key(revision["title"]) for revision in inventory["revisions"])
    recorded.update(key(name) for revision in inventory["revisions"] for name in revision.get("catalog_names", ()))
    recorded.update(key(alias) for header, alias in SEARCH_ALIASES.items() if key(header) in recorded)
    seen = set()
    for index, item in enumerate(sequence(value.get("titles"), "not-tried titles")):
        where = f"not-tried title {index + 1}"
        record(item, where)
        title = text(item.get("title"), f"{where}.title")
        if key(title) in recorded:
            fail(f"{title!r} has a recorded result and cannot be listed as not tried")
        if key(title) in seen:
            fail(f"{title!r} is listed twice as not tried")
        seen.add(key(title))
        players = item.get("players")
        if players is not None and (type(players) is not int or players < 1):
            fail(f"{where}.players must be a positive integer or null")
    return value["titles"]


def package_kind(label, filename):
    """Organize an approved asset without treating its name as approval."""
    description = f"{label} {filename}".lower()
    if re.search(r"(?:^|[^a-z0-9])(?:sources?|symbols?|checksums?|sha256(?:sums?)?|sbom|logs?)(?:$|[^a-z0-9])", description):
        return None
    if re.match(r"(?:type2-runtime|fuse|squashfuse|musl|alpine-musl|zstd)-", filename.lower()):
        return None
    if "libretro" in description or "retroarch" in description:
        return "core"
    if filename.lower().endswith(".zip") and "windows" in description:
        return "windows"
    if filename.lower().endswith(".appimage"):
        return "appimage"
    if "linux" in description and filename.lower().endswith((".tar.gz", ".tar.xz", ".tar.zst")):
        return "archive"
    return "other"


def public_releases(value):
    """Return only public metadata needed for the page, never draft content."""
    releases = []
    seen = set()
    for index, release in enumerate(sequence(value, "release snapshot")):
        where = f"release {index + 1}"
        record(release, where)
        if type(release.get("draft")) is not bool:
            fail(f"{where}.draft must be a boolean")
        if release["draft"]:
            continue
        if type(release.get("prerelease")) is not bool:
            fail(f"{where}.prerelease must be a boolean")
        tag = text(release.get("tag_name"), f"{where}.tag_name")
        if tag in seen:
            fail(f"duplicate public release tag: {tag}")
        seen.add(tag)
        name = release.get("name")
        if name is not None and not isinstance(name, str):
            fail(f"{where}.name must be a string or null")
        published = text(release.get("published_at"), f"{where}.published_at")
        timestamp(published, f"{where}.published_at")
        url = release_url(release.get("html_url"), f"tag/{tag}", f"{where}.html_url")
        packages = []
        filenames = set()
        for asset in sequence(release.get("assets"), f"{where}.assets"):
            record(asset, f"{where} asset")
            label = asset.get("label")
            if label is not None and not isinstance(label, str):
                fail(f"{where} asset label must be a string or null")
            if not label or not label.startswith(PACKAGE_LABEL):
                continue
            display_name = text(label[len(PACKAGE_LABEL):].strip(), f"{where} package label")
            filename = text(asset.get("name"), f"{where} asset.name")
            if filename in filenames or "/" in filename or "\\" in filename or filename in (".", ".."):
                fail(f"invalid or duplicate package filename: {filename}")
            filenames.add(filename)
            kind = package_kind(display_name, filename)
            if kind is None:
                continue
            if type(asset.get("size")) is not int or asset["size"] < 0:
                fail(f"{where} asset.size must be a nonnegative integer")
            text(asset.get("state"), f"{where} asset.state")
            download = release_url(
                asset.get("browser_download_url"), f"download/{tag}/{filename}", f"{where} asset URL"
            )
            if asset["state"] == "uploaded" and asset["size"] > 0:
                package = {"name": filename, "label": display_name, "url": download, "size": asset["size"], "kind": kind}
                if asset.get("digest") is not None:
                    digest = text(asset["digest"], f"{where} asset.digest")
                    if not digest.startswith("sha256:") or not HASH.fullmatch(digest[7:]):
                        fail(f"{where} asset.digest must be a SHA-256 digest")
                    package["sha256"] = digest[7:]
                packages.append(package)
        releases.append({
            "tag": tag, "name": name or tag, "prerelease": release["prerelease"],
            "published_at": published, "url": url, "packages": packages,
        })
    return sorted(releases, key=lambda item: (timestamp(item["published_at"], "published_at"), item["tag"]), reverse=True)


def escape(value):
    return html.escape(str(value), quote=True)


def display(value):
    return "Not recorded" if value is None else escape(value)


def link(url, label, css=""):
    attribute = f' class="{escape(css)}"' if css else ""
    return f'<a href="{escape(url)}"{attribute}>{escape(label)}</a>'


def field(label, content):
    return f"<div><dt>{escape(label)}</dt><dd>{content}</dd></div>"


ICONS = {
    "check": '<circle cx="8" cy="8" r="6.25"/><path d="m5.3 8.2 1.9 1.9 3.5-3.8"/>',
    "flag": '<path d="M4 14.25V1.75M4 2.5h8l-1.9 3 1.9 3H4"/>',
    "sliders": '<path d="M1.75 4.5H8m3 0h3.25M1.75 11.5h2m3 0h7.5"/><circle cx="9.5" cy="4.5" r="1.5"/><circle cx="5.25" cy="11.5" r="1.5"/>',
    "flask": '<path d="M5.75 1.75h4.5M6.5 1.75v4.1l-3.6 6.7a1.2 1.2 0 0 0 1.05 1.7h8.1a1.2 1.2 0 0 0 1.05-1.7L9.5 5.85v-4.1M4.6 9.75h6.8"/>',
    "alert": '<path d="M8 2.1 14.4 13.4H1.6Z"/><path d="M8 6.4v3.2M8 11.4v.1"/>',
    "dashed": '<circle cx="8" cy="8" r="6.25" stroke-dasharray="2.45 2.46"/>',
    "minus": '<path d="M4.25 8h7.5"/>',
    "person": '<circle cx="8" cy="5.25" r="2.75"/><path d="M2.75 14.25c.5-2.9 2.6-4.5 5.25-4.5s4.75 1.6 5.25 4.5"/>',
    "cartridge": '<path d="M3.75 1.75h8.5v8l-1.5 4.5h-5.5l-1.5-4.5Z"/><path d="M6 4.5h4v3H6Z"/>',
    "search": '<circle cx="7" cy="7" r="4.75"/><path d="m10.5 10.5 3.75 3.75"/>',
    "chevron": '<path d="m6 3.25 4.75 4.75L6 12.75"/>',
}
SPRITE = (
    '<svg class="icon-sprite" aria-hidden="true" focusable="false"><defs>'
    + "".join(f'<symbol id="icon-{name}" viewBox="0 0 16 16">{shape}</symbol>' for name, shape in ICONS.items())
    + "</defs></svg>"
)
COUNT_PHRASES = {
    "playable": ("is Playable", "are Playable"),
    "playable-with-setting": ("is Playable with a setting", "are Playable with a setting"),
    "played-to-end": ("was played to the end", "were played to the end"),
    "early-test": ("has only early checks", "have only early checks"),
    "known-problem": ("has a known problem", "have a known problem"),
}
UNSUMMARIZED = "No player summary has been written for this record yet. The recorded observations below are the only description."
UNTRIED_REASON = "No recorded result yet. Unknown, not broken."


def icon(name, css="icon"):
    return f'<svg class="{css}" aria-hidden="true" focusable="false"><use href="#icon-{name}"/></svg>'


def fold(value):
    """Compare titles independent of case, accents and punctuation."""
    decomposed = unicodedata.normalize("NFKD", value.replace("’", "").replace("'", ""))
    plain = "".join(char for char in decomposed if not unicodedata.combining(char)).casefold()
    return " ".join(re.findall(r"[^\W_]+", plain))


def slug(value):
    return fold(value).replace(" ", "-") or "title"


def tested_before(earlier, later):
    """Compare test times, using the clock only when both records have one."""
    first, second = earlier["tested_at"], later["tested_at"]
    if not DATE_ONLY.fullmatch(first) and not DATE_ONLY.fullmatch(second):
        return timestamp(first, "tested_at") < timestamp(second, "tested_at")
    return tested_on(first) < tested_on(second)


def tested_on(value):
    if DATE_ONLY.fullmatch(value):
        return date.fromisoformat(value)
    return timestamp(value, "tested_at").date()


def plural(count, one, many=None):
    return f"{count} {one if count == 1 else many or one + 's'}"


def series(items):
    """Join items as ordinary English: "A", "A and B", "A, B and C"."""
    return items[0] if len(items) == 1 else ", ".join(items[:-1]) + " and " + items[-1]


def record_id(revision):
    """Keep a survey link even when its image becomes an edition of a reviewed title."""
    return "record-" + slug(" ".join(filter(None, (
        revision["title"], revision["region"], revision["revision"] and f"r{revision['revision']}",
        (revision["sha256"] or "")[:8]))))


def last_date(observations):
    return max((tested_on(item["tested_at"]) for item in observations if item.get("tested_at")), default=None)


def player_entries(inventory):
    """Group revisions into player-facing entries, keeping ungrouped revisions separate.

    Revisions sharing a `game` become editions of one entry. A revision
    without a summary keeps a neutral entry that points at its observations.
    """
    games = {game["id"]: game for game in inventory.get("games", [])}
    entries = {}
    anchors = set()
    for revision in inventory["revisions"]:
        identifier = record_id(revision)
        if identifier in anchors:
            fail(f"ambiguous revision link game-{identifier}")
        anchors.add(identifier)
        key = revision.get("game") or identifier
        entry = entries.get(key)
        if entry is None:
            game = games.get(key)
            if game is None:
                observations = revision["observations"]
                summary = UNSUMMARIZED
                if observations and all(item["id"].startswith("survey-") for item in observations):
                    boots = [item["outcome"] == "passed" and item["level"] == "Boots" for item in observations]
                    if all(boots):
                        summary = "An automated run reached boot. Play remains unverified."
                    elif any(boots):
                        summary = "Mixed automated results. At least one run reached boot. Play remains unverified."
                    else:
                        summary = "The automated check was inconclusive about play."
                game = {
                    "id": identifier,
                    "title": revision["title"], "kind": None,
                    "label": "early-test",
                    "summary": summary, "answer": summary, "sources": [item["id"] for item in observations],
                    "saving": None, "ending": None, "platforms": [],
                }
            entry = entries[key] = dict(game, summarized=key in games, revisions=[])
        entry["revisions"].append(revision)
    result = list(entries.values())
    # Survey rows have no authored edition; name the revision, and the image when one title has twin dumps.
    survey = [entry for entry in result if not entry["summarized"]]
    for entry in survey:
        revision = entry["revisions"][0]
        entry["edition_label"] = f'Revision {revision["revision"] or "not recorded"} · {revision["region"] or "Region not recorded"}'
    seen = Counter((entry["title"], entry["edition_label"]) for entry in survey)
    for entry in survey:
        sha = entry["revisions"][0]["sha256"]
        if seen[entry["title"], entry["edition_label"]] > 1 and sha:
            entry["edition_label"] += f" · image {sha[:8]}"
    for entry in result:
        entry["anchor"] = "game-" + entry["id"]
        revisions = {item["id"]: rev for rev in entry["revisions"] for item in rev["observations"]}
        known = {item["id"]: item for rev in entry["revisions"] for item in rev["observations"]}
        # Validation ties each platform note to one edition. Keep the join out of the source inventory.
        entry["platforms"] = [
            dict(place, revision=revisions[place["sources"][0]], supporting=platform_evidence(place, known),
                 checks=[known[key] for key in place["sources"]])
            for place in entry["platforms"]
        ]
        if entry["platforms"]:
            entry["last_checked"] = last_date(item for place in entry["platforms"]
                                              if place["label"] == entry["label"] for item in place["supporting"])
        else:
            entry["last_checked"] = last_date(known.values())
    order = list(LABELS)
    result.sort(key=lambda entry: (
        order.index(entry["label"]), not entry["summarized"], -(entry["last_checked"] or date.min).toordinal(), fold(entry["title"])
    ))
    return result


def evidence_links(entry):
    """Name the same observation consistently wherever a claim cites it."""
    places = {key: place_name(entry, place) for place in entry["platforms"] for key in place["sources"]}
    labels = {}
    for revision in entry["revisions"]:
        for check in revision["observations"]:
            key = check["id"]
            day = tested_on(check["tested_at"]) if check.get("tested_at") else None
            scope = "Automated survey" if key.startswith("survey-") else places.get(key)
            # A later objective can fail after a successful boot.
            level = "Reached boot" if check["level"] == "Boots" else check["level"] or "No level established"
            detail = f'{day.day} {day.strftime("%b %Y")}' if day else f'Scenario {check["outcome"]}'
            labels[key] = " · ".join(filter(None, (scope, level, detail)))
    counts = Counter(labels.values())
    links = {}
    for key, label in labels.items():
        name = f"{label} · {key}"
        text = name if counts[label] > 1 else label
        links[key] = f'<a href="#observation-{escape(key)}" aria-label="{escape(name)}">{escape(text)}</a>'
    return links


def state(text_value, icon_name, tone, css="answer"):
    return f'<span class="{css}" data-tone="{tone}">{icon(icon_name)}<span>{escape(text_value)}</span></span>'


def players_state(players, maximum=None):
    if players is None and maximum is None:
        return ("No players to check", "minus", "neutral")
    if players is None:
        return ("Players not checked", "dashed", "unknown") if maximum == 1 else (f"0 of {maximum} players checked", "dashed", "unknown")
    checked, maximum = players["checked"], players["max"]
    if checked == 0:
        return ("Players not checked", "dashed", "unknown")
    if maximum == 1:
        return ("Single player checked", "check", "good")
    if maximum is not None and checked >= maximum:
        return (f"All {maximum} players checked", "check", "good")
    if maximum is not None:
        return (f"{checked} of {maximum} players checked", "person", "neutral")
    return (f"{plural(checked, 'player')} checked", "person", "neutral")


def mark(title):
    hue = int(hashlib.sha256(fold(title).encode("utf-8")).hexdigest()[:4], 16) % 360
    return (
        f'<svg class="game-mark" viewBox="0 0 40 32" aria-hidden="true" focusable="false" style="--hue: {hue}">'
        '<path class="cart-body" d="M5 2.5h30A2.5 2.5 0 0 1 37.5 5v19.5l-3 5h-29l-3-5V5A2.5 2.5 0 0 1 5 2.5Z"/>'
        '<rect class="cart-label" x="9" y="6.5" width="22" height="13" rx="1.5"/>'
        '<path class="cart-grip" d="M13 24.5h14"/></svg>'
    )


def check_date(last_checked, label="Checked"):
    if not last_checked:
        return "Problem date unknown" if label == "Problem" else "No dated check"
    return f'{label} <time datetime="{last_checked.isoformat()}">{last_checked.day} {last_checked.strftime("%b %Y")}</time>'


def place_name(entry, platform):
    if len(entry.get("revisions", [])) > 1:
        return f'{platform["name"]} ({platform["revision"]["edition"]})'
    return platform["name"]


def render_status(entry):
    name, _, symbol, tone = LABELS[entry["label"]]
    headline = [place_name(entry, platform) for platform in entry["platforms"] if platform["label"] == entry["label"]]
    others = [platform for platform in entry["platforms"] if platform["label"] != entry["label"]]
    scope = f" on {series(headline)}" if headline else ""
    output = [f'<span class="status" data-tone="{tone}">{icon(symbol)}<span><strong>{escape(name)}</strong>{escape(scope)}</span></span>']
    for platform in others:
        other_name, _, other_symbol, other_tone = LABELS[platform["label"]]
        output.append(f'<span class="status status-other" data-tone="{other_tone}">{icon(other_symbol)}'
                      f'<span>{escape(other_name)} on {escape(place_name(entry, platform))}</span></span>')
    return "".join(output)


def render_row(entry, title_tag, untried_players=None):
    kind = KINDS.get(entry.get("kind"), "Recorded title")
    editions = ([entry["edition_label"]] if "edition_label" in entry else
                [revision.get("edition") or f'{revision["region"] or "Region not recorded"}' for revision in entry["revisions"]])
    meta = f"{kind} · {editions[0]}" if len(editions) == 1 else f"{kind} · {len(editions)} editions" if editions else kind
    answers = ""
    if entry["label"] == "not-tried":
        players = players_state(None, untried_players)
        answers = f'<span class="game-answers">{state(*players)}{state(*SAVING["not-checked"])}{state(*ENDING["not-checked"])}</span>'
        status = state(LABELS["not-tried"][0], "dashed", "unknown", "status")
        checked = '<span class="game-checked"><span class="checked-date">No check recorded</span></span>'
    else:
        status = render_status(entry)
        names = ", ".join(dict.fromkeys(p["name"] for p in entry["platforms"]))
        where = f'<span class="checked-platforms">{escape(names)}</span>' if names else ""
        label = "Problem" if entry["label"] == "known-problem" else "Checked"
        when = check_date(entry["last_checked"], label)
        checked = f'<span class="game-checked"><span class="checked-date">{when}</span>{where}</span>'
        if entry["summarized"]:
            players = players_state(entry.get("players"))
            saving, ending = SAVING[entry["saving"]["state"]], ENDING[entry["ending"]["state"]]
            answers = f'<span class="game-answers">{state(*players)}{state(*saving)}{state(*ending)}</span>'
    return (
        f'{mark(entry["title"])}'
        f'<span class="game-name"><{title_tag} class="game-title">{escape(entry["title"])}</{title_tag}>'
        f'<span class="game-meta"{"" if entry.get("summarized", True) else " data-keep"}>{escape(meta)}</span></span>'
        f'<span class="game-status">{status}<span class="game-reason">{escape(entry["summary"])}</span></span>'
        f'{answers}{checked}'
    )


def render_observation(observation):
    identifier = observation["id"]
    level = observation["level"] or "No level established"
    reached = f"Recorded level · {level}" if observation["level"] else level
    outcome = observation["outcome"]
    build = observation["build"]
    build_html = link(f"{REPO}/commit/{build}", build) if build else "Not recorded"
    fields = [field("Tested build", build_html)]
    for key, label in (("host", "Host"), ("adapter", "Interface"), ("cpu", "CPU"),
                       ("rdram_mib", "RDRAM (MiB)"), ("setup", "Setup"), ("origin", "Origin")):
        fields.append(field(label, display(observation[key])))
    observed = observation.get("tested_at")
    fields.append(field("Test date", f'<time datetime="{escape(observed)}">{escape(observed)}</time>' if observed else "Not recorded"))
    evidence = "".join(f"<li>{link(url, f'Evidence {index + 1}')}</li>" for index, url in enumerate(observation["evidence"]))
    evidence_html = f'<ul class="evidence">{evidence}</ul>' if evidence else '<p class="evidence">No public evidence linked.</p>'
    comparison = ""
    if observation.get("compared_with"):
        other = observation["compared_with"]
        comparison = f'<p class="compared-with">Compared with {link(f"#observation-{other}", other)}.</p>'
    return (
        f'<details class="observation" id="observation-{escape(identifier)}" '
        f'data-level="{escape(level)}" data-outcome="{escape(outcome)}">'
        '<summary><span class="observation-heading">'
        f'<span class="observation-title">{display(observation["scenario"])}</span>'
        f'<span class="observation-id">{escape(identifier)}</span></span>'
        f'<span class="observation-status"><span class="level">{escape(reached)}</span>'
        f'<span class="outcome" data-outcome="{escape(outcome)}">Scenario {escape(outcome)}</span></span></summary>'
        '<div class="observation-body">'
        f'<p class="record-result"><strong>Observed result.</strong> {display(observation["result"])}</p>'
        f'<p class="record-limits"><strong>Limits.</strong> {display(observation["limits"])}</p>'
        f'<dl class="record-fields">{"".join(fields)}</dl>{comparison}{evidence_html}'
        f'<p class="observation-permalink">{link(f"#observation-{identifier}", "Link to this observation")}</p>'
        '</div></details>'
    )


def render_revision(revision, show_edition, modified):
    source = revision["image"]
    source_html = link(source, "Public source") if source and source.startswith("https:") else display(source)
    meta = [field("Project source" if modified else "Image source", source_html),
            field("Output SHA-256" if modified else "SHA-256", f'<code>{display(revision["sha256"])}</code>'),
            field("Save hardware", display(revision["save_board"]))]
    heading = revision.get("edition") if show_edition and revision.get("edition") else revision["title"]
    for name in revision.get("catalog_names", ()):
        meta.append(field("No-Intro", escape(name)))
    alias = f' id="game-{record_id(revision)}"' if show_edition else ""
    return (
        f'<section class="record-revision"{alias}><h5>{escape(heading)}</h5>'
        f'<p class="game-meta">{escape(revision["title"])} · Revision {display(revision["revision"])} · {display(revision["region"])} · '
        f'{plural(len(revision["observations"]), "recorded observation")}</p>'
        f'<dl class="record-fields game-identity">{"".join(meta)}</dl>'
        f'<div class="observations">{"".join(render_observation(item) for item in revision["observations"])}</div></section>'
    )


def render_history(entry):
    """List dated checks newest first, noting compared checks with the other outcome.

    `compared_with` can link a rerun or a related check, so the line only
    names and links the compared check on the same edition; the reader
    judges whether the objectives match.
    """
    observations, revision_of = [], {}
    for number, revision in enumerate(entry["revisions"]):
        for item in revision["observations"]:
            observations.append(item)
            revision_of[item["id"]] = number
    by_id = {item["id"]: item for item in observations}

    def moment(pair):
        index, item = pair
        value = item["tested_at"]
        clock = float("-inf") if DATE_ONLY.fullmatch(value) else timestamp(value, "tested_at").timestamp()
        return tested_on(value), clock, index

    dated = [item for _, item in sorted(((index, item) for index, item in enumerate(observations) if item.get("tested_at")),
                                        key=moment, reverse=True)]
    days = {}
    for item in dated:
        days.setdefault(tested_on(item["tested_at"]), []).append(item)
    lines = []
    for day, items in days.items():
        checks = []
        for item in items:
            recorded = item["outcome"]
            outcome = {"passed": "Worked", "failed": "Failed"}.get(recorded, recorded[:1].upper() + recorded[1:])
            change = ""
            earlier = by_id.get(item.get("compared_with"))
            if earlier and revision_of[earlier["id"]] == revision_of[item["id"]] and {earlier["outcome"], recorded} == {"passed", "failed"}:
                worked = recorded == "passed"
                earlier_link = f'<a href="#observation-{escape(earlier["id"])}">{escape(earlier["id"])}</a>'
                change = (f'<span class="history-change" data-tone="{"good" if worked else "warn"}">'
                          f'Compared with {earlier_link}, which {"failed" if worked else "worked"}.</span>')
            checks.append(
                f'<li><span class="history-outcome" data-outcome="{escape(recorded)}">{escape(outcome)}</span>'
                f'<span class="history-level">&nbsp;· {escape(item["level"] or "No level established")}</span>'
                f'<a href="#observation-{escape(item["id"])}">{display(item["scenario"])} '
                f'<span class="record-id">{escape(item["id"])}</span></a>{change}</li>'
            )
        lines.append(f'<li><time datetime="{day.isoformat()}">{day.day} {day.strftime("%b %Y")}</time>'
                     f'<ul class="history-checks">{"".join(checks)}</ul></li>')
    undated = len(observations) - len(dated)
    note = f'<p class="history-note">{plural(undated, "check has", "checks have")} no recorded date.</p>' if undated else ""
    if not lines:
        return ""
    return f'<div class="game-part game-history"><h4>History</h4><ol class="history-list">{"".join(lines)}</ol>{note}</div>'


def render_game_body(entry):
    links = evidence_links(entry)

    def basis(identifiers):
        if not identifiers:
            return ""
        return '<p class="basis">Evidence · ' + ", ".join(links[key] for key in identifiers) + '</p>'

    output = []
    if entry["summarized"]:
        output.extend(['<h4 class="all-tests" hidden>All tests for this title</h4>',
                       f'<p class="game-answer">{escape(entry["answer"])}</p>'])
    output.append(basis(entry["sources"]))
    if entry.get("before_you_start"):
        items = "".join(
            f'<li data-kind="{escape(item["kind"])}">{icon(PREPARATION[item["kind"]])}<div>'
            f'<strong>{escape(item["title"])}</strong><p>{escape(item["body"])}</p>{basis(item["sources"])}</div></li>'
            for item in entry["before_you_start"]
        )
        output.append(f'<div class="game-part"><h4>Before you start</h4><ul class="before-list">{items}</ul></div>')
    if entry["summarized"]:
        rows = []
        if entry.get("players"):
            rows.append(("Players", players_state(entry["players"]), entry["players"]))
        else:
            rows.append(("Players", players_state(None), None))
        rows.append(("Saving", SAVING[entry["saving"]["state"]], entry["saving"]))
        rows.append(("Reaching the end", ENDING[entry["ending"]["state"]], entry["ending"]))
        checked = "".join(
            f'<div><dt>{escape(label)}</dt><dd>{state(*value)}'
            + (f'<p>{escape(detail["note"])}</p>{basis(detail["sources"])}' if detail else "<p>This is a test program, not a game.</p>")
            + "</dd></div>"
            for label, value, detail in rows
        )
        output.append(f'<div class="game-part"><h4>What was checked</h4><dl class="checked-list">{checked}</dl></div>')
        places = "".join(
            f'<li><span class="where-name">{escape(place_name(entry, platform))}</span>'
            f'{state(LABELS[platform["label"]][0], LABELS[platform["label"]][2], LABELS[platform["label"]][3], "status")}'
            f'<p>{escape(platform["note"])}</p><p>{supporting_check(platform)}</p>{basis(platform["sources"])}</li>'
            for platform in entry["platforms"]
        )
        editions = "".join(
            f'<li><strong>{escape(revision["edition"])}</strong> '
            f'<span class="game-meta">Revision {display(revision["revision"])} · {display(revision["region"])}</span>'
            + (f'<p>{escape(revision["edition_note"])}</p>' if revision.get("edition_note") else "")
            + "</li>"
            for revision in entry["revisions"]
        )
        output.append(
            f'<div class="game-part"><h4>Where it was tried</h4><ul class="where-list">{places}</ul>'
            f'<h5>{"Edition" if len(entry["revisions"]) == 1 else "Editions"}</h5><ul class="edition-list">{editions}</ul></div>'
        )
        output.append(render_history(entry))
    count = sum(len(revision["observations"]) for revision in entry["revisions"])
    records = "".join(render_revision(revision, entry["summarized"], entry["kind"] in MODIFICATIONS)
                      for revision in entry["revisions"])
    output.append(
        f'<details class="records"><summary>{icon("chevron", "icon chevron")}<span>Recorded observations for contributors '
        f'<span class="records-count">({count})</span></span></summary><div class="records-body">{records}</div></details>'
        f'<p class="game-permalink"><a href="#{entry["anchor"]}">Link to {escape(entry["title"])}</a></p>'
    )
    return "".join(output)


def search_text(entry, revision=None):
    """Keep common title terms separate from one edition's identity."""
    parts = [entry["title"], SEARCH_ALIASES.get(entry["title"])]
    if revision is None and not entry.get("summarized", True):
        revision = entry["revisions"][0]
    if revision:
        parts += [revision["title"], SEARCH_ALIASES.get(revision["title"]), revision.get("edition"),
                  revision["revision"], revision["region"], *revision.get("catalog_names", ())]
    return " ".join(dict.fromkeys(fold(part) for part in parts if part))


def edition_identity(revision):
    # Keep the punctuation in version numbers and region codes for exact searches.
    return escape(" ".join(filter(None, (revision["region"], revision.get("edition"),
                                         "revision " + (revision["revision"] or ""), *revision.get("catalog_names", ())))))


def dated_build(evidence, label):
    when = last_date(evidence)
    builds = {item["build"] for item in evidence
              if not when or item.get("tested_at") and tested_on(item["tested_at"]) == when}
    commit = next(iter(builds)) if len(builds) == 1 else None
    return check_date(when, label) + (f" · Build {commit[:8]}" if commit else "")


def supporting_check(place):
    primary = place["supporting"]
    label = "Problem" if place["label"] == "known-problem" else "Checked"
    result = dated_build(primary, label)
    latest = last_date(place["checks"])
    if latest and latest != last_date(primary):
        result += " · " + dated_build(place["checks"], "Last check")
    return result


def render_matches(entry):
    """Render each review with the search terms for its own edition."""
    rows = []
    for revision in entry["revisions"]:
        identity = (f'data-search="{escape(search_text(entry, revision))}" data-identity="{edition_identity(revision)}" '
                    f'data-revision="game-{record_id(revision)}"')
        places = [place for place in entry["platforms"] if place["revision"] is revision]
        if not places:
            rows.append(f'<span class="platform-result" {identity}>{escape(revision["edition"])} · No platform summary.</span>')
        for place in places:
            name, _, symbol, tone = LABELS[place["label"]]
            title = f'{name} on {place["name"]} · {revision["edition"]}'
            details = [place["note"]]
            if place["label"] == "playable-with-setting":
                ids = {item["id"] for item in place["supporting"]}
                details.extend(step["body"] for step in entry["before_you_start"]
                               if step["kind"] == "setting" and ids.intersection(step["sources"]))
            rows.append(
                f'<span class="platform-result" {identity} data-platform="{escape(place["name"])}" '
                f'data-label="{place["label"]}" data-name="{escape(name)}">{state(title, symbol, tone, "status")}'
                f'<span class="game-reason">{escape(" ".join(details))}</span>'
                f'<span class="checked-date">{supporting_check(place)}</span></span>'
            )
    return f'<span class="matched-results" hidden>{"".join(rows)}</span>'


def render_entry(entry):
    verdicts = [f'{LABELS[item["label"]][0]} on {place_name(entry, item)}' for item in entry["platforms"]]
    title = entry["title"]
    if "edition_label" in entry:
        title += " · " + entry["edition_label"]
    name = escape(title + " · " + (", ".join(verdicts) or LABELS[entry["label"]][0]))
    css = "game" if entry["summarized"] else "game game-survey"
    identity = "" if entry["summarized"] else f' data-identity="{edition_identity(entry["revisions"][0])}"'
    return (
        f'<li class="{css}" id="{escape(entry["anchor"])}" data-label="{entry["label"]}" data-search="{escape(search_text(entry))}"{identity}>'
        f'<details class="game-details"><summary class="game-row" aria-label="{name}">{render_row(entry, "h3")}'
        f'{render_matches(entry) if entry["summarized"] else ""}{icon("chevron", "icon chevron")}</summary>'
        f'<div class="game-body">{render_game_body(entry)}</div></details></li>'
    )


def untried_entries(not_tried, used):
    entries = []
    for item in not_tried:
        anchor, suffix = slug(item["title"]), 2
        while f"game-{anchor}" in used:
            anchor, suffix = f"{slug(item['title'])}-{suffix}", suffix + 1
        used.add(f"game-{anchor}")
        entries.append({
            "title": item["title"], "label": "not-tried", "summary": UNTRIED_REASON, "anchor": f"game-{anchor}",
            "kind": "retail", "revisions": [], "platforms": [], "players_max": item.get("players"),
        })
    return entries


def render_untried(entry):
    return (
        f'<li class="game game-untried" id="{escape(entry["anchor"])}" data-label="not-tried" '
        f'data-search="{escape(search_text(entry))}"><div class="game-row">{render_row(entry, "h3", entry["players_max"])}</div></li>'
    )


def render_compatibility_summary(inventory, not_tried=()):
    entries = player_entries(inventory)
    counts = {label: sum(1 for entry in entries if entry["label"] == label) for label in LABELS}
    earned = counts["playable"]
    lead = ("No game has earned Playable yet." if not earned
            else f'{plural(earned, "entry has", "entries have")} earned Playable.')
    parts = [f"{count} {COUNT_PHRASES[label][count != 1]}" for label, count in counts.items() if count and label in COUNT_PHRASES]
    if not entries:
        detail = "No results have been recorded."
    else:
        detail = f'Of {plural(len(entries), "entry", "entries")}, {series(parts)}.'
    if not_tried:
        detail += f' {plural(len(not_tried), "well-known game")} {"has" if len(not_tried) == 1 else "have"} not been tried.'
    terms = "".join(
        f'<div><dt data-tone="{tone}">{icon(symbol)}{escape(name)}</dt><dd>{escape(promise)}</dd></div>'
        for name, promise, symbol, tone in LABELS.values()
    )
    return (
        f'{SPRITE}<p class="verdict"><strong>{escape(lead)}</strong> <span class="verdict-detail">{escape(detail)}</span></p>'
        '<details class="label-guide" id="label-guide"><summary>'
        f'{icon("chevron", "icon chevron")}<span>What each label promises</span></summary><div class="guide-body">'
        f'<dl class="label-list">{terms}</dl>'
        '<p><strong>Playable</strong> means default settings and full speed with sound, in a representative session on the '
        'platform and edition named. If the game saves, its progress is still there after you close and reopen '
        'Pinch64. It covers one player unless more are listed, and it does not promise the ending.</p>'
        '<p>Every result belongs to the platform and edition it was checked on. Where results differ, the label says '
        'where it holds and the other result is listed beside it.</p>'
        '<p>Survey-only entries describe the automated check. Contributors review player judgments. Each answer '
        'links to the observations it rests on, and older or contradictory observations stay listed under the game. '
        f'{link(f"{REPO}/blob/main/docs/TESTING.md#compatibility-evidence-levels", "How evidence is recorded")}</p>'
        '<p><a href="#catalog">Find an exact release in the No-Intro catalog</a>, including editions without a result.</p>'
        '</div></details>'
    )


def render_compatibility(inventory, not_tried=()):
    entries = player_entries(inventory)
    used = {entry["anchor"] for entry in entries}
    used.update("game-" + record_id(revision) for revision in inventory["revisions"])
    untried = untried_entries(not_tried, used)
    output = [
        '<div class="list-columns" aria-hidden="true"><span></span><span>Game</span><span>Status and why</span>'
        '<span>Players</span><span>Saving</span><span>Reaching the end</span><span>Verdict date</span><span></span></div>'
    ]
    for label, (name, promise, symbol, tone) in LABELS.items():
        group = [entry for entry in entries if entry["label"] == label]
        rows = "".join(render_entry(entry) for entry in group)
        if label == "not-tried":
            group = untried
            rows = "".join(render_untried(entry) for entry in untried)
        if not group:
            continue
        note = ""
        if label == "not-tried":
            note = (f'<p class="group-note">These are well-known games with no recorded result. Tried one? '
                    f'{link(f"{REPO}/issues/new?template=bug_report.yml", "Report what happened")} with your Pinch64 build and platform.</p>')
        output.append(
            f'<section class="label-group" id="label-{label}" data-label="{label}" data-name="{escape(name)}" '
            f'aria-labelledby="label-{label}-heading">'
            f'<div class="group-head" data-tone="{tone}"><h2 id="label-{label}-heading">{icon(symbol)}{escape(name)}</h2>'
            f'<span class="group-count">{plural(len(group), "entry", "entries")}</span><p class="group-promise">{escape(promise)}</p></div>'
            f'<ol class="game-list">{rows}</ol>{note}</section>'
        )
    if len(output) == 1:
        output.append('<p class="compatibility-empty">No compatibility results have been published yet.</p>')
    return "\n".join(output)


def render_package_list(packages, primary=False):
    output = ['<ul class="download-assets">']
    for package in packages:
        size = f'{package["size"] / (1024 * 1024):.1f} MiB' if package["size"] >= 1024 * 1024 else f'{package["size"]:,} bytes'
        output.append(f'<li>{link(package["url"], package["label"], "button" if primary else "button secondary")}')
        output.append(f'<span class="asset-meta">{size}</span><details class="download-file"><summary>File details</summary>')
        output.append(f'<span class="asset-meta"><code>{escape(package["name"])}</code></span>')
        if "sha256" in package:
            output.append(f'<span class="asset-meta">SHA-256 <code>{package["sha256"]}</code></span>')
        output.append('</details></li>')
    output.append('</ul>')
    return "\n".join(output)


def render_package_choices(packages):
    groups = {kind: [package for package in packages if package["kind"] == kind]
              for kind in ("windows", "appimage", "archive", "core", "other")}
    output = []
    if groups["windows"] or groups["appimage"] or groups["archive"]:
        output.append('<h4>Standalone player</h4><p>Download one package for your operating system.</p>')
        output.append('<div class="download-platforms"><section class="download-platform"><h5>Windows</h5>')
        if groups["windows"]:
            output.append(render_package_list(groups["windows"], primary=True))
            output.append('<p class="download-hint">Extract the whole ZIP into a new folder, then double-click <code>pinch64.exe</code>.</p>')
        else:
            output.append('<p class="download-unavailable">No Windows player package is listed for this release.</p>')
        output.append('</section><section class="download-platform"><h5>Linux</h5>')
        if groups["appimage"]:
            output.append(render_package_list(groups["appimage"], primary=True))
            output.append('<p class="download-hint">Recommended. Allow the file to run as a program in its properties, then double-click it. '
                          'It needs a system that allows FUSE mounts.</p>')
        elif groups["archive"]:
            output.append('<p class="download-unavailable">No Linux AppImage is listed for this release.</p>')
        else:
            output.append('<p class="download-unavailable">No Linux player package is listed for this release.</p>')
        if groups["archive"]:
            output.append('<div class="download-fallback"><p>Without FUSE: extract the archive into a new folder and run <code>./bin/pinch64</code> there.</p>')
            output.append(render_package_list(groups["archive"]))
            output.append('</div>')
        output.append('</section></div>')
    else:
        output.append('<p class="download-unavailable">No standalone player packages are listed for this release.</p>')
    if groups["core"]:
        output.append('<section class="download-cores"><h4>RetroArch and other libretro frontends</h4>')
        output.append('<p>Choose the core for your operating system. It runs inside a libretro frontend.</p>')
        output.append(render_package_list(groups["core"]))
        output.append('</section>')
    if groups["other"]:
        output.append('<section class="download-other"><h4>Other approved packages</h4>')
        output.append(render_package_list(groups["other"]))
        output.append('</section>')
    return "\n".join(output)


def render_downloads(releases):
    """Choose the opening action and downloads together from newest-first public releases."""
    output = []
    for preview, title in ((False, "Stable"), (True, "Preview")):
        # Application releases are tagged v<version>; others, such as the
        # players' Qt sources, hold no application packages.
        channel = [release for release in releases if release["prerelease"] == preview and release["tag"].startswith("v")]
        selected = next((release for release in channel if release["packages"]), None)
        if not selected:
            continue
        if not output:
            action = "View preview" if preview else "View downloads"
        output.append(f'<article class="download-channel"><h3>{title}</h3>')
        latest = channel[0]
        if selected is not latest:
            output.append(
                f'<p class="release-followup">Newer release {link(latest["url"], latest["tag"])} has no listed application packages. '
                f'These downloads belong to {escape(selected["tag"])}.</p>'
            )
        output.append(f'<p class="release-title">{link(selected["url"], "Release notes for " + selected["name"])}</p>')
        published = timestamp(selected["published_at"], "published_at").strftime("%Y-%m-%d")
        output.append(f'<p class="release-meta">{escape(selected["tag"])} · Published <time datetime="{escape(selected["published_at"])}">{published}</time></p>')
        if any(package["kind"] in ("windows", "appimage", "archive") for package in selected["packages"]):
            guide = f'{REPO}/blob/{selected["tag"]}/tools/package/PLAYER.md'
            output.append(f'<p>New here, or updating? The {link(guide, "player guide for this version")} covers setup, keys and saves.</p>')
        output.append('<p>Check the release notes for requirements, limitations, source archives and checksums.</p>')
        output.append(render_package_choices(selected["packages"]))
        output.append('</article>')
    if output:
        output.append(f'<p>{link(f"{REPO}/blob/main/tools/package/README.md#build-the-desktop-player", "Desktop build instructions")}</p>')
        return action, "\n".join(output)
    message = "No application downloads are listed." if releases else "No public releases have been published."
    return "Build from source", (
        f'<div class="download-empty"><p>{message} The build guide covers setup and requirements.</p>'
        f'{link(f"{REPO}/blob/main/tools/package/README.md#build-the-desktop-player", "Build the desktop player", "button")}</div>'
    )


def render_refresh(source_revision, generated_at):
    label = timestamp(generated_at, "generated_at").strftime("%Y-%m-%d %H:%M UTC")
    return (
        f'<p>Page generated <time datetime="{escape(generated_at)}">{label}</time> from '
        f'{link(f"{REPO}/commit/{source_revision}", source_revision[:12])}.</p>'
        '<p>Tested builds remain attached to individual observations. A page refresh does not retest a game. '
        '<a href="site.json">Publication details</a></p>'
    )


def write_output(output, files, root):
    output = output.absolute()
    resolved = output.resolve()
    root = root.resolve()
    if output.is_symlink() or resolved == root or root.is_relative_to(resolved):
        fail("output must not replace the repository or an ancestor")
    if resolved.is_relative_to(root) and (not resolved.is_relative_to(root / "target") or resolved == root / "target"):
        fail("outputs inside the checkout must be below target/")
    if output.exists():
        if not output.is_dir():
            fail("output must be a directory")
        entries = list(output.iterdir())
        if entries:
            if any(path.name not in GENERATED_FILES or path.is_symlink() or not path.is_file() for path in entries):
                fail("output contains files not owned by the public-site generator")
            marker = output / "site.json"
            if not marker.is_file() or record(read_json(marker), "output marker").get("producer") != PRODUCER:
                fail("existing output is not a generated Pinch64 site")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".pinch64-site-", dir=output.parent) as temporary:
        stage = Path(temporary)
        ready = stage / "new"
        ready.mkdir()
        for name, content in files.items():
            (ready / name).write_bytes(content)
        previous = stage / "previous"
        if output.exists():
            os.replace(output, previous)
        try:
            os.replace(ready, output)
        except OSError:
            if previous.exists():
                os.replace(previous, output)
            raise


def render_coverage(totals, projects):
    stats = []
    for key, label in (("retail_titles", "Retail families with tests"),
                       ("retail_editions", "Retail editions with tests"),
                       ("archives", "All archives with tests")):
        if key == "archives":
            recorded = totals["linked_archives"]
        elif totals[key]:
            recorded = totals["recorded_" + key]
        else:
            continue
        stats.append(f'<div><dt>{label}</dt><dd>{recorded:,} <span>of {totals[key]:,}</span></dd></div>')
    result = f'<dl class="coverage-counts">{"".join(stats)}</dl>'
    if totals["retail_titles"]:
        result += ('<p>A family counts once when any selected edition has a test. '
                   'Each result applies only to the tested edition. Tests include failed attempts.</p>')
    else:
        result += '<p>Retail grouping awaits review for this export. Tests include failed attempts.</p>'
    if projects:
        labels = {"homebrew": "Homebrew", "hack": "ROM hacks", "translation": "Translations",
                  "randomizer": "Randomizers"}
        groups = []
        for kind, label in labels.items():
            games = sorted((g for g in projects if g["kind"] == kind), key=lambda g: fold(g["title"]))
            if games:
                links = [f'<a href="index.html#game-{g["id"]}">{escape(g["title"])}</a>' for g in games]
                groups.append(f'<p><strong>{label} ({len(games)})</strong> {" · ".join(links)}</p>')
        result += ('<details class="catalog-projects"><summary>Community projects with tests '
                   f'({len(projects)})</summary>{"".join(groups)}</details>')
    return result


def render_catalog_rows(rows):
    family_sizes = Counter(row["family"] for row in rows if row["family"])
    output = []
    for row in rows:
        number, family = row["id"], row["family"]
        quality = {"verified": "Verified", "": "Unmarked", "baddump": "Bad dump"}[row["status"]]
        label = {"linked": "View tests", "pending": "Match pending",
                 "unrecorded": "No record", "bad-dump": "Diagnostic only"}[row["result"]]
        if row["anchor"]:
            label = f'<a href="index.html#{escape(row["anchor"])}">{label}</a>'
        group = ""
        if family_sizes[family] > 1:
            group = (f'<button type="button" data-family="{family}" hidden '
                     f'aria-label="Show all editions related to {escape(row["name"])}">'
                     f'{family_sizes[family]} editions</button>')
        scope = "Retail" if family else "Other"
        output.append(
            f'<li id="archive-{number}" data-family="{family}" data-result="{row["result"]}" '
            f'data-file="{escape(row["filename"])}"><div><strong>{escape(row["name"])}</strong>'
            f'<span class="archive-id">#{number} · {scope}</span>{group}</div>'
            f'<span class="dump-quality">{quality}</span><span class="record-link">{label}</span></li>'
        )
    return "\n".join(output)


def render_template(template, replacements):
    for token in replacements:
        if token not in template:
            fail(f"site template is missing {token}")
    unknown = set(re.findall(r"@@[A-Z_]+@@", template)) - replacements.keys()
    if unknown:
        fail(f"unknown site template tokens: {', '.join(sorted(unknown))}")
    # Substitute in one pass so input containing token-like text stays literal.
    return re.sub(r"@@[A-Z_]+@@", lambda match: replacements[match.group()], template)


def build_site(root, releases_path, source_revision, output, generated_at=None):
    if not isinstance(source_revision, str) or not SHA.fullmatch(source_revision):
        fail("source revision must be an exact 40-character lowercase commit SHA")
    generated_at = generated_at or datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")
    timestamp(generated_at, "generated_at")
    inventory = validate_inventory(read_json(root / "docs" / "compatibility.json"))
    # Isolated execution and the survey loader both omit this script's directory.
    catalog = runpy.run_path(str(Path(__file__).with_name("catalog.py")))
    manifest, rows = catalog["load_catalog"](root)
    rows = catalog["reviewed_rows"](manifest, rows, inventory["revisions"])
    families = catalog["retail_groups"](root, rows, manifest["sha256"])
    report = catalog["report"](rows, inventory["revisions"], record_id, families)
    totals = report.totals
    projects = [g for g in inventory.get("games", []) if g["kind"] in (*MODIFICATIONS, "homebrew")]
    totals["projects"] = dict(Counter(g["kind"] for g in projects))
    # Only the rendered view gets aliases. Preserve the evidence and its fingerprint.
    view = dict(inventory, revisions=[
        dict(r, catalog_names=report.aliases.get(r["sha256"], ())) for r in inventory["revisions"]
    ])
    not_tried = validate_not_tried(read_json(root / "site" / "not-tried.json"), view)
    entry_count = len(player_entries(inventory))
    releases = public_releases(read_json(releases_path))
    action, downloads = render_downloads(releases)
    template = (root / "site" / "index.html").read_text(encoding="utf-8")
    replacements = {
        "@@DOWNLOAD_ACTION@@": action,
        "@@DOWNLOADS@@": downloads,
        "@@COMPATIBILITY_SUMMARY@@": render_compatibility_summary(inventory, not_tried),
        "@@COMPATIBILITY@@": render_compatibility(view, not_tried),
        "@@ENTRY_COUNT@@": plural(entry_count + len(not_tried), "entry", "entries"),
        "@@EDITIONS@@": escape(json.dumps(report.index, ensure_ascii=False, separators=(",", ":"))),
        "@@CATALOG@@": (
            f'No-Intro {manifest["version"]} lists {totals["archives"]:,} entries including demos, BIOS and aftermarket releases. '
            f'Exact matches to our observations cover {totals["linked_archives"]:,} entries. '
            f'{totals["no_record"]:,} have no matching record, {totals["pending"]:,} await confirmation and {totals["known_bad"]:,} are known bad dumps. '
            'A match can include a failed test.'
        ),
        "@@REFRESH@@": render_refresh(source_revision, generated_at),
        "@@SOURCE_REVISION@@": source_revision,
    }
    rendered = render_template(template, replacements)
    coverage = render_template((root / "site/catalog.html").read_text(encoding="utf-8"), {
        "@@SOURCE_REVISION@@": source_revision,
        "@@REFRESH@@": replacements["@@REFRESH@@"],
        "@@VERSION@@": manifest["version"],
        "@@COVERAGE@@": render_coverage(totals, projects),
        "@@ROWS@@": render_catalog_rows(report.entries),
    })
    encoded = lambda value: (json.dumps(value, ensure_ascii=False, sort_keys=True, indent=2) + "\n").encode("utf-8")
    metadata = {
        "producer": PRODUCER,
        "generated_at": generated_at,
        "source_revision": source_revision,
        "compatibility_source": f"{REPO}/blob/{source_revision}/docs/compatibility.json",
        "compatibility_sha256": hashlib.sha256(encoded(inventory)).hexdigest(),
        "catalog": dict(totals, version=manifest["version"], sha256=manifest["sha256"]),
        "release_snapshot_sha256": hashlib.sha256(encoded(releases)).hexdigest(),
        "release_tags": [release["tag"] for release in releases],
        "revision_entries": len(inventory["revisions"]),
        "observations": sum(len(revision["observations"]) for revision in inventory["revisions"]),
        "player_entries": entry_count,
        "not_tried_titles": len(not_tried),
        "evidence_scope": "Publication time is not a test date. Each observation identifies its own tested build and scenario.",
    }
    files = {
        "index.html": rendered.encode("utf-8"),
        "style.css": (root / "site" / "style.css").read_bytes(),
        "app.js": (root / "site" / "app.js").read_bytes(),
        "site.json": encoded(metadata),
        "n64.csv": report.csv,
        "catalog.html": coverage.encode("utf-8"),
        "catalog.js": (root / "site/catalog.js").read_bytes(),
        ".nojekyll": b"",
    }
    write_output(output, files, root)
    return metadata


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--releases", type=Path, required=True, help="fetched JSON array from the repository's releases API")
    parser.add_argument("--source-revision", required=True, help="exact commit containing the reviewed site sources")
    parser.add_argument("--output", type=Path, required=True, help="generated directory; use target/public-site inside the checkout")
    parser.add_argument("--generated-at", help="explicit ISO timestamp with timezone for a reproducible build")
    args = parser.parse_args()
    try:
        metadata = build_site(ROOT, args.releases, args.source_revision, args.output, args.generated_at)
    except (OSError, ValueError) as error:
        print(f"Could not build public site: {error}", file=sys.stderr)
        return 1
    print(f'Built public site: {metadata["revision_entries"]} revision entries, {metadata["observations"]} observations.')
    print("No-Intro", json.dumps(metadata["catalog"], sort_keys=True))
    for pair in metadata["catalog"]["missing_parents"]:
        print(f"Warning: archive refers to a parent outside this export ({pair})", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
