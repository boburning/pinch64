// SPDX-License-Identifier: GPL-3.0-or-later

//! Check the linked guest instructions. The undefined nested result still
//! requires an original console. No emulator behavior enters this check.

use crate::process;
use anyhow::{Context, Result, ensure};
use pinch64_artifacts::{cartridge::MAX_BYTES, digest, read_input};
use std::{collections::BTreeMap, fs, path::PathBuf, process::Command};

const ROOT: &str = "conformance/vr4300-delay-slot";

#[derive(clap::Args)]
pub struct Options {
    /// Installed libdragon SDK directory.
    sdk: PathBuf,
}

/// libdragon IPL3 uses the *first* aligned ELF following the header.
pub fn first_elf(image: &[u8]) -> Option<usize> {
    if !image.starts_with(&[0x80, 0x37, 0x12, 0x40]) {
        return None;
    }
    (0x1000..image.len())
        .step_by(0x100)
        .find(|&i| image[i..].starts_with(b"\x7fELF"))
}

fn verify_rom(image: &[u8], title: &str, packed: &[u8]) -> Result<()> {
    let offset = first_elf(image).context("expected a big-endian N64 image with an aligned ELF")?;
    let field = &image[0x20..0x34];
    ensure!(
        field
            .strip_prefix(title.as_bytes())
            .is_some_and(|pad| pad.iter().all(|c| matches!(c, b'\0' | b' '))),
        "expected title {title}"
    );
    ensure!(
        !packed.is_empty() && image[offset..].starts_with(packed),
        "the ROM does not contain the checked ELF payload"
    );
    Ok(())
}

struct Program<'a> {
    symbols: BTreeMap<&'a str, u64>,
    words: BTreeMap<u64, u32>,
}

impl<'a> Program<'a> {
    fn read(nm: &'a str, disassembly: &str) -> Self {
        let symbols = nm
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                let address = u64::from_str_radix(parts.next()?, 16).ok()?;
                parts.next()?;
                Some((parts.next()?, address))
            })
            .collect();
        let words = disassembly
            .lines()
            .filter_map(|line| {
                let (address, rest) = line.trim_start().split_once(':')?;
                let word = rest.split_whitespace().next()?;
                if word.len() != 8 {
                    return None;
                }
                Some((
                    u64::from_str_radix(address, 16).ok()?,
                    u32::from_str_radix(word, 16).ok()?,
                ))
            })
            .collect();
        Self { symbols, words }
    }

    fn check(
        &self,
        stem: &str,
        nested: bool,
        branch_word: u32,
        argument: u32,
    ) -> Result<(u64, u64)> {
        let address = |label: &str| {
            self.symbols
                .get(format!("{stem}_{label}").as_str())
                .copied()
                .filter(|&a| a % 4 == 0 && (8..=u64::MAX - 40).contains(&a))
                .with_context(|| format!("missing or invalid {stem}_{label} symbol"))
        };
        let branch = address("branch")?;
        let outer = address("outer")?;
        let capture = address("capture")?;
        let jump = |address: u64| 0x0800_0000 | ((address >> 2) as u32 & 0x03ff_ffff);
        let expected = [
            (branch, branch_word),
            (branch + 4, 0x2508_0001),
            (branch + 8, 0x2529_0001),
            (branch + 36, 0x254a_0001),
            (outer, 0x256b_0001),
            (outer + 4, 0x258c_0001),
            (outer + 8, jump(capture)),
            (outer + 32, 0x25ad_0001),
            (outer + 36, 0x25ce_0001),
            (outer + 40, jump(capture)),
            (capture, 0xaf08_0000),
            (branch - if nested { 8 } else { 4 }, argument),
        ];
        for (address, word) in expected
            .into_iter()
            .chain(nested.then_some((branch - 4, jump(outer))))
        {
            let actual = self.words.get(&address);
            ensure!(
                actual == Some(&word),
                "{stem} at 0x{address:08x}, expected 0x{word:08x}, found {}",
                actual.map_or_else(|| "missing".to_owned(), |v| format!("0x{v:08x}"))
            );
        }
        Ok((branch, outer))
    }
}

