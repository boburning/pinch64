// SPDX-License-Identifier: GPL-3.0-or-later

/// The layout follows no `cfg`. The research runtime has one on its modules,
/// on imports and on one snapshot field, so show only what this build compiles.
pub fn without_research_cfg(text: &str) -> String {
    const CFG: &str = "#[cfg(feature = \"flat-runtime\")]";
    let built = std::env::var_os("CARGO_FEATURE_FLAT_RUNTIME").is_some();
    let mut shown = String::with_capacity(text.len());
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        // Imports and the field, all on one line.
        let one_line = lines.peek().is_some_and(|next| {
            next.ends_with(';') || next.trim_start().starts_with("flat_mode: crate::")
        });
        if line.trim() == CFG && (built || one_line) {
            if !built {
                lines.next();
            }
            continue;
        }
        shown.push_str(line);
        shown.push('\n');
    }
    shown
}
