// SPDX-License-Identifier: GPL-3.0-or-later
//! Bind the reviewed desktop shader bank, Vulkan headers, vendored Volk
//! and renderer export to the same five records in the SBOM and notices.

use super::*;
use crate::{EXPORT, SUBMODULE};
use regex::Regex;

const VOLK: &str = "vulkan-sdk-1.4.350.0";

fn records(source: &Path, renderer: &str) -> Result<Vec<Value>> {
    let export = source.join(SUBMODULE);
    let header = fs::read_to_string(export.join("vulkan-headers/include/vulkan/vulkan_core.h"))?;
    let complete=Regex::new(r"#define VK_HEADER_VERSION_COMPLETE VK_MAKE_API_VERSION\(0, (\d+), (\d+), VK_HEADER_VERSION\)")?
        .captures(&header).context("missing Vulkan header version")?;
    let patch = Regex::new(r"#define VK_HEADER_VERSION (\d+)")?
        .captures(&header)
        .context("missing Vulkan patch")?;
    let vulkan = format!("{}.{}.{}", &complete[1], &complete[2], &patch[1]);
    let volk = fs::read_to_string(source.join("crates/pinch64-rdp/native/volk/volk.h"))?;
    let number = Regex::new(r"#define VOLK_HEADER_VERSION (\d+)")?
        .captures(&volk)
        .context("missing Volk version")?;
    ensure!(
        VOLK.ends_with(&format!(".{}.0", &number[1])),
        "Volk version does not match VOLK_HEADER_VERSION"
    );
    let bank = source.join("crates/pinch64-rdp/generated");
    let record = fs::read_to_string(bank.join("README.md"))?;
    let inputs = Regex::new(
        r"slangmosh\x60 at\s+\x60([0-9a-f]{40})\x60 from paraLLEl-RDP\s+\x60([0-9a-f]{40})\x60",
    )?
    .captures(&record)
    .context("missing shader bank origins")?;
    let hash = Regex::new(r"SHA-256 is \x60([0-9a-f]{64})\x60")?
        .captures(&record)
        .context("missing shader digest")?;
    let granite = &inputs[1];
    let upstream = &inputs[2];
    ensure!(
        fs::read_to_string(export.join("COMMIT"))?.trim() == upstream,
        "export does not match shader bank origin"
    );
    ensure!(
        sha256(&bank.join("slangmosh.hpp"))? == hash[1],
        "shader bank record is stale"
    );
    let native = |key: &str, name: &str, version: &str, license: &str, url: &str| {
        json!({
            "type":"library","bom-ref":format!("native:{key}"),"name":name,"version":version,
            "licenses":[{"expression":license}],"externalReferences":[{"type":"vcs","url":url}]
        })
    };
    let mut rdp = native(
        "parallel-rdp-standalone",
        "parallel-rdp-standalone",
        renderer,
        "MIT",
        EXPORT,
    );
    let patched = "Pinch64 applies the patches in crates/pinch64-rdp/native at build time.";
    rdp["description"] = json!(format!("Export of paraLLEl-RDP {upstream}. {patched}"));
    let mut files = native(
        "granite",
        "Granite",
        granite,
        "MIT",
        "https://github.com/Themaister/Granite",
    );
    files["description"] = json!(format!(
        "The Granite files in parallel-rdp-standalone {renderer}. {patched}"
    ));
    let mut headers = native(
        "vulkan-headers",
        "Vulkan-Headers",
        &vulkan,
        "Apache-2.0",
        "https://github.com/KhronosGroup/Vulkan-Headers",
    );
    headers["copyright"] = json!("Copyright The Khronos Group Inc.");
    let volk = native("volk", "Volk", VOLK, "MIT", "https://github.com/zeux/volk");
    let mut shaders = native(
        "shader-bank",
        "paraLLEl-RDP shader bank",
        upstream,
        "MIT",
        "https://github.com/Themaister/parallel-rdp",
    );
    shaders["hashes"] = json!([{"alg":"SHA-256","content":&hash[1]}]);
    shaders["description"] = json!(format!(
        "SPIR-V that Granite's slangmosh at {granite} generated from paraLLEl-RDP's shaders and Granite's include files. See crates/pinch64-rdp/generated for the patches and generation record. Its build tools contribute no code."
    ));
    Ok(vec![rdp, files, headers, volk, shaders])
}

pub(super) fn collect(build: &Build<'_>, stage: &Stage, rows: &mut String) -> Result<Vec<Value>> {
    let records = records(&build.source, &build.revision.renderer)?;
    for (source, file) in [
        ("generated/LICENSE-parallel-rdp", "parallel-rdp.txt"),
        ("generated/LICENSE-Granite", "granite.txt"),
        ("generated/LICENSE-SPIRV-Tools", "apache-2.0.txt"),
        ("native/volk/LICENSE.md", "volk.txt"),
    ] {
        stage.copy(
            &build.source.join("crates/pinch64-rdp").join(source),
            &format!("licenses/native/{file}"),
        )?;
    }
    for item in &records {
        let files: &[&str] = match field(item, "bom-ref")? {
            "native:parallel-rdp-standalone" => &["parallel-rdp.txt"],
            "native:granite" => &["granite.txt"],
            "native:vulkan-headers" => &["apache-2.0.txt"],
            "native:volk" => &["volk.txt"],
            "native:shader-bank" => &["parallel-rdp.txt", "granite.txt"],
            _ => anyhow::bail!("unreviewed native component"),
        };
        let listed = files
            .iter()
            .map(|name| format!("\x60licenses/native/{name}\x60"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            rows,
            "| {} | {} | {} | {listed} |",
            field(item, "name")?,
            field(item, "version")?,
            field(&item["licenses"][0], "expression")?
        )?;
    }
    Ok(records)
}

#[test]
fn renderer_bank_must_match_the_selected_sources() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let header = root.join(SUBMODULE).join("vulkan-headers/include/vulkan");
    fs::create_dir_all(&header)?;
    fs::write(
        header.join("vulkan_core.h"),
        "#define VK_HEADER_VERSION 278\n#define VK_HEADER_VERSION_COMPLETE VK_MAKE_API_VERSION(0, 1, 3, VK_HEADER_VERSION)\n",
    )?;
    let rdp = root.join("crates/pinch64-rdp");
    fs::create_dir_all(rdp.join("native/volk"))?;
    fs::write(
        rdp.join("native/volk/volk.h"),
        "#define VOLK_HEADER_VERSION 350",
    )?;
    let bank = rdp.join("generated");
    fs::create_dir(&bank)?;
    let origin = "b".repeat(40);
    fs::write(root.join(SUBMODULE).join("COMMIT"), &origin)?;
    fs::write(bank.join("slangmosh.hpp"), "bank")?;
    let hash = sha256(&bank.join("slangmosh.hpp"))?;
    fs::write(
        bank.join("README.md"),
        format!(
            "\x60slangmosh\x60 at \x60{}\x60 from paraLLEl-RDP \x60{origin}\x60\nSHA-256 is \x60{hash}\x60",
            "a".repeat(40)
        ),
    )?;
    let export = "c".repeat(40);
    let list = records(root, &export)?;
    assert_eq!(list[2]["version"], "1.3.278");
    assert_eq!(list[4]["hashes"][0]["content"], hash);
    fs::write(bank.join("slangmosh.hpp"), "other")?;
    assert!(records(root, &export).is_err());
    Ok(())
}
