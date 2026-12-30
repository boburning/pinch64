// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

const BANK: &str = r#"static const uint32_t spirv_bank[] =
{ 0x07230203u, 0x10, 0x0, 0x1, 0x0, };
static const uint8_t reflection_bank[] = {0x41, 0x42,};
if (resolver("a", "SUBGROUP") == 1) {
  layout.unserialize(reflection_bank + 0, 1);
  this->a = device.request_program(spirv_bank + 0, 20, &layout);
}
layout.unserialize(reflection_bank + 1, 1);
this->b = device.request_shader(spirv_bank + 0, 20, &layout);
"#;

#[test]
fn aliases_require_the_least_demanding_request_and_little_endian_words() -> Result<()> {
    let mut source = BANK.to_owned();
    let result = modules(&mut source)?;
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].name, "a, b");
    assert!(!result[0].subgroup_only);
    assert_eq!(&result[0].bytes[..4], &[3, 2, 35, 7]);
    let mut source = BANK.replace("this->b", "if (resolver(\"b\", \"SUBGROUP\") == 1) this->b");
    assert!(modules(&mut source)?[0].subgroup_only);
    Ok(())
}

#[test]
fn words_and_ranges_must_be_complete_and_unambiguous() {
    for mut invalid in [
        BANK.replace("0x10,", "0x123456789,"),
        BANK.replace("0x10,", "10,"),
        BANK.replace("0x10,", "0x10, 0x10,"),
        BANK.replace("0x10,", ""),
        BANK.replace("0, 20", "1, 20"),
        BANK.replace("0, 20", "0, 18"),
        BANK.replace("0, 20", "0, 21"),
        BANK.replace("0, 20", "0, 18446744073709551615"),
        BANK.replacen("0, 20", "0, 24", 1),
        BANK.replace("request_shader", "request_unrecognized"),
        format!("{BANK} read(spirv_bank)"),
    ] {
        assert!(modules(&mut invalid).is_err(), "{invalid}");
    }
}

#[test]
fn aliased_modules_preserve_each_reflection_and_resolver_condition() -> Result<()> {
    let input = |mut data: String| {
        modules(&mut data)?;
        interface(data)
    };
    let reference = input(BANK.to_owned())?;
    assert_eq!(reference.reflection, [b"A", b"B"]);
    assert_eq!(
        input(
            BANK.replace("0x41, 0x42,", "0x42, 0x41,")
                .replace("bank + 0, 1", "bank + x, 1")
                .replace("bank + 1, 1", "bank + 0, 1")
                .replace("bank + x, 1", "bank + 1, 1")
        )?,
        reference
    );
    assert_ne!(
        input(BANK.replace("bank + 1, 1", "bank + 0, 1"))?,
        reference
    );
    assert_ne!(input(BANK.replace("== 1", "== 0"))?, reference);
    assert!(input(BANK.replace("bank + 1, 1", "bank + 1, 2")).is_err());
    assert!(input(BANK.replace("0x41", "0x141")).is_err());
    Ok(())
}

#[test]
fn reject_other_widths_or_capabilities_even_with_subgroups() -> Result<()> {
    storage_limits(
        "OpCapability Shader\n%1 = OpTypeFloat 32\n%2 = OpTypeInt 32 0",
        false,
    )?;
    assert!(storage_limits("", false).is_err());
    let text = "OpCapability Shader\nOpCapability GroupNonUniformVote";
    storage_limits(text, true)?;
    assert!(storage_limits(text, false).is_err());
    for line in [
        "OpCapability Int16",
        "%1 = OpTypeInt 16 1",
        "%2 = OpTypeFloat 64",
    ] {
        assert!(storage_limits(&format!("OpCapability Shader\n{line}"), true).is_err());
    }
    Ok(())
}
