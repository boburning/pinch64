// SPDX-License-Identifier: GPL-3.0-or-later
//! Inspect the produced binary, independent of the toolchain's advertised versions.

pub(crate) mod desktop;
use crate::{output, platform::Platform};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, process::Command};

pub(crate) fn floor(platform: Platform, image: &Path) -> Result<Value> {
    let inspect = |program: &str, flag: &str| {
        output(
            Command::new(program)
                .arg(flag)
                .arg(image)
                .env("LC_ALL", "C"),
        )
    };
    match platform {
        Platform::Linux => elf(&inspect("objdump", "-p")?, &inspect("objdump", "-T")?),
        Platform::Windows => dlls(&inspect("dumpbin", "/DEPENDENTS")?),
    }
}

fn dlls(imports: &str) -> Result<Value> {
    let names: BTreeSet<_> = Regex::new(r"(?im)^\s+(\S+\.dll)\s*$")?
        .captures_iter(imports)
        .map(|m| m[1].to_string())
        .collect();
    ensure!(!names.is_empty(), "could not identify DLL imports");
    Ok(json!({"needed":names}))
}

fn elf(dynamic: &str, symbols: &str) -> Result<Value> {
    let names: Vec<_> = Regex::new(r"NEEDED\s+(\S+)")?
        .captures_iter(dynamic)
        .map(|m| m[1].to_string())
        .collect();
    ensure!(!names.is_empty(), "could not identify ELF imports");
    let mut floor = json!({"needed":names});
    let versions = Regex::new(r"\b(GLIBC|GLIBCXX|CXXABI|GCC)_(\d+(?:\.\d+)+)")?;
    let mut maxima = std::collections::BTreeMap::<String, Vec<u64>>::new();
    for row in versions.captures_iter(symbols) {
        let parts = row[2]
            .split('.')
            .map(str::parse)
            .collect::<Result<Vec<u64>, _>>()?;
        let largest = maxima.entry(row[1].to_owned()).or_default();
        if parts > *largest {
            *largest = parts;
        }
    }
    for (name, numbers) in maxima {
        floor[name] = json!(
            numbers
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(".")
        );
    }
    Ok(floor)
}

pub(crate) fn pe_key(image: &[u8]) -> Result<String> {
    let word = |offset: usize| -> Result<u32> {
        let bytes = image
            .get(offset..offset + 4)
            .context("truncated PE32+ image")?;
        Ok(u32::from_le_bytes(bytes.try_into()?))
    };
    let pe = word(0x3c)? as usize;
    ensure!(
        image.get(pe..pe + 4) == Some(b"PE\0\0")
            && image.get(pe + 24..pe + 26) == Some(b"\x0b\x02"),
        "expected a PE32+ image"
    );
    Ok(format!("{:08X}{:x}", word(pe + 8)?, word(pe + 24 + 56)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_requirements_use_numeric_order_and_exact_names() -> Result<()> {
        let result = elf(
            "  NEEDED libc.so.6\n NEEDED libstdc++.so.6\n",
            "(GLIBC_2.9) GLIBC_2.34 GLIBCXX_3.4.9 GLIBCXX_3.4.31 GCC_3.0",
        )?;
        assert_eq!(
            result,
            json!({"needed":["libc.so.6","libstdc++.so.6"],"GLIBC":"2.34","GLIBCXX":"3.4.31","GCC":"3.0"})
        );
        assert_eq!(
            dlls("  B.DLL\n   A.dll\n  B.DLL\n")?["needed"],
            json!(["A.dll", "B.DLL"])
        );
        assert!(dlls("no dependencies").is_err());
        Ok(())
    }

    #[test]
    fn pe_key_uses_the_link_stamp_and_size_of_image() -> Result<()> {
        let mut image = vec![0; 256];
        image[0x3c] = 64;
        image[64..68].copy_from_slice(b"PE\0\0");
        image[72..76].copy_from_slice(&0x1234ABCDu32.to_le_bytes());
        image[88..90].copy_from_slice(b"\x0b\x02");
        image[144..148].copy_from_slice(&0x15f00u32.to_le_bytes());
        assert_eq!(pe_key(&image)?, "1234ABCD15f00");
        assert!(pe_key(&image[..145]).is_err());
        image[88] = 0;
        assert!(pe_key(&image).is_err());
        Ok(())
    }
}
