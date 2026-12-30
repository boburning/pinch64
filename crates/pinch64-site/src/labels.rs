// SPDX-License-Identifier: GPL-3.0-or-later

//! Public vocabulary. Each player-facing verdict is a promise, with its
//! qualification rules in evidence.rs and docs/TESTING.md.

pub struct Label {
    pub code: &'static str,
    pub name: &'static str,
    pub promise: &'static str,
    pub symbol: &'static str,
    pub tone: &'static str,
    pub phrases: [&'static str; 2],
}

// Display order differs from qualification priority.
pub const LABELS: &[Label] = &[
    Label {
        code: "playable",
        name: "Playable",
        promise: "A full session on default settings ran at full speed with sound, and any saved progress was still there after closing and reopening Pinch64.",
        symbol: "check",
        tone: "good",
        phrases: ["is Playable", "are Playable"],
    },
    Label {
        code: "playable-with-setting",
        name: "Playable with a setting",
        promise: "Like Playable, once you change the setting listed under Before you start.",
        symbol: "sliders",
        tone: "tune",
        phrases: ["is Playable with a setting", "are Playable with a setting"],
    },
    Label {
        code: "played-to-end",
        name: "Played to the end",
        promise: "Someone finished the game in Pinch64 on the platform shown.",
        symbol: "flag",
        tone: "good",
        phrases: ["was played to the end", "were played to the end"],
    },
    Label {
        code: "early-test",
        name: "Early test only",
        promise: "Only limited checks are recorded. Open a title for the result.",
        symbol: "flask",
        tone: "early",
        phrases: ["has only early checks", "have only early checks"],
    },
    Label {
        code: "known-problem",
        name: "Known problem",
        promise: "Someone found a specific problem. Read what it is before you start.",
        symbol: "alert",
        tone: "warn",
        phrases: ["has a known problem", "have a known problem"],
    },
    Label {
        code: "not-tried",
        name: "Not tried yet",
        promise: "Nobody has recorded a result. That means unknown, not broken.",
        symbol: "dashed",
        tone: "unknown",
        phrases: ["", ""],
    },
];
pub fn label(code: &str) -> &'static Label {
    LABELS
        .iter()
        .find(|label| label.code == code)
        .expect("labels are derived during validation")
}

pub type State = (&'static str, &'static str, &'static str);
pub fn saving(value: &str) -> Option<State> {
    match value {
        "works" => Some(("Saves and resumes", "check", "good")),
        "with-setting" => Some(("Saves with a setting", "sliders", "tune")),
        "problem" => Some(("Save problem", "alert", "warn")),
        "not-checked" => Some(("Saving not checked", "dashed", "unknown")),
        "not-applicable" => Some(("Nothing to save", "minus", "neutral")),
        _ => None,
    }
}
pub fn ending(value: &str) -> Option<State> {
    match value {
        "reached" => Some(("Played to the end", "flag", "good")),
        "not-checked" => Some(("Ending not checked", "dashed", "unknown")),
        "not-applicable" => Some(("No ending to reach", "minus", "neutral")),
        _ => None,
    }
}
pub fn kind(value: &str) -> Option<&'static str> {
    match value {
        "retail" => Some("Retail game"),
        "homebrew" => Some("Homebrew"),
        "test program" => Some("Test program"),
        "hack" => Some("ROM hack"),
        "translation" => Some("Fan translation"),
        "randomizer" => Some("Randomizer"),
        _ => None,
    }
}
pub fn preparation(value: &str) -> Option<&'static str> {
    match value {
        "setting" => Some("sliders"),
        "accessory" => Some("cartridge"),
        "caution" => Some("alert"),
        _ => None,
    }
}
pub fn modified(kind: &str) -> bool {
    matches!(kind, "hack" | "translation" | "randomizer")
}
pub const SEARCH_ALIASES: &[(&str, &str)] = &[
    ("Super Mario 64", "SM64"),
    ("MARIOKART64", "MK64"),
    ("The Legend of Zelda: Ocarina of Time", "OoT"),
    ("GOLDENEYE", "GoldenEye 007"),
    ("ZELDA MAJORA'S MASK", "The Legend of Zelda: Majora’s Mask"),
    ("SMASH BROTHERS", "Super Smash Bros."),
    ("Kirby64", "Kirby 64: The Crystal Shards"),
    ("CONKER BFD", "Conker’s Bad Fur Day"),
];
pub const UNSUMMARIZED: &str = "No player summary has been written for this record yet. The recorded observations below are the only description.";
pub const UNTRIED_REASON: &str = "No recorded result yet. Unknown, not broken.";
