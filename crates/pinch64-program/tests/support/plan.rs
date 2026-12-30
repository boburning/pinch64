// SPDX-License-Identifier: GPL-3.0-or-later

pub const MAP: &str = r#"
[[section]]
name = "a"
rom = 0x4
vram = 0x80000400
size = 0x18
functions = [
    { name = "f", vram = 0x80000400, size = 0x10 },
    { name = "empty", vram = 0x80000410, size = 0 },
    { name = "g", vram = 0x80000410, size = 0x8 },
]
relocs = [
    { type = "R_MIPS_HI16", vram = 0x80000400, target_vram = 0x80011234 },
    { type = "R_MIPS_LO16", vram = 0x80000404, target_vram = 0x80011234 },
    { type = "R_MIPS_26", vram = 0x80000408, target_vram = 0x80010000 },
    { type = "R_MIPS_LO16", vram = 0x8000040c, target_vram = 0x80011234 },
    { type = "R_MIPS_32", vram = 0x80000414, target_vram = 0x80011234 },
]
[[section]]
name = "beyond"
rom = 0x3c
vram = 0x80200000
size = 0x8
functions = [ { name = "h", vram = 0x80200000, size = 0x8 } ]
[[section]]
name = "again"
rom = 0x14
vram = 0x80000410
size = 0x4
functions = [ { name = "i", vram = 0x80000410, size = 0x4 } ]
"#;

pub fn image() -> Vec<u8> {
    let mut bytes: Vec<_> = [
        0x80371240u32,
        0x3c088001,
        0x25081234,
        0x0c004000,
        0,
        0x03e00008,
        0,
        0x8d090010,
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    bytes.resize(64, 0);
    bytes
}
