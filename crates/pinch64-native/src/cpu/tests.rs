// SPDX-License-Identifier: GPL-3.0-or-later

//! The core compares what compiled code does with its own steps. These tests
//! are of the boundary to the host and of what is taken for a function.

use super::*;
use std::mem::offset_of;

const START: u32 = 0x8000_1000;
const RETURN: u32 = 0x03e0_0008;

/// Counts its calls, and does one kind of access.
#[repr(C)]
struct Simple<'a> {
    gpr: &'a mut [u64; 32],
    hi: &'a mut u64,
    lo: &'a mut u64,
    fcsr: &'a mut u32,
    fetched: &'a mut [u32; 512],
    pc: u64,
    left: i64,
    stalls: u64,
    code_page: u32,
    cop1: bool,
    full_fpr: bool,
    changed: bool,
    fpr: &'a mut [u64; 32],
    hits: &'a mut Hits,
    ram: &'a mut [u8],
    hidden: &'a mut [u8],
    written: &'a mut [u64],
    lines: Vec<u32>,
    accesses: Vec<(u32, u64, u64)>,
    floats: Vec<(u32, u32, u32)>,
}

macro_rules! layout {
    ($swapped:expr) => {{
        const HI: usize = offset_of!(Simple<'static>, hi);
        const LO: usize = offset_of!(Simple<'static>, lo);
        Layout {
            gpr: offset_of!(Simple<'static>, gpr),
            hi: if $swapped { LO } else { HI },
            lo: if $swapped { HI } else { LO },
            fcsr: offset_of!(Simple<'static>, fcsr),
            fetched: offset_of!(Simple<'static>, fetched),
            pc: offset_of!(Simple<'static>, pc),
            left: offset_of!(Simple<'static>, left),
            stalls: offset_of!(Simple<'static>, stalls),
            code_page: offset_of!(Simple<'static>, code_page),
            cop1: offset_of!(Simple<'static>, cop1),
            full_fpr: offset_of!(Simple<'static>, full_fpr),
            changed: offset_of!(Simple<'static>, changed),
            fpr: offset_of!(Simple<'static>, fpr),
            hits: offset_of!(Simple<'static>, hits),
            ram: offset_of!(Simple<'static>, ram),
            hidden: offset_of!(Simple<'static>, hidden),
            written: offset_of!(Simple<'static>, written),
        }
    }};
}

static LAYOUT: Layout = layout!(false);
static SWAPPED: Layout = layout!(true);

impl<'a> Host<'a> for Simple<'a> {
    const LAYOUT: &'static Layout = &LAYOUT;

    fn state(&mut self) -> State<'_, 'a> {
        State {
            gpr: &mut self.gpr,
            hi: &mut self.hi,
            lo: &mut self.lo,
            fcsr: &mut self.fcsr,
            fetched: &mut self.fetched,
            pc: &mut self.pc,
            left: &mut self.left,
            stalls: &mut self.stalls,
            code_page: &mut self.code_page,
            cop1: &mut self.cop1,
            full_fpr: &mut self.full_fpr,
            changed: &mut self.changed,
            fpr: &mut self.fpr,
            hits: &mut self.hits,
            ram: &mut self.ram,
            hidden: &mut self.hidden,
            written: &mut self.written,
        }
    }

    fn access<const OPCODE: u32>(&mut self, address: u64, value: u64) -> bool {
        self.accesses.push((OPCODE, address, value));
        // An odd address needs the interpreter.
        address & 1 == 0
    }

    fn line(&mut self, pc: u32) -> bool {
        self.lines.push(pc);
        self.fetched[(pc >> 5 & 511) as usize] = ((pc & 0x1fff_ffff) >> 5) + 1;
        self.left -= 10;
        self.left >= 0
    }

    fn float<const FORMAT: u32, const FUNCTION: u32>(&mut self, word: u32, _: u32) -> bool {
        self.floats.push((FORMAT, FUNCTION, word));
        true
    }

    fn divide(&mut self, _: u32) -> bool {
        false
    }

    fn status(&mut self, _: u32, _: u32) -> bool {
        false
    }

    fn cache(&mut self, _: u64, _: u32) -> bool {
        false
    }
}

struct Registers {
    gpr: [u64; 32],
    halves: [u64; 2],
    fcsr: u32,
    fetched: [u32; 512],
    fpr: [u64; 32],
    hits: Hits,
    ram: [u8; RAM],
    hidden: [u8; RAM / 2],
    written: [u64; 1],
}

/// Two pages.
const RAM: usize = 0x2000;

impl Registers {
    fn new(set: &[(usize, u64)]) -> Self {
        let mut gpr = [0; 32];
        for &(register, value) in set {
            gpr[register] = value;
        }
        Self {
            gpr,
            halves: [0; 2],
            fcsr: 0,
            fetched: [0; 512],
            fpr: [0; 32],
            hits: Hits::new(RAM),
            ram: [0; RAM],
            hidden: [0; RAM / 2],
            written: [0],
        }
    }

    fn host(&mut self, left: i64) -> Simple<'_> {
        let [hi, lo] = &mut self.halves;
        Simple {
            gpr: &mut self.gpr,
            hi,
            lo,
            fcsr: &mut self.fcsr,
            fetched: &mut self.fetched,
            pc: START as i32 as u64,
            left,
            stalls: 0,
            code_page: 0,
            cop1: false,
            full_fpr: true,
            changed: true,
            fpr: &mut self.fpr,
            hits: &mut self.hits,
            ram: &mut self.ram,
            hidden: &mut self.hidden,
            written: &mut self.written,
            lines: Vec::new(),
            accesses: Vec::new(),
            floats: Vec::new(),
        }
    }
}

fn function(words: &[u32]) -> Function {
    Function {
        start: START,
        words: words.to_vec(),
    }
}

fn code(words: &[u32]) -> Code {
    let mut code = Code::new(&LAYOUT);
    let batch = compile(vec![function(words)], &LAYOUT).unwrap();
    code.add(batch);
    code
}

fn immediate(op: u32, rs: u32, rt: u32, value: u32) -> u32 {
    op << 26 | rs << 21 | rt << 16 | value & 0xffff
}

#[test]
fn a_function_runs_to_its_return_and_takes_its_time() {
    // r5 = r4 + 7, stored by SW, and then back to r31.
    let words = [
        immediate(9, 4, 5, 7),
        immediate(0x2b, 29, 5, 8),
        RETURN,
        0x0000_2812, // mflo r5, in the slot
    ];
    let code = code(&words);
    let mut registers = Registers::new(&[(4, 5), (29, 0x100), (31, 0x8000_4000)]);
    registers.halves = [1, 77];
    let mut host = registers.host(100);
    assert!(code.run(0, &mut host));
    assert_eq!(host.pc, 0x8000_4000);
    assert_eq!(host.accesses, [(0x2b, 0x108, 12)]);
    assert_eq!(host.lines, [START]);
    // Four instructions and the line.
    assert_eq!((host.left, host.stalls), (100 - 4 - 10, 0));
    assert_eq!(registers.gpr[5], 77);
}

#[test]
fn the_host_hears_nothing_of_a_hit() {
    // Each opcode, and what the line at 0x100 holds for it afterwards.
    let bytes: [u8; 16] = std::array::from_fn(|at| 0x81 + 3 * at as u8);
    let double = u64::from_be_bytes(bytes[8..].try_into().unwrap());
    let word = (double >> 32) as u32;
    let new = 0x1234_5678_9abc_def1_u64;
    for (op, expected) in [
        (0x20, (word >> 24) as i8 as u64),
        (0x24, word as u64 >> 24),
        (0x21, (word >> 16) as i16 as u64),
        (0x25, word as u64 >> 16),
        (0x23, word as i32 as u64),
        (0x27, word.into()),
        (0x37, double),
        (0x31, u64::from(word)),
        (0x35, double),
        (0x28, 0xf1 << 56 | double << 8 >> 8),
        (0x29, 0xdef1 << 48 | double << 16 >> 16),
        (0x2b, 0x9abc_def1 << 32 | double << 32 >> 32),
        (0x39, 0x9abc_def1 << 32 | double << 32 >> 32),
        (0x3f, new),
        (0x3d, new),
    ] {
        let code = code(&[immediate(op, 29, 5, 8), RETURN, 0]);
        let mut registers = Registers::new(&[(5, 0), (29, 0x8000_0100_u32 as i32 as u64)]);
        let float = matches!(op, 0x31 | 0x35 | 0x39 | 0x3d);
        if op & 8 != 0 {
            registers.gpr[5] = new;
            registers.fpr[5] = new;
        }
        registers.ram[0x100..0x110].copy_from_slice(&bytes);
        registers.hits.allow(0x8000_0100, 0x100, op & 8 != 0);
        let mut host = registers.host(100);
        (host.cop1, host.full_fpr, host.changed) = (true, true, true);
        assert!(code.run(0, &mut host));
        assert_eq!(host.accesses, [], "{op:x}");
        let found = if op & 8 != 0 {
            assert_eq!(registers.written, [1], "{op:x}");
            u64::from_be_bytes(registers.ram[0x108..0x110].try_into().unwrap())
        } else if float {
            registers.fpr[5]
        } else {
            registers.gpr[5]
        };
        assert_eq!(found, expected, "{op:x}");
    }
}

#[test]
fn a_refused_word_leaves_the_state_before_it() {
    let words = [
        immediate(9, 4, 5, 7),
        immediate(0x23, 5, 6, 0),
        immediate(9, 0, 5, 1),
        RETURN,
        0,
    ];
    let code = code(&words);
    let mut registers = Registers::new(&[(4, 4), (6, 9)]);
    let mut host = registers.host(100);
    assert!(!code.run(0, &mut host));
    assert_eq!(host.pc, u64::from(START + 4) as i32 as u64);
    assert_eq!((host.left, host.stalls), (100 - 1 - 10, 0));
    assert_eq!((registers.gpr[5], registers.gpr[6]), (11, 9));
}

#[test]
fn a_float_reaches_the_call_of_its_format_and_function() {
    let (mut own, mut others) = (0, 0);
    for format in (0..8).chain(16..32) {
        for low in 0..64 {
            let word = 0x11 << 26 | format << 21 | 2 << 11 | low;
            let batch = compile(vec![function(&[word, RETURN, 0])], &LAYOUT);
            let mut code = Code::new(&LAYOUT);
            code.add(batch.unwrap());
            let mut registers = Registers::new(&[]);
            let mut host = registers.host(1000);
            host.cop1 = true;
            code.run(0, &mut host);
            let [(named, function, passed)] = host.floats[..] else {
                assert!(host.floats.is_empty());
                // No such format, or left to the interpreter.
                continue;
            };
            assert_eq!(passed, word);
            if named == ANY_FLOAT {
                others += 1;
                continue;
            }
            own += 1;
            assert_eq!(named, format, "{word:#x}");
            match format {
                ..16 => {}
                _ if function == 0x30 => assert!(low >= 0x30, "{word:#x}"),
                _ => assert_eq!(function, low, "{word:#x}"),
            }
        }
    }
    // Four moves with any low bits, and in two formats 11 operations and
    // every comparison, and two conversions of integers.
    assert_eq!(own, 4 * 64 + 2 * (11 + 16) + 2);
    // Compiled code asks for every word of nine formats.
    assert_eq!(own + others, 9 * 64);
}

#[test]
fn a_block_that_could_outlast_the_time_left_does_not_begin() {
    let words = [immediate(9, 4, 5, 7), 0, 0, RETURN, 0];
    let code = code(&words);
    for (left, runs) in [(4, false), (5, true)] {
        let mut registers = Registers::new(&[]);
        registers.fetched.fill(((START & 0x1fff_ffff) >> 5) + 1);
        let mut host = registers.host(left);
        assert_eq!(code.run(0, &mut host), runs);
        assert_eq!(host.left, if runs { 0 } else { left });
    }
}

#[test]
fn control_enters_only_where_a_block_begins() {
    let words = [
        immediate(4, 4, 0, 2), // beq r4, r0, to the fourth word
        0,
        immediate(9, 0, 5, 1),
        immediate(9, 0, 6, 1),
        RETURN,
        0,
    ];
    assert_eq!(entries(&function(&words)), [0, 2, 3]);
    let code = code(&words);
    for index in [1, 4, 5, 6, 0x4000] {
        let mut registers = Registers::new(&[]);
        let mut host = registers.host(100);
        host.pc += 4 * index;
        let pc = host.pc;
        assert!(!code.run(0, &mut host));
        assert_eq!((host.pc, host.left), (pc, 100));
    }
}

#[test]
#[should_panic(expected = "ptr::eq")]
fn code_for_another_layout_is_refused() {
    let mut code = Code::new(&LAYOUT);
    code.add(compile(vec![function(&[RETURN, 0])], &SWAPPED).unwrap());
}

#[test]
#[should_panic(expected = "found ==")]
fn a_host_whose_fields_lie_elsewhere_is_refused() {
    struct Wrong<'a>(Simple<'a>);
    impl<'a> Host<'a> for Wrong<'a> {
        const LAYOUT: &'static Layout = &SWAPPED;
        fn state(&mut self) -> State<'_, 'a> {
            self.0.state()
        }
        fn access<const OPCODE: u32>(&mut self, _: u64, _: u64) -> bool {
            false
        }
        fn line(&mut self, _: u32) -> bool {
            false
        }
        fn float<const FORMAT: u32, const FUNCTION: u32>(&mut self, _: u32, _: u32) -> bool {
            false
        }
        fn divide(&mut self, _: u32) -> bool {
            false
        }
        fn status(&mut self, _: u32, _: u32) -> bool {
            false
        }

        fn cache(&mut self, _: u64, _: u32) -> bool {
            false
        }
    }
    let mut code = Code::new(&SWAPPED);
    code.add(compile(vec![function(&[RETURN, 0])], &SWAPPED).unwrap());
    let mut registers = Registers::new(&[]);
    code.run(0, &mut Wrong(registers.host(100)));
}

#[test]
fn cleared_code_makes_room_for_other_functions() {
    let mut code = code(&[RETURN, 0]);
    assert!(code.bytes() > 0);
    code.clear();
    assert_eq!(code.bytes(), 0);
    let words = [immediate(9, 0, 5, 3), RETURN, 0];
    code.add(compile(vec![function(&words)], &LAYOUT).unwrap());
    let mut registers = Registers::new(&[]);
    assert!(code.run(0, &mut registers.host(100)));
    assert_eq!(registers.gpr[5], 3);
}

#[test]
fn a_function_is_what_control_reaches_without_calls() {
    let call = 0x0c00_0000 | (START + 0x100) >> 2 & 0x03ff_ffff;
    let words = [
        0,
        RETURN, // of the function before
        0,
        immediate(5, 4, 0, 4), // to the last addiu
        0,
        call,
        0,
        RETURN,
        0,
        immediate(9, 0, 2, 1),
        RETURN,
        0,
        immediate(9, 0, 2, 2), // of the function after
    ];
    // The branch goes past the first return.
    let words = {
        let mut words = words;
        words[3] = immediate(5, 4, 0, 5);
        words
    };
    let live = |pc: u32| words.get((pc.wrapping_sub(START) / 4) as usize).copied();
    let at = |index: u32| START + 4 * index;
    assert_eq!(reach(at(3), live), Some(at(3)..at(12)));
    assert_eq!(reach(at(9), live), Some(at(9)..at(12)));
    assert_eq!(reach(at(40), live), None);
    // Mapped code can lie elsewhere beyond its page.
    let nops = |_: u32| Some(0);
    assert_eq!(reach(0x0040_0ff0, nops), Some(0x0040_0ff0..0x0040_1000));
    assert_eq!(reach(0xffff_fff0, nops), None);
}

#[test]
fn a_function_can_have_2047_words() {
    let mut words = vec![0; 2047];
    assert!(compile(vec![function(&words)], &LAYOUT).is_ok());
    words.push(0);
    assert!(compile(vec![function(&words)], &LAYOUT).is_err());
}

#[test]
fn a_layout_beyond_the_host_does_not_fit() {
    let size = size_of::<Simple>();
    assert!(LAYOUT.fits(size));
    for pc in [size - 7, usize::MAX - 7, usize::MAX] {
        assert!(
            !Layout {
                pc,
                ..layout!(false)
            }
            .fits(size)
        );
    }
    assert!(!LAYOUT.fits(4));
}
