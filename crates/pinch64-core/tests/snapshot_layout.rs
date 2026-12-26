// SPDX-License-Identifier: GPL-3.0-or-later

//! What counts as a change to the snapshot's layout.

#[path = "../build/layout.rs"]
mod layout;

const SOURCE: &str = r#"
    use other::Inner as Renamed;
    const WORDS: usize = 2 * HALF;
    const HALF: usize = 4;
    #[derive(Clone, serde::Serialize, serde::Deserialize)]
    #[serde(bound = "Ram: Bytes")]
    pub struct Root<Ram> {
        /// Documentation.
        pub words: [u32; WORDS],
        #[serde(with = "adapters::bytes")]
        ram: Ram,
        kind: Option<Kind>,
        renamed: Renamed,
        #[serde(skip, default = "none")]
        rom: Arc<Rom>,
        #[serde(with = "adapters::stored")]
        cartridge: Plain,
    }
    #[derive(Serialize, Deserialize)]
    enum Kind { First, Second { at: Tick } }
    #[derive(Serialize, Deserialize)]
    pub struct Inner(u8);
    type Tick = u64;
    struct Plain { ram: u8 }
    struct Rom;
    #[derive(Serialize, Deserialize)]
    #[serde(remote = "Plain")]
    struct Persisted { ram: u8 }
    mod adapters {
        pub mod bytes { fn serialize() { swap(1) } }
        pub mod stored { fn serialize() { Persisted::serialize() } }
    }
    fn swap(order: u8) {}
    #[derive(Serialize, Deserialize)]
    struct Unrelated { field: u8 }
    impl Kind { fn method(&self) {} }
"#;

fn layout(source: &str) -> Result<String, String> {
    let mut definitions = layout::Definitions::default();
    definitions.add(source).unwrap();
    definitions.reached_from("Root")
}

#[test]
fn a_change_to_anything_stored_changes_the_layout() {
    let before = layout(SOURCE).unwrap();
    for (from, to) in [
        // A field's type, and the order and number of fields
        ("ram: Ram,", "ram: Ram, more: u8,"),
        ("struct Inner(u8)", "struct Inner(u16)"),
        ("Second { at: Tick }", "Second { at: Tick, end: Tick }"),
        // Variants are stored by their position.
        ("First, Second { at: Tick }", "Second { at: Tick }, First"),
        // Through an alias, a constant that another uses, and an adapter
        ("type Tick = u64", "type Tick = u32"),
        ("HALF: usize = 4", "HALF: usize = 8"),
        ("swap(1)", "swap(2)"),
        ("fn swap(order: u8) {}", "fn swap(order: u8) { reverse() }"),
        // Another type's format, stored for a type without one
        (
            "struct Persisted { ram: u8 }",
            "struct Persisted { ram: u16 }",
        ),
        (r#"#[serde(with = "adapters::bytes")]"#, ""),
        (
            r#"#[serde(skip, default = "none")]"#,
            "#[serde(with = \"rom\")]",
        ),
    ] {
        let changed = SOURCE.replace(from, to);
        assert_ne!(changed, SOURCE, "{from}");
        assert_ne!(layout(&changed).unwrap(), before, "{from}");
    }
}

#[test]
fn other_changes_keep_the_layout() {
    let before = layout(SOURCE).unwrap();
    for (from, to) in [
        ("/// Documentation.", "/// Other words.\n// A comment."),
        ("pub words", "words"),
        ("derive(Clone, ", "derive(Clone, Debug, "),
        ("struct Unrelated { field: u8 }", "struct Unrelated;"),
        ("struct Rom;", "struct Rom(u8);"),
        ("fn method(&self) {}", "fn method(&self) { work() }"),
    ] {
        let changed = SOURCE.replace(from, to);
        assert_ne!(changed, SOURCE, "{from}");
        assert_eq!(layout(&changed).unwrap(), before, "{from}");
    }
}

#[test]
fn a_type_with_an_unknown_format_is_an_error() {
    for (from, to, missing) in [
        ("Option<Kind>", "Option<other_crate::Thing>", "Thing"),
        ("cartridge: Plain", "cartridge: Elsewhere", "Elsewhere"),
        // Defined, but without a format of its own
        ("kind: Option<Kind>", "kind: Plain", "Plain"),
        ("use other::Inner as Renamed;", "", "Renamed"),
    ] {
        let error = layout(&SOURCE.replace(from, to)).unwrap_err();
        assert!(error.contains(&format!("`{missing}`")), "{error}");
    }
}

/// Each of these is stored through another path than the last.
#[test]
fn the_snapshot_covers_every_kind_of_part() {
    let layout = include_str!(concat!(env!("OUT_DIR"), "/snapshot_layout.txt"));
    for part in [
        "struct SnapshotState <",
        "struct VectorUnit {",
        "fn lane_bytes (",
        "struct CartridgeJoybus {",
        "struct GuestTime (",
        // Behind the remote form of a Game Boy cartridge
        "enum GameBoyMapper {",
        "camera_trigger",
        "struct Rtc {",
        "const CONTROLLER_PAK_BYTES",
    ] {
        assert!(layout.contains(part), "{part}");
    }
}
