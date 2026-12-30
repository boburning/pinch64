// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use serde_json::json;

const BASE: u64 = 0xffff_ffff_8000_1200;

fn fixture() -> (Value, Vec<u8>, Value) {
    // PC +4 maps to ELF file offset 0x104, not the low bits of the guest PC.
    let mut image = vec![0; 0x1608];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    image[8..12].copy_from_slice(&(BASE as u32).to_be_bytes());
    image[0x1500..0x1506].copy_from_slice(b"\x7fELF\x02\x02");
    image[0x1604..].copy_from_slice(&[0x10, 0x80, 0, 8]);
    let report = json!({"cartridge_sha256":digest(&image),
        "halt":{"kind":"unsupported_instruction","pc":"0xFFFFFFFF80001204","detail":"word 0x10800008"}});
    let data = json!([{
        "ElfHeader":{"Type":"Executable (0x2)","Machine":{"Name":"EM_MIPS"},"Entry":BASE},
        "ProgramHeaders":[{"ProgramHeader":{
            "Type":{"Name":"PT_LOAD"},"Offset":256,"VirtualAddress":BASE,"PhysicalAddress":BASE,
            "FileSize":8,"MemSize":16,"Flags":{"Value":5}
        }}],
        "Sections":[{"Section":{
            "Index":2,"Type":{"Name":"SHT_PROGBITS"},"Flags":{"Value":6},
            "Address":BASE,"Offset":256,"Size":8
        }}],
        "Symbols":[{"Symbol":{
            "Type":{"Name":"Function"},"Name":{"Name":"example::check"},
            "Section":{"Value":2},"Value":BASE,"Size":8
        }}],
    }]);
    (report, image, data)
}

#[test]
fn matching_the_last_word_of_one_file_backed_function() {
    let (report, image, metadata) = fixture();
    let expected = Location {
        name: "example::check".into(),
        displacement: 4,
        offset: 0x1604,
    };
    assert_eq!(
        candidate(&report, &image, |elf| {
            assert_eq!(elf, &image[0x1500..]);
            Some(metadata)
        }),
        Some(expected)
    );
}

#[test]
fn changed_images_or_unrelated_stops_do_not_invoke_the_reader() {
    let (mut report, mut image, _) = fixture();
    let unreachable = |_: &[u8]| -> Option<Value> { panic!("must not run LLVM") };
    for path in ["/halt", "/halt/kind", "/halt/detail", "/cartridge_sha256"] {
        let mut bad = report.clone();
        *bad.pointer_mut(path).unwrap() = Value::Null;
        assert_eq!(candidate(&bad, &image, unreachable), None);
    }
    for (key, value) in [
        ("kind", "rsp_unsupported_instruction"),
        ("pc", "0xFFFFFFFF80001205"),
    ] {
        let mut bad = report.clone();
        bad["halt"][key] = json!(value);
        assert_eq!(candidate(&bad, &image, unreachable), None);
    }
    image[0x1607] += 1;
    assert_eq!(candidate(&report, &image, unreachable), None);
    image.truncate(0x1500);
    report["cartridge_sha256"] = json!(digest(&image));
    assert_eq!(candidate(&report, &image, unreachable), None);
}

#[test]
fn reject_unmapped_ambiguous_zero_filled_or_modified_instructions() {
    let (report, image, data) = fixture();
    for record in [None, Some(json!([])), Some(json!([{}]))] {
        assert_eq!(candidate(&report, &image, |_| record), None);
    }
    for record in ["ProgramHeaders", "Sections", "Symbols"] {
        let mut duplicate = data.clone();
        let row = duplicate[0][record][0].clone();
        duplicate[0][record].as_array_mut().unwrap().push(row);
        assert_eq!(candidate(&report, &image, |_| Some(duplicate)), None);
    }
    let mut overlay = data.clone();
    overlay[0]["ProgramHeaders"]
        .as_array_mut()
        .unwrap()
        .push(json!({"ProgramHeader":{
            "Type":{"Name":"PT_LOAD"},"Offset":256,"VirtualAddress":BASE+4,
            "PhysicalAddress":BASE+4,"FileSize":0,"MemSize":4,"Flags":{"Value":5}
        }}));
    assert_eq!(candidate(&report, &image, |_| Some(overlay)), None);
    for (path, value) in [
        ("ProgramHeaders/0/ProgramHeader/FileSize", json!(4)),
        ("ProgramHeaders/0/ProgramHeader/Flags/Value", json!(4)),
        (
            "ProgramHeaders/0/ProgramHeader/PhysicalAddress",
            json!(BASE + 4),
        ),
        ("ProgramHeaders/0/ProgramHeader/MemSize", json!(false)),
        ("ProgramHeaders/0/ProgramHeader/MemSize", json!(u64::MAX)),
        ("ProgramHeaders/0/ProgramHeader/FileSize", json!(8.0)),
        ("ProgramHeaders/0/ProgramHeader/Offset", json!(-1)),
        ("Sections/0/Section/Offset", json!(260)),
        ("Sections/0/Section/Flags/Value", json!(2)),
        ("Sections/0/Section/Flags/Value", json!(0x806)),
        ("Sections/0/Section/Size", json!(12)),
        ("Symbols/0/Symbol/Size", json!(4)),
        ("Symbols/0/Symbol/Size", json!(16)),
        ("Symbols/0/Symbol/Section/Value", json!(3)),
        ("Symbols/0/Symbol/Name/Name", json!("")),
        ("Symbols/0/Symbol/Value", json!(BASE + 1)),
        ("ElfHeader/Entry", json!(BASE + 4)),
        ("ElfHeader/Entry", json!(BASE as u32)),
        ("ElfHeader/Machine/Name", json!("EM_386")),
    ] {
        let mut bad = data.clone();
        *bad.pointer_mut(&format!("/0/{path}")).unwrap() = value;
        assert_eq!(candidate(&report, &image, |_| Some(bad)), None, "{path}");
    }
    let mut changed = report;
    changed["halt"]["detail"] = json!("word 0x10800009");
    assert_eq!(candidate(&changed, &image, |_| Some(data)), None);
}
