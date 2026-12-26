// SPDX-License-Identifier: GPL-3.0-or-later

//! What counts as a change to the snapshot's layout, and what can't be
//! followed. A change that is neither would let another build misread a state.

#[path = "../build/layout.rs"]
mod layout;

const ROOT: &str = r#"
    use crate::parts::Inner as Renamed;
    use super::sizes::{DEPTH, LINE, WORDS};
    use crate::other::*;
    #[derive(Clone, serde::Serialize, serde::Deserialize)]
    #[serde(bound(serialize = "Ram: Bytes"))]
    pub struct Root<Ram> {
        /// Documentation.
        pub words: [u32; WORDS],
        line: [u8; LINE],
        depth: [u8; DEPTH],
        #[serde(with = "adapters::bytes")]
        ram: Ram,
        kind: Option<Kind>,
        renamed: Renamed,
        globbed: Globbed,
        #[serde(skip, default = "none")]
        rom: Arc<Rom>,
        #[serde(with = "adapters::stored")]
        cartridge: Plain,
        manual: Manual,
    }
    #[derive(Serialize, Deserialize)]
    enum Kind { First, Second { at: Tick } }
    type Tick = u64;
    struct Plain { ram: u8 }
    struct Rom;
    #[derive(Serialize, Deserialize)]
    #[serde(remote = "Plain")]
    struct Persisted { ram: u8 }
    mod adapters {
        use super::{Persisted, swap};
        pub mod bytes {
            pub fn serialize<S: Serializer>(value: &u8, to: S) -> Result<S::Ok, S::Error> {
                to.serialize_bytes(swap(value))
            }
            pub fn deserialize<D>(from: D) {}
        }
        pub mod stored {
            pub fn serialize<S: Serializer>(value: &Plain, to: S) -> Result<S::Ok, S::Error> {
                Persisted::serialize(value, to)
            }
        }
    }
    fn swap(value: u8) -> [u8; 1] { value.to_be_bytes() }
    struct Manual(u8);
    impl Serialize for Manual {
        fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
            self.0.serialize(to)
        }
    }
    #[derive(Serialize, Deserialize)]
    struct Unrelated { field: u8 }
    impl Kind { fn method(&self) { work!() } }
"#;

const PARTS: &str = r#"
    #[derive(Serialize, Deserialize)]
    pub struct Inner(Part);
    pub const DEPTH: usize = 2;
    #[derive(Serialize, Deserialize)]
    struct Part(u8);
"#;

const SIZES: &str = "
    pub use crate::parts::DEPTH;
    pub const WORDS: usize = 2 * HALF;
    const HALF: usize = 4;
    pub const LINE: usize = 16;
";

const OTHER: &str = "
    #[derive(Serialize, Deserialize)]
    pub struct Globbed(u8);
    #[derive(Serialize, Deserialize)]
    struct Part(u16);
    pub const LINE: usize = 32;
    pub const DEPTH: usize = 2;
    const HALF: usize = 8;
";

