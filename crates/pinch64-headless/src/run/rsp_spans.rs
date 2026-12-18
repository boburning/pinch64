// SPDX-License-Identifier: GPL-3.0-or-later

//! RSP block word sequences for `--rsp-spans-out` and `--rsp-prepare`.
//!
//! The file is text: the line `pinch64-rsp-spans 1`, then one line per
//! sequence of IMEM words, each as eight lowercase hexadecimal digits
//! separated by single spaces. The words are microcode from the run's
//! cartridge, so the file is created with mode 0600 on Unix and should stay
//! private.

use std::path::Path;

const HEADER: &str = "pinch64-rsp-spans 1";
/// Far above any real program: IMEM holds 1,024 words.
const MAX_BYTES: u64 = 16 << 20;

/// Read and check every line, or reject the whole file.
pub(super) fn read(path: &Path) -> Result<Vec<Box<[u32]>>, String> {
    let bytes = crate::case::read_bounded(path, MAX_BYTES, "RSP span file")
        .map_err(|error| error.to_string())?;
    parse(&bytes)
}

fn parse(bytes: &[u8]) -> Result<Vec<Box<[u32]>>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| String::from("not UTF-8 text"))?;
    let mut lines = text.split_terminator('\n');
    if lines.next() != Some(HEADER) {
        return Err(format!("the first line is not {HEADER:?}"));
    }
    lines
        .enumerate()
        .map(|(index, line)| {
            line.split(' ')
                .map(|word| {
                    (word.len() == 8
                        && word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
                    .then(|| u32::from_str_radix(word, 16).expect("checked hex"))
                })
                .collect::<Option<Box<[u32]>>>()
                .ok_or_else(|| format!("line {} is not a sequence of words", index + 2))
        })
        .collect()
}

pub(super) fn write(path: &Path, spans: &[Box<[u32]>]) -> std::io::Result<()> {
    let mut text = format!("{HEADER}\n");
    for span in spans {
        let words: Vec<String> = span.iter().map(|word| format!("{word:08x}")).collect();
        text.push_str(&words.join(" "));
        text.push('\n');
    }
    super::write_new_private(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_round_trip_and_reject_any_malformed_line() {
        let spans: Vec<Box<[u32]>> = vec![
            [0x2401_0000, 0x2402_0040].into(),
            [0x0000_0000, 0xffff_ffff, 0x1440_fffd].into(),
        ];
        let text = "pinch64-rsp-spans 1\n24010000 24020040\n00000000 ffffffff 1440fffd\n";
        assert_eq!(parse(text.as_bytes()).unwrap(), spans);
        assert_eq!(parse(HEADER.as_bytes()).unwrap(), Vec::<Box<[u32]>>::new());
        for (bad, reason) in [
            ("", "first line"),
            ("pinch64-rsp-spans 2\n24010000\n", "first line"),
            ("pinch64-rsp-spans 1\n2401000\n", "line 2"),
            ("pinch64-rsp-spans 1\n24010000  24020040\n", "line 2"),
            ("pinch64-rsp-spans 1\n24010000\n2402004G\n", "line 3"),
            ("pinch64-rsp-spans 1\n2401000A\n", "line 2"),
            ("pinch64-rsp-spans 1\n\n", "line 2"),
        ] {
            let error = parse(bad.as_bytes()).unwrap_err();
            assert!(error.contains(reason), "{bad:?}: {error}");
        }
    }
}
