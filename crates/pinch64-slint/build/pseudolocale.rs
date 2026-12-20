// SPDX-License-Identifier: GPL-3.0-or-later

//! Generate the two development translations from the same @tr nodes
//! Slint compiles. Keep catalogs and the host parser out of the source tree.
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;

use i_slint_compiler::{
    diagnostics::BuildDiagnostics,
    literals::unescape_string,
    parser::{self, SyntaxKind, SyntaxNode},
};

fn literal(node: &SyntaxNode) -> String {
    unescape_string(&node.child_text(SyntaxKind::StringLiteral).unwrap())
        .expect("valid translation string")
        .to_string()
}

fn messages() -> BTreeMap<(String, String), Option<String>> {
    let mut strings = BTreeMap::new();
    println!("cargo::rerun-if-changed=ui");
    for file in fs::read_dir("ui").unwrap() {
        let file = file.unwrap().path();
        if file.extension().is_none_or(|ext| ext != "slint") {
            continue;
        }
        let mut diag = BuildDiagnostics::default();
        let doc = parser::parse_file(&file, &mut diag).expect("read interface");
        assert!(!diag.has_errors(), "could not parse {}", file.display());
        for component in doc
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::Component)
        {
            let name = component
                .children()
                .find(|n| n.kind() == SyntaxKind::DeclaredIdentifier)
                .and_then(|n| parser::identifier_text(&n))
                .unwrap();
            for tr in component
                .descendants()
                .filter(|n| n.kind() == SyntaxKind::AtTr)
            {
                let child = |kind| {
                    tr.children()
                        .find(|n| n.kind() == kind)
                        .as_ref()
                        .map(literal)
                };
                let context = child(SyntaxKind::TrContext).unwrap_or_else(|| name.to_string());
                let plural = child(SyntaxKind::TrPlural);
                let key = (context, literal(&tr));
                if let Some(previous) = strings.insert(key, plural.clone()) {
                    assert_eq!(previous, plural, "conflicting plural forms");
                }
            }
        }
    }
    assert!(!strings.is_empty(), "no translatable controls");
    strings
}

// Grow words by roughly 40% without introducing new wrapping points
// or translating format arguments such as a game title or a path.
fn expand(text: &str, rtl: bool) -> String {
    let mut output = String::from(if rtl { "\u{200f}⟦" } else { "⟦" });
    let mut letters = 0;
    let mut field = false;
    for ch in text.chars() {
        if ch == '{' {
            field = true;
        }
        if field {
            output.push(ch);
            if ch == '}' {
                field = false;
            }
            continue;
        }
        if ch.is_whitespace() {
            output.extend(std::iter::repeat_n('·', (letters * 2 + 2) / 5));
            letters = 0;
        }
        letters += usize::from(ch.is_alphabetic());
        let accent = "AaCcEeIiNnOoSsUuYyZz"
            .chars()
            .zip("ÅåÇçÉéÎîÑñÖöŠšÜüÝýŽž".chars())
            .find(|(plain, _)| *plain == ch)
            .map_or(ch, |(_, replacement)| replacement);
        output.push(accent);
        // Latin words otherwise form a single left-to-right run. Keep the
        // spaces in the paragraph direction, including at wrapped lines.
        if rtl && ch.is_whitespace() {
            output.push('\u{200f}');
        }
    }
    output.extend(std::iter::repeat_n('·', (letters * 2 + 2) / 5));
    output.push('⟧');
    output
}

fn quote(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('\r', "\\r");
    format!("\"{escaped}\"")
}

pub fn catalog() -> PathBuf {
    let dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("translations");
    let strings = messages();
    for (name, rtl) in [("pinch64-long", false), ("pinch64-rtl", true)] {
        let mut po = String::from(
            "msgid \"\"\nmsgstr \"\"\n\"Content-Type: text/plain; charset=UTF-8\\n\"\n\
             \"Plural-Forms: nplurals=2; plural=(n != 1);\\n\"\n",
        );
        for ((context, message), plural) in &strings {
            writeln!(po, "\nmsgctxt {}\nmsgid {}", quote(context), quote(message)).unwrap();
            let single = quote(&expand(message, rtl));
            if let Some(many) = plural {
                writeln!(
                    po,
                    "msgid_plural {}\nmsgstr[0] {single}\nmsgstr[1] {}",
                    quote(many),
                    quote(&expand(many, rtl))
                )
                .unwrap();
            } else {
                writeln!(po, "msgstr {single}").unwrap();
            }
        }
        let locale = dir.join(name).join("LC_MESSAGES");
        fs::create_dir_all(&locale).unwrap();
        let target = locale.join(concat!(env!("CARGO_PKG_NAME"), ".po"));
        if fs::read(&target).as_deref().ok() != Some(po.as_bytes()) {
            fs::write(target, po).unwrap();
        }
    }
    dir
}