fn files() -> [(&'static str, String); 4] {
    [
        ("src/root.rs", ROOT.to_owned()),
        ("src/parts.rs", PARTS.to_owned()),
        ("src/sizes.rs", SIZES.to_owned()),
        ("src/other.rs", OTHER.to_owned()),
    ]
}

fn layout(files: &[(&str, String)]) -> Result<String, String> {
    let mut definitions = layout::Definitions::default();
    for (file, source) in files {
        definitions.add(file, source).unwrap();
    }
    definitions.reached_from("Root")
}

/// The layout with `from` replaced in the one file that has it.
fn changed(from: &str, to: &str) -> Result<String, String> {
    let mut files = files();
    let mut having = files.iter_mut().filter(|(_, source)| source.contains(from));
    let (_, source) = having.next().unwrap_or_else(|| panic!("{from}"));
    *source = source.replacen(from, to, 1);
    drop(having);
    layout(&files)
}

#[test]
fn a_change_to_anything_stored_changes_the_layout() {
    let before = layout(&files()).unwrap();
    for (from, to) in [
        // A field's type, and the order and number of fields
        ("ram: Ram,", "ram: Ram, more: u8,"),
        ("Second { at: Tick }", "Second { at: Tick, end: Tick }"),
        // Variants are stored by their position.
        ("First, Second { at: Tick }", "Second { at: Tick }, First"),
        // Through an alias, an import, a constant that another uses, and
        // each kind of adapter
        ("type Tick = u64", "type Tick = u32"),
        ("struct Part(u8)", "struct Part(u32)"),
        ("struct Globbed(u8)", "struct Globbed(u16)"),
        ("HALF: usize = 4", "HALF: usize = 16"),
        ("swap(value)", "value"),
        ("value.to_be_bytes()", "[value]"),
        ("self.0.serialize(to)", "to.serialize_bytes(self.0)"),
        (
            "struct Persisted { ram: u8 }",
            "struct Persisted { ram: u16 }",
        ),
        (r#"#[serde(with = "adapters::bytes")]"#, ""),
        (r#"#[serde(skip, default = "none")]"#, ""),
        // Another definition of the same name, here or where it is offered
        ("pub use crate::parts::DEPTH", "pub use crate::other::DEPTH"),
        (
            "super::sizes::{DEPTH, LINE, WORDS}",
            "super::{other::LINE, sizes::{DEPTH, WORDS}}",
        ),
        (
            "use crate::parts::Inner as Renamed",
            "use crate::other::Globbed as Renamed",
        ),
    ] {
        assert_ne!(changed(from, to).unwrap(), before, "{from}");
    }
    // The same definitions, exchanged between two files
    let mut files = files();
    files[1].1 = PARTS.replace("Part(u8)", "Part(u16)");
    files[3].1 = OTHER.replace("Part(u16)", "Part(u8)");
    assert_ne!(layout(&files).unwrap(), before);
}

/// Names that a definition also has itself, and places in one file.
#[test]
fn definitions_with_the_same_name_stay_apart() {
    let layout = |source: String| layout(&[("src/root.rs", source)]);
    for source in [
        // An adapter that passes on to another
        "#[derive(Serialize)] struct Root(#[serde(with = \"outer\")] u8);
        mod outer { fn serialize(value: &u8) { super::inner::serialize(value) } }
        mod inner { fn serialize(value: &u8) { value.to_be_bytes() } }
        fn deserialize() {}",
        // An adapter that takes its functions from elsewhere
        "#[derive(Serialize)] struct Root(#[serde(with = \"outer\")] u8);
        mod outer { pub use super::{store as serialize, load as deserialize}; }
        fn store(value: &u8) { value.to_be_bytes() }
        fn load() {}",
        // A default
        "#[derive(Serialize)] struct Root(Ring);
        #[derive(Serialize)] struct Ring<const N: usize = SIZE>([u8; N]);
        const SIZE: usize = 0.to_be_bytes();",
        // A trait's method with the name of the method that calls it
        "#[derive(Serialize)] struct Root(#[serde(with = \"outer\")] Part);
        struct Part(u8);
        mod outer { fn serialize() {} fn store(value: &Part) { value.store() } }
        trait Store { fn store(&self); }
        impl Store for Part { fn store(&self) { self.0.to_be_bytes() } }
        fn deserialize() {}",
    ] {
        let before = layout(source.to_owned()).unwrap();
        let after = layout(source.replace("to_be_bytes", "to_vec")).unwrap();
        assert_ne!(before, after, "{source}");
    }
    // The same definitions, exchanged between two modules
    let modules = |a, b| {
        format!(
            "#[derive(Serialize)] struct Root(#[serde(with = \"a\")] u8, #[serde(with = \"b\")] u8);
            mod a {{ fn serialize(value: &u8) {{ value.{a}() }} }}
            mod b {{ fn serialize(value: &u8) {{ value.{b}() }} }}
            fn deserialize() {{}}"
        )
    };
    let before = layout(modules("to_be_bytes", "to_vec")).unwrap();
    let after = layout(modules("to_vec", "to_be_bytes")).unwrap();
    assert_ne!(before, after);
    let parts = |a, b| {
        format!(
            "#[derive(Serialize)] struct Root(a::Part);
            mod a {{ #[derive(Serialize)] pub struct Part({a}); }}
            mod b {{ #[derive(Serialize)] pub struct Part({b}); }}"
        )
    };
    let before = layout(parts("u8", "u16")).unwrap();
    assert_ne!(before, layout(parts("u16", "u8")).unwrap());
}

#[test]
fn other_changes_keep_the_layout() {
    let before = layout(&files()).unwrap();
    for (from, to) in [
        ("/// Documentation.", "/// Other words.\n// A comment."),
        ("pub words", "words"),
        ("derive(Clone, ", "derive(Clone, Debug, "),
        ("struct Unrelated { field: u8 }", "struct Unrelated;"),
        ("struct Rom;", "struct Rom(u8);"),
        ("{ work!() }", "{ other!() }"),
        (
            "struct Rom;",
            "thread_local! { static A: u8 = 0; } struct Rom;",
        ),
        // Defined elsewhere, and not what the files that need it mean
        ("struct Part(u16)", "struct Part(u32)"),
        ("HALF: usize = 8", "HALF: usize = 1"),
    ] {
        assert_eq!(changed(from, to).unwrap(), before, "{from}");
    }
}

#[test]
fn what_cannot_be_followed_is_an_error() {
    for (from, to, named) in [
        ("Option<Kind>", "Option<other_crate::Thing>", "`Thing`"),
        ("cartridge: Plain", "cartridge: Elsewhere", "`Elsewhere`"),
        ("use crate::parts::Inner as Renamed;", "", "`Renamed`"),
        // Constants
        ("2 * HALF", "Foo::LEN", "Foo"),
        ("2 * HALF", "Plain::LEN", "Plain"),
        ("[u32; WORDS]", "[u32; Plain::LEN]", "`Plain::LEN`"),
        ("[u32; WORDS]", "[u32; <u8 as Sized>::N]", "`<… as …>`"),
        ("2 * HALF", "length()", "`length`"),
        ("2 * HALF", "size_of::<u8>()", "`size_of`"),
        ("2 * HALF", "twice!(HALF)", "`twice`"),
        ("2 * HALF", "STATIC", "`STATIC`"),
        // Conditions
        (
            "pub const WORDS",
            "#[cfg(windows)] pub const WORDS",
            "`cfg`",
        ),
        ("line: [u8; LINE]", "#[cfg(unix)] line: [u8; LINE]", "`cfg`"),
        (
            "line: [u8; LINE]",
            "#[cfg_attr(unix, serde(skip))] line: [u8; LINE]",
            "`cfg`",
        ),
        ("enum Kind", "#[cfg(unix)] enum Kind", "`cfg`"),
        ("mod adapters", "#[cfg(unix)] mod adapters", "`cfg`"),
        ("struct Rom;", "#[cfg(unix)] mod parts;", "`cfg`"),
        (
            "struct Rom;",
            "#[cfg(unix)] #[path = \"p.rs\"] mod p;",
            "`cfg`",
        ),
        ("pub mod bytes", "#[cfg(unix)] pub mod bytes", "`cfg`"),
        (
            "\n    use crate::parts::Inner",
            "#![cfg(unix)] use crate::parts::Inner",
            "`cfg`",
        ),
        (
            "use crate::parts::Inner as Renamed",
            "#[cfg(unix)] use crate::parts::Inner as Renamed",
            "`cfg`",
        ),
        (
            "pub use crate::parts::DEPTH",
            "#[cfg(unix)] pub use crate::parts::DEPTH",
            "`cfg`",
        ),
        (
            "First, ",
            "#[cfg(unix)] #[serde(skip)] Zeroth, First, ",
            "`cfg`",
        ),
        (
            "to.serialize_bytes(swap(value))",
            "#[cfg(unix)] swap(value); to.serialize_bytes(value)",
            "`cfg`",
        ),
        // A macro that could define a type
        ("pub struct Inner", "define!(); pub struct Inner", "a macro"),
        // Serde
        ("enum Kind", "#[serde(from = \"Plain\")] enum Kind", "from"),
        ("remote = \"Plain\"", "transparent", "`Persisted`"),
        ("skip, default", "rename = \"r\", default", "rename"),
        ("adapters::bytes", "adapters::missing", "`missing`"),
        (
            "with = \"adapters::bytes\"",
            "serialize_with = \"Plain::store\"",
            "`Plain::store`",
        ),
        ("adapters::bytes", "Plain", "`Plain`"),
        ("Option<Kind>", "Option<Ram::Kind>", "`Ram::Kind`"),
        ("Root<Ram>", "Root<Ram, Other = Ram::Kind>", "`Ram::Kind`"),
        // Calls in an adapter
        (
            "swap(value)",
            "Plain::to_be_bytes(value)",
            "`Plain::to_be_bytes`",
        ),
        ("Persisted::serialize", "Manual::serialize", "`Manual`"),
        (
            "to.serialize_bytes(swap(value))",
            "use crate::other::swap; to.serialize_bytes(value)",
            "function",
        ),
        ("swap(value)", "value.raw()", "`raw`"),
        ("swap(value)", "value.swap()", "`swap`"),
        ("swap(value)", "Plain::raw(value)", "`Plain::raw`"),
        ("swap(value)", "missing(value)", "`missing`"),
        ("swap(value)", "ORDER", "`ORDER`"),
        ("swap(value)", "convert!(value)", "`convert`"),
    ] {
        let error = changed(from, to).expect_err(to);
        assert!(error.contains(named), "{to}: {error}");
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
        "eeprom.rs: const BLOCK_BYTES",
    ] {
        assert!(layout.contains(part), "{part}");
    }
}