impl Options {
    fn tool(&self, name: &str) -> Command {
        Command::new(self.sdk.join("bin").join(name))
    }

    pub fn run(self) -> Result<()> {
        let root = PathBuf::from(ROOT);
        for (binary, title) in [
            ("slot-beq", "VR4300 Slot BEQ"),
            ("slot-bgezal", "VR4300 Slot BGEZAL"),
        ] {
            let elf = root.join("build").join(format!("{binary}.elf"));
            let tool = |command: &mut Command| -> Result<String> {
                let output = process::run(command, "checking the linked guest", None)?;
                ensure!(
                    output.status.success(),
                    "{:?} failed for {binary}: {}",
                    command.get_program(),
                    String::from_utf8_lossy(&output.stderr)
                );
                Ok(String::from_utf8(output.stdout)?)
            };
            let nm = tool(
                self.tool("mips64-elf-nm")
                    .args(["-n", "--defined-only"])
                    .arg(&elf),
            )?;
            let disassembly = tool(self.tool("mips64-elf-objdump").arg("-d").arg(&elf))?;
            let program = Program::read(&nm, &disassembly);
            for (op, word, argument) in [
                ("beq", 0x1080_0008, 0x2404_0001),
                ("bgezal", 0x0491_0008, 0x2404_ffff),
            ] {
                for (prefix, nested) in [("ordinary", false), ("nested", true)] {
                    let stem = format!("{prefix}_{op}");
                    let (branch, outer) = program
                        .check(&stem, nested, word, argument)
                        .context(binary)?;
                    println!(
                        "{binary} {stem} branch {branch:08x} word {word:08x} outer {outer:08x}"
                    );
                }
            }
            let rom = read_input(&root.join(format!("{binary}.z64")), MAX_BYTES).context(binary)?;
            let dir = tempfile::tempdir()?;
            let packed = dir.path().join(format!("{binary}.elf"));
            tool(
                self.tool("mips64-elf-strip")
                    .args(["-s", "-o"])
                    .arg(&packed)
                    .arg(&elf),
            )?;
            tool(
                self.tool("n64elfcompress")
                    .args(["-c", "1", "-o"])
                    .arg(dir.path())
                    .arg(&packed),
            )?;
            verify_rom(&rom, title, &fs::read(packed)?).context(binary)?;
            println!("{} {binary}.z64", digest(&rom));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_must_match_the_first_aligned_elf_and_the_expected_image() -> Result<()> {
        let mut image = vec![0; 0x1300];
        let title = "VR4300 Slot BEQ";
        let packed = b"\x7fELFdata";
        image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        image[0x20..0x20 + title.len()].copy_from_slice(title.as_bytes());
        image[0x1001..0x1005].copy_from_slice(b"\x7fELF");
        image[0x1200..0x1208].copy_from_slice(packed);
        verify_rom(&image, title, packed)?;
        assert!(verify_rom(&image, "VR4300 Slot BGEZAL", packed).is_err());
        assert!(verify_rom(&image, title, b"").is_err());
        image[0x1100..0x1104].copy_from_slice(b"\x7fELF");
        assert!(verify_rom(&image, title, packed).is_err());
        image.swap(0, 1);
        assert_eq!(first_elf(&image), None);
        Ok(())
    }

    #[test]
    fn nested_branch_requires_the_outer_jump_and_every_destination() -> Result<()> {
        let symbols = "80000208 T nested_beq_branch\n80000238 T nested_beq_outer\n80000268 T nested_beq_capture";
        let words = "80000200: 24040001\n80000204: 0800008e\n80000208: 10800008 beqz\n8000020c: 25080001\n80000210: 25290001\n8000022c: 254a0001\n80000238: 256b0001\n8000023c: 258c0001\n80000240: 0800009a\n80000258: 25ad0001\n8000025c: 25ce0001\n80000260: 0800009a\n80000268: af080000";
        let check = |listing: &str| {
            Program::read(symbols, listing).check("nested_beq", true, 0x10800008, 0x24040001)
        };
        check(words)?;
        for line in words.lines() {
            assert!(check(&words.replace(line, "")).is_err());
        }
        assert!(check(&words.replace("0800008e", "0800008f")).is_err());
        Ok(())
    }
}
