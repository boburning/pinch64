// SPDX-License-Identifier: GPL-3.0-or-later

//! Deferred RDP output ([`Machine::set_rdp_deferral`]).
//!
//! The DPC model applies a submission's RDRAM effects within the submitting
//! store. A host that defers them must still apply them before anything can
//! tell the difference. These cases put a guest access on each side of the
//! submission's bound and check where `run` stops, then that deferral
//! leaves every observation, the final RDRAM and the state digest as they
//! are without it. The fake renderer's writes depend only on the commands,
//! in order, as a real renderer's do.

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RdpCapture, RdpOutput, RdpWrite,
    RunReport, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

const T0: u32 = 8; // RDRAM (KSEG1)
const T1: u32 = 9; // DPC registers
const T3: u32 = 11; // scratch value
const COLOR: u32 = 4; // the color image
const TEXTURE: u32 = 5; // the texture image
const SP: u32 = 6; // SP registers

const COLOR_IMAGE: u32 = 0x10_0000;
const TEXTURE_IMAGE: u32 = 0x30_0000;

/// 16-bit color image, 16 pixels wide, at 1 MiB; Z at 2 MiB; scissor
/// ending at line 4. Four rows occupy 128 bytes of each image.
const IMAGES: [[u32; 2]; 3] = [
    [0x3f10_000f, COLOR_IMAGE],
    [0x3e00_0000, 0x0020_0000],
    [0x2d00_0000, 4 << 2],
];
const FILL_RECTANGLE: [u32; 2] = [0x3605_0028, 0x0000_0000];
/// A 16-bit texture image one texel wide at 3 MiB, and a Load Block of
/// 2048 texels: 4 KiB.
const TEXTURE_LOAD: [[u32; 2]; 2] = [[0x3d10_0000, TEXTURE_IMAGE], [0x3300_0000, 0x007f_f000]];

#[derive(Default)]
struct Program {
    words: Vec<u32>,
    next_result: u32,
    /// The next free command doubleword, from RDRAM 0x1000.
    commands: u16,
}

impl Program {
    fn new() -> Self {
        let mut program = Self {
            next_result: 16,
            commands: 0x1000,
            ..Self::default()
        };
        program.lui(T0, 0xa000);
        program.lui(T1, 0xa410);
        program.lui(COLOR, 0xa010);
        program.lui(TEXTURE, 0xa030);
        program.lui(SP, 0xa404);
        program
    }

    fn lui(&mut self, rt: u32, imm: u16) {
        self.words.push(0x3c00_0000 | rt << 16 | u32::from(imm));
    }

    fn li(&mut self, rt: u32, value: u32) {
        self.lui(rt, (value >> 16) as u16);
        self.words
            .push(0x3400_0000 | rt << 21 | rt << 16 | (value & 0xffff));
    }

    /// Index of the next instruction.
    fn here(&self) -> u64 {
        self.words.len() as u64
    }

    /// Store `value`; the store is the instruction at the returned index.
    fn store(&mut self, base: u32, offset: u16, value: u32) -> u64 {
        self.li(T3, value);
        let at = self.here();
        self.words
            .push(0xac00_0000 | base << 21 | T3 << 16 | u32::from(offset));
        at
    }

    /// Load into the next result register; returns the load's index and register.
    fn lw(&mut self, base: u32, offset: u16) -> (u64, u8) {
        let rt = self.next_result;
        self.next_result += 1;
        let at = self.here();
        self.words
            .push(0x8c00_0000 | base << 21 | rt << 16 | u32::from(offset));
        (at, rt as u8)
    }

    /// Write commands to RDRAM and submit them; returns the DPC_END store's index.
    fn submit(&mut self, commands: &[[u32; 2]]) -> u64 {
        let start = self.commands;
        for [high, low] in commands {
            self.store(T0, self.commands, *high);
            self.store(T0, self.commands + 4, *low);
            self.commands += 8;
        }
        self.store(T1, 0x00, u32::from(start));
        self.store(T1, 0x04, u32::from(self.commands))
    }

    fn machine(&self, deferral: bool) -> Machine {
        let mut image = vec![0; 0x1000];
        image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        image.extend(self.words.iter().flat_map(|word| word.to_be_bytes()));
        let mut machine =
            Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY)
                .unwrap();
        assert!(machine.set_rdp_output(RdpOutput::Host));
        machine.set_rdp_deferral(deferral);
        machine
    }
}

/// Writes, for each fill, a word counting fills so far at the next of four
/// words of the color image.
#[derive(Default)]
struct FakeRenderer {
    fills: u32,
}

impl FakeRenderer {
    fn complete(&mut self, machine: &mut Machine) {
        let capture = machine.take_rdp_commands().unwrap();
        let words = self.draw(&capture);
        publish(machine, &words);
    }

    /// The color image words that the captured fills write, by address.
    fn draw(&mut self, capture: &RdpCapture) -> Vec<(u32, [u8; 4])> {
        assert!(!capture.incomplete);
        let mut words = Vec::new();
        for command in capture.commands.iter() {
            if command[0] >> 24 & 0x3f == 0x36 {
                self.fills += 1;
                words.push((COLOR_IMAGE + 4 * (self.fills % 4), self.fills.to_be_bytes()));
            }
        }
        words
    }
}

fn publish(machine: &mut Machine, words: &[(u32, [u8; 4])]) {
    let writes: Vec<_> = words
        .iter()
        .map(|(address, bytes)| RdpWrite {
            address: *address,
            bytes,
        })
        .collect();
    machine.complete_rdp(&writes).unwrap();
}

fn run_once(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    })
}

/// Run the whole program, publishing at each stop and at the end; returns
/// the instruction index at each stop.
fn run(machine: &mut Machine, program: &Program, renderer: &mut FakeRenderer) -> Vec<u64> {
    let budget = program.here();
    let mut retired = 0;
    let mut stops = Vec::new();
    loop {
        let report = run_once(machine, budget - retired);
        retired += report.retired;
        match report.exit {
            ExecutionExit::RdpOutputPending => {
                stops.push(retired);
                renderer.complete(machine);
            }
            ExecutionExit::BudgetExhausted => break,
            exit => panic!("unexpected exit {exit:?} after {retired}"),
        }
    }
    assert_eq!(retired, budget);
    if machine.publish_rdp_output() {
        renderer.complete(machine);
    }
    assert!(!machine.rdp_output_deferred());
    stops
}

fn reg(machine: &Machine, register: u8) -> u32 {
    machine.observe_cpu().register(register).unwrap() as u32
}

/// Without deferral, a draw stops `run` after its submitting store. With it,
/// the guest runs on through an unrelated read and stops before the read of
/// the color image, which then observes the published output.
#[test]
fn a_read_of_the_color_image_waits_for_deferred_output() {
    let mut p = Program::new();
    let mut commands = IMAGES.to_vec();
    commands.push(FILL_RECTANGLE);
    let end = p.submit(&commands);
    let (_, unrelated) = p.lw(T0, 0x3000);
    let (read, color) = p.lw(COLOR, 4);

    let mut immediate = p.machine(false);
    assert_eq!(
        run(&mut immediate, &p, &mut FakeRenderer::default()),
        [end + 1]
    );
    let mut deferred = p.machine(true);
    assert_eq!(run(&mut deferred, &p, &mut FakeRenderer::default()), [read]);
    for machine in [&immediate, &deferred] {
        assert_eq!(reg(machine, unrelated), 0);
        assert_eq!(reg(machine, color), 1);
    }
    assert_eq!(immediate.state_digest(), deferred.state_digest());
}

/// A texture load reads its source when submitted: guest reads of the source
/// continue, but a store to it waits for the load to be published.
#[test]
fn a_store_to_a_loaded_texture_waits_for_deferred_output() {
    let mut p = Program::new();
    p.submit(&TEXTURE_LOAD);
    p.store(T0, 0x3000, 1);
    let (_, texel) = p.lw(TEXTURE, 0x0ffc);
    // The renderer may read a few bytes past the last texel, so the next
    // page is part of the load too.
    let (_, beyond) = p.lw(TEXTURE, 0x2000);
    p.store(TEXTURE, 0x2000, 2);
    let store = p.store(TEXTURE, 0x0ffc, 3);

    let mut deferred = p.machine(true);
    assert_eq!(
        run(&mut deferred, &p, &mut FakeRenderer::default()),
        [store]
    );
    assert_eq!(reg(&deferred, texel), 0);
    assert_eq!(reg(&deferred, beyond), 0);
    let stored = [0x0ffc, 0x2000].map(|offset| {
        deferred
            .observe_bytes(PhysicalAddress(TEXTURE_IMAGE + offset), 4)
            .unwrap()
    });
    assert_eq!(stored, [[0, 0, 0, 3], [0, 0, 0, 2]]);
}

/// SP DMA that would read the color image starts only after publication.
#[test]
fn sp_dma_over_deferred_output_waits_for_it() {
    let mut p = Program::new();
    let mut commands = IMAGES.to_vec();
    commands.push(FILL_RECTANGLE);
    p.submit(&commands);
    p.store(SP, 0x00, 0); // SP_MEM_ADDR: DMEM 0
    p.store(SP, 0x04, 0x20_8000); // SP_DRAM_ADDR: away from the images
    p.store(SP, 0x08, 7); // SP_RD_LEN: one doubleword
    p.store(SP, 0x04, COLOR_IMAGE);
    let start = p.store(SP, 0x08, 7);

    let mut deferred = p.machine(true);
    assert_eq!(
        run(&mut deferred, &p, &mut FakeRenderer::default()),
        [start]
    );
}

/// The scissor clips the sixteen-pixel-wide images at byte 128. Extending
/// it by one quarter-line includes the next row. Shortening it again cannot
/// drop that row from an earlier draw.
#[test]
fn a_store_on_the_same_page_waits_only_when_a_draw_reaches_it() {
    const Z: u32 = 7;
    for plane in [COLOR, Z] {
        let mut p = Program::new();
        p.lui(Z, 0xa020);
        p.submit(&IMAGES);
        p.submit(&[FILL_RECTANGLE]);
        p.store(plane, 128, 42);
        let (_, before) = p.lw(plane, 128);
        p.submit(&[[0x2d00_0000, 17], FILL_RECTANGLE, IMAGES[2]]);
        let hazard = p.store(plane, 128, 73);
        let (_, after) = p.lw(plane, 128);
        let (_, color) = p.lw(COLOR, 8);

        let mut deferred = p.machine(true);
        assert_eq!(
            run(&mut deferred, &p, &mut FakeRenderer::default()),
            [hazard]
        );
        assert_eq!(
            [before, after, color].map(|r| reg(&deferred, r)),
            [42, 73, 2]
        );
        let mut immediate = p.machine(false);
        run(&mut immediate, &p, &mut FakeRenderer::default());
        assert_eq!(deferred.state_digest(), immediate.state_digest());
    }
}

/// SP_RD_LEN and SP_WR_LEN at the image end, both when the draw is
/// submitted and when a transfer is requested over a deferred draw.
#[test]
fn a_dma_abutting_the_image_leaves_the_draw_deferred() {
    for dma in [0x08, 0x0c] {
        for draw_first in [false, true] {
            let mut p = Program::new();
            p.submit(&IMAGES);
            if draw_first {
                p.submit(&[FILL_RECTANGLE]);
            }
            p.store(SP, 0, 0);
            p.store(SP, 4, COLOR_IMAGE + 128);
            p.store(SP, dma, 0xff8);
            if !draw_first {
                p.submit(&[FILL_RECTANGLE]);
            }
            p.lw(COLOR, 128);
            let (read, color) = p.lw(COLOR, 4);

            let mut deferred = p.machine(true);
            assert_eq!(
                run(&mut deferred, &p, &mut FakeRenderer::default()),
                [read],
                "DMA {dma:#x}, draw first {draw_first}"
            );
            assert_eq!(reg(&deferred, color), 1);
            let mut immediate = p.machine(false);
            run(&mut immediate, &p, &mut FakeRenderer::default());
            assert_eq!(deferred.state_digest(), immediate.state_digest());
        }
    }
}

/// Set Other Modes (N64brew RDP Commands rev. 5947) controls the Z image
/// at each draw. A later mode change cannot discard a pending dependency.
#[test]
fn disabled_depth_can_change_until_a_draw_uses_it() {
    const Z: u32 = 7;
    const DISABLED: [u32; 2] = [0xef00_00f0, 0x000f_0044];
    for mode in [0x10, 0x20] {
        // compare only, update only
        let mut p = Program::new();
        p.lui(Z, 0xa020);
        p.submit(&IMAGES);
        p.submit(&[DISABLED]);
        p.submit(&[FILL_RECTANGLE]);
        p.store(Z, 0, 42);
        let (_, old) = p.lw(Z, 0);
        p.submit(&[[0x2f00_00f0, mode], FILL_RECTANGLE, DISABLED]);
        let hazard = p.store(Z, 0, 73);
        // Disabled Z now aliases color. The color read must still wait.
        p.submit(&[[0x3e00_0000, COLOR_IMAGE], FILL_RECTANGLE]);
        let (_, new) = p.lw(Z, 0);
        let (read, color) = p.lw(COLOR, 12);

        let mut deferred = p.machine(true);
        assert_eq!(
            run(&mut deferred, &p, &mut FakeRenderer::default()),
            [hazard, read],
            "mode {mode:#x}"
        );
        assert_eq!([old, new, color].map(|r| reg(&deferred, r)), [42, 73, 3]);
        let mut immediate = p.machine(false);
        run(&mut immediate, &p, &mut FakeRenderer::default());
        assert_eq!(deferred.state_digest(), immediate.state_digest());
    }
}

#[test]
fn disabled_depth_may_overlap_dma_in_either_direction() {
    for dma in [0x08, 0x0c] {
        // SP_RD_LEN, SP_WR_LEN
        let mut p = Program::new();
        p.submit(&IMAGES);
        p.store(SP, 0x00, 0);
        p.store(SP, 0x04, 0x20_0000); // Z plane
        p.store(SP, dma, 0xff8); // keep 4 KiB in flight over DPC_END
        p.submit(&[[0x2f30_0000, 0], FILL_RECTANGLE]);
        // Separate immediate publication at DPC_END from the first hazard.
        p.lw(T0, 0x3000);
        let (read, color) = p.lw(COLOR, 4);

        let mut deferred = p.machine(true);
        assert_eq!(run(&mut deferred, &p, &mut FakeRenderer::default()), [read]);
        assert_eq!(reg(&deferred, color), 1);
        let mut immediate = p.machine(false);
        run(&mut immediate, &p, &mut FakeRenderer::default());
        assert_eq!(deferred.state_digest(), immediate.state_digest());
    }
}

/// A draw submitted while SP DMA still reads its color image cannot wait:
/// the transfer would observe it first.
#[test]
fn a_draw_over_dma_in_flight_is_published_at_once() {
    let mut p = Program::new();
    p.store(SP, 0x00, 0);
    p.store(SP, 0x04, COLOR_IMAGE);
    p.store(SP, 0x08, 0xff8); // SP_RD_LEN: 4 KiB, 1,024 ticks
    let mut commands = IMAGES.to_vec();
    commands.push(FILL_RECTANGLE);
    let end = p.submit(&commands);

    let mut deferred = p.machine(true);
    assert_eq!(
        run(&mut deferred, &p, &mut FakeRenderer::default()),
        [end + 1]
    );
}

/// Several draws batch into one publication, and the guest observes and
/// leaves exactly what it does when each is published at once.
#[test]
fn deferral_preserves_every_observation() {
    let (p, [unrelated, first, last]) = draws_between_accesses();

    let mut immediate = p.machine(false);
    let mut immediate_renderer = FakeRenderer::default();
    assert_eq!(run(&mut immediate, &p, &mut immediate_renderer).len(), 5);
    let mut deferred = p.machine(true);
    let mut deferred_renderer = FakeRenderer::default();
    assert_eq!(
        run(&mut deferred, &p, &mut deferred_renderer).len(),
        2,
        "before each read of the color image; the final store misses the last draw"
    );
    assert_eq!(deferred_renderer.fills, immediate_renderer.fills);
    for register in [unrelated, first, last] {
        assert_eq!(reg(&deferred, register), reg(&immediate, register));
    }
    assert_eq!((reg(&deferred, first), reg(&deferred, last)), (1, 3));
    assert_eq!(
        deferred.observe_bytes(PhysicalAddress(0), 0x40_0000),
        immediate.observe_bytes(PhysicalAddress(0), 0x40_0000)
    );
    assert_eq!(deferred.state_digest(), immediate.state_digest());
}

/// Draws, loads and stores, with reads of the color image and of another page.
fn draws_between_accesses() -> (Program, [u8; 3]) {
    let mut p = Program::new();
    let mut commands = IMAGES.to_vec();
    commands.push(FILL_RECTANGLE);
    p.submit(&commands);
    p.store(T0, 0x3000, 5);
    p.submit(&[FILL_RECTANGLE]);
    p.submit(&TEXTURE_LOAD);
    let (_, unrelated) = p.lw(T0, 0x3000);
    let (_, first) = p.lw(COLOR, 4);
    p.submit(&[FILL_RECTANGLE, FILL_RECTANGLE]);
    p.store(T0, 0x3004, 6);
    let (_, last) = p.lw(COLOR, 0xc);
    p.submit(&[FILL_RECTANGLE]);
    p.store(TEXTURE, 0, 7);
    (p, [unrelated, first, last])
}

/// Once a batch has published, its pages must stop blocking accesses
/// even when another batch is already deferred.
#[test]
fn new_submissions_forget_published_draws_and_texture_loads() {
    let mut p = Program::new();
    let mut draw = IMAGES.to_vec();
    draw.push(FILL_RECTANGLE);
    p.submit(&draw);
    p.submit(&TEXTURE_LOAD);
    let (first_read, first) = p.lw(COLOR, 4);

    // Neither the CPU read nor a texture load from the published color
    // page should force the unrelated loads to publish.
    p.submit(&TEXTURE_LOAD);
    p.submit(&TEXTURE_LOAD);
    let (_, again) = p.lw(COLOR, 4);
    p.submit(&[[0x3d10_0000, COLOR_IMAGE], TEXTURE_LOAD[1]]);
    let store = p.store(TEXTURE, 0, 1);

    // The new draw uses no texture. Only reading its color must wait.
    p.submit(&[FILL_RECTANGLE]);
    p.store(TEXTURE, 0, 2);
    let (last_read, second) = p.lw(COLOR, 8);

    let mut deferred = p.machine(true);
    assert_eq!(
        run(&mut deferred, &p, &mut FakeRenderer::default()),
        [first_read, store, last_read]
    );
    assert_eq!(reg(&deferred, first), 1);
    assert_eq!(reg(&deferred, again), 1);
    assert_eq!(reg(&deferred, second), 2);

    let mut immediate = p.machine(false);
    run(&mut immediate, &p, &mut FakeRenderer::default());
    assert_eq!(deferred.state_digest(), immediate.state_digest());
}

/// A state-only transfer between draws keeps the bounds of a connected
/// color image tight enough to distinguish a read elsewhere on its page.
#[test]
fn an_unrelated_read_can_pass_a_bridged_color_image() {
    let mut p = Program::new();
    let draw = |offset: u32| [[IMAGES[0][0], COLOR_IMAGE + offset], FILL_RECTANGLE];
    // With Z disabled, four rows of 16 RGBA16 pixels cover 128 bytes.
    // The third image bridges the first two, covering 0..384.
    let mut first = vec![IMAGES[2], [0x2f00_0000, 0]];
    for offset in [0, 256, 128] {
        first.extend(draw(offset));
    }
    p.submit(&first);
    p.submit(&[[0x3700_0000, 0]]); // Set Fill Color, no draw.
    // Continue the first image up to 512, with three other images on
    // the page. The word at 2048 is outside all four images.
    let mut next = Vec::new();
    for offset in [384, 768, 1152, 1536] {
        next.extend(draw(offset));
    }
    p.submit(&next);
    let (_, clear) = p.lw(COLOR, 2048);
    let (read, _) = p.lw(COLOR, 12);

    let mut deferred = p.machine(true);
    let report = run_once(&mut deferred, p.here());
    assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
    assert_eq!(report.retired, read);
    assert_eq!(reg(&deferred, clear), 0);
}

/// A later submission's texture load from pages an earlier deferred draw
/// writes needs no publication. The host keeps the two apart by the capture's
/// boundary.
#[test]
fn a_load_of_deferred_draw_output_joins_its_capture() {
    let mut p = Program::new();
    let mut commands = IMAGES.to_vec();
    commands.push(FILL_RECTANGLE);
    p.submit(&commands);
    // Texels 1..=7 of an image declared 8 bytes before the color image, so
    // texels 4..=7 lie in the drawn page.
    p.submit(&[[0x3d10_001f, COLOR_IMAGE - 8], [0x3400_4000, 0x0001_c000]]);
    p.submit(&TEXTURE_LOAD);

    let mut immediate = p.machine(false);
    assert_eq!(
        run(&mut immediate, &p, &mut FakeRenderer::default()).len(),
        3
    );
    let mut deferred = p.machine(true);
    assert_eq!(run(&mut deferred, &p, &mut FakeRenderer::default()), []);
    assert_eq!(deferred.state_digest(), immediate.state_digest());

    let mut machine = p.machine(true);
    run_once(&mut machine, p.here());
    assert!(machine.publish_rdp_output());
    let capture = machine.take_rdp_commands().unwrap();
    let load = commands.len();
    assert_eq!(capture.submission_boundaries, [load, load + 2]);
}

/// Output deferred by an earlier request is published before a request
/// without deferral runs anything, even an unrelated access: such a request
/// would not check later DPC writes against it.
#[test]
fn disabling_deferral_publishes_deferred_output_first() {
    let mut p = Program::new();
    let mut commands = IMAGES.to_vec();
    commands.push(FILL_RECTANGLE);
    let end = p.submit(&commands);
    p.lw(T0, 0x3000);

    let mut machine = p.machine(true);
    let report = run_once(&mut machine, end + 1);
    assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    assert!(machine.rdp_output_deferred());
    machine.set_rdp_deferral(false);
    assert_eq!(
        run_once(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 0,
        }
    );
}

#[test]
fn successive_draws_retain_their_submission_boundary_in_one_capture() {
    let mut p = Program::new();
    let mut first = IMAGES.to_vec();
    first.push(FILL_RECTANGLE);
    p.submit(&first);
    let state = [[0x3700_0000, 0x1122_3344]];
    p.submit(&state);
    p.submit(&[FILL_RECTANGLE]);

    let mut machine = p.machine(true);
    assert_eq!(
        run_once(&mut machine, p.here()).exit,
        ExecutionExit::BudgetExhausted
    );
    assert!(machine.publish_rdp_output());
    let capture = machine.take_rdp_commands().unwrap();
    assert!(!capture.incomplete);
    let next_draw = first.len() + state.len();
    assert_eq!(capture.submission_boundaries, [next_draw]);
    assert_eq!(capture.commands[next_draw], FILL_RECTANGLE);
}

/// A host that takes the deferred commands to draw them can publish them any
/// time later. Wherever it takes them, also when the guest is about to change
/// what they load, the guest observes the same and leaves the same as with
/// immediate publication.
#[test]
fn output_sent_at_any_instruction_preserves_every_observation() {
    let (mut p, observed) = draws_between_accesses();
    p.submit(&TEXTURE_LOAD);
    p.store(TEXTURE, 4, 8);
    p.submit(&[FILL_RECTANGLE]);
    let mut immediate = p.machine(false);
    run(&mut immediate, &p, &mut FakeRenderer::default());

    let immediate_digest = immediate.state_digest();

    let mut sends = 0;
    let mut sends_at_stops = 0;
    for (at, at_stops) in (0..=p.here()).flat_map(|at| [(at, false), (at, true)]) {
        let mut machine = p.machine(true);
        let mut renderer = FakeRenderer::default();
        let mut sent = None;
        let sends_before = sends;
        let mut retired = 0;
        loop {
            if retired == at && sent.is_none() {
                sent = machine
                    .send_rdp_output()
                    .map(|capture| renderer.draw(&capture));
                sends += u32::from(sent.is_some());
                assert_eq!(machine.rdp_output_sent(), sent.is_some());
            }
            let end = if retired < at { at } else { p.here() };
            let report = run_once(&mut machine, end - retired);
            retired += report.retired;
            let finished = match report.exit {
                ExecutionExit::RdpOutputPending => false,
                ExecutionExit::BudgetExhausted if retired < p.here() => continue,
                ExecutionExit::BudgetExhausted => {
                    machine.publish_rdp_output();
                    true
                }
                exit => panic!("unexpected exit {exit:?} after {retired}"),
            };
            if machine.rdp_output_sent() {
                publish(&mut machine, &sent.take().unwrap());
                assert!(!machine.rdp_output_sent());
            }
            if machine.rdp_output_pending() {
                let capture = at_stops.then(|| machine.send_rdp_output()).flatten();
                if let Some(capture) = capture {
                    sent = Some(renderer.draw(&capture));
                    sends_at_stops += 1;
                } else {
                    renderer.complete(&mut machine);
                }
            }
            if finished {
                break;
            }
        }
        for register in observed {
            assert_eq!(reg(&machine, register), reg(&immediate, register), "{at}");
        }
        if sends != sends_before {
            assert_eq!(machine.state_digest(), immediate_digest, "{at}");
        }
    }
    assert!(sends > 20);
    assert!(sends_at_stops > 20);
}

/// A guest about to change what deferred commands load waits only until the
/// host has taken them. Any other access waits for what they write.
#[test]
fn a_change_of_loaded_memory_waits_only_until_the_commands_are_taken() {
    type AddAccess<'a> = &'a dyn Fn(&mut Program) -> u64;
    let dma = |image: u32, register: u16| {
        move |p: &mut Program| {
            p.store(SP, 0x00, 0);
            p.store(SP, 0x04, image);
            p.store(SP, register, 7)
        }
    };
    let accesses: [(&str, bool, AddAccess); 7] = [
        ("texel store", true, &|p| p.store(TEXTURE, 8, 9)),
        ("DMA to texels", true, &dma(TEXTURE_IMAGE, 0x0c)),
        ("load", false, &|p| p.lw(COLOR, 4).0),
        ("store", false, &|p| p.store(COLOR, 8, 9)),
        // The commands load this block of the color image too.
        ("store to a loaded image", false, &|p| p.store(COLOR, 0, 9)),
        ("DMA read", false, &dma(COLOR_IMAGE, 0x08)),
        ("DMA write", false, &dma(COLOR_IMAGE, 0x0c)),
    ];
    for (name, taken, access) in accesses {
        // Earlier commands that are still being drawn come first.
        for earlier in [false, true] {
            let mut p = Program::new();
            let later = [[0x3f10_000f, COLOR_IMAGE + 0x10_8000], FILL_RECTANGLE];
            p.submit(&[&IMAGES[1..], &later].concat());
            let first = p.here();
            let mut commands = vec![[0x3d10_0000, COLOR_IMAGE], [0x3300_0000, 0x0000_3000]];
            commands.extend(TEXTURE_LOAD);
            commands.extend([IMAGES[0], FILL_RECTANGLE]);
            p.submit(&commands);
            let at = access(&mut p);

            let mut machine = p.machine(true);
            assert_eq!(run_once(&mut machine, first).retired, first);
            if earlier {
                machine.send_rdp_output().unwrap();
            }
            let report = run_once(&mut machine, p.here() - first);
            assert_eq!(report.exit, ExecutionExit::RdpOutputPending, "{name}");
            assert_eq!(first + report.retired, at, "{name}");
            if earlier {
                assert!(machine.send_rdp_output().is_none(), "{name}");
                publish(&mut machine, &[]);
                assert!(machine.rdp_output_pending(), "{name}");
            }
            assert_eq!(machine.send_rdp_output().is_some(), taken, "{name}");
            assert_eq!(machine.rdp_output_pending(), !taken, "{name}");
            if !taken {
                publish(&mut machine, &[]);
            }
            let report = run_once(&mut machine, 1);
            assert_eq!(report.exit, ExecutionExit::BudgetExhausted, "{name}");
            assert_eq!(machine.rdp_output_sent(), taken, "{name}");
        }
    }
}

/// After the host has taken a draw and a load, the guest may change what they
/// read but not touch what they write. Publishing them leaves a later draw
/// deferred.
#[test]
fn sent_output_guards_only_what_it_writes() {
    let mut p = Program::new();
    let mut commands = IMAGES.to_vec();
    commands.push(FILL_RECTANGLE);
    p.submit(&commands);
    let taken = p.submit(&TEXTURE_LOAD) + 1;
    p.store(TEXTURE, 0, 7);
    let mut second = vec![[0x3f10_000f, COLOR_IMAGE + 0x1000]];
    second.push(FILL_RECTANGLE);
    let drawn = p.submit(&second) + 1;
    let (read, color) = p.lw(COLOR, 4);
    let (reread, later) = p.lw(COLOR, 0x1008);

    let mut machine = p.machine(true);
    let mut renderer = FakeRenderer::default();
    assert_eq!(run_once(&mut machine, taken).retired, taken);
    let capture = machine.send_rdp_output().unwrap();
    assert_eq!(capture.commands.len(), commands.len() + TEXTURE_LOAD.len());
    let sent = renderer.draw(&capture);
    assert!(machine.send_rdp_output().is_none(), "nothing is left");
    assert_eq!(run_once(&mut machine, drawn - taken).retired, drawn - taken);
    assert!(machine.send_rdp_output().is_none(), "one batch at a time");

    // Drawn in time: the read goes on, and only the later draw is deferred.
    let mut ready = p.machine(true);
    let mut other = FakeRenderer::default();
    run_once(&mut ready, taken);
    let early = other.draw(&ready.send_rdp_output().unwrap());
    run_once(&mut ready, drawn - taken);
    publish(&mut ready, &early);
    assert!(ready.rdp_output_deferred() && !ready.rdp_output_sent());
    let report = run_once(&mut ready, p.here() - drawn);
    assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
    assert_eq!(drawn + report.retired, reread);
    assert_eq!(reg(&ready, color), 1);

    // Not yet: the read stops for what was sent alone. The later draw stays
    // deferred until the guest reads its own image.
    let report = run_once(&mut machine, p.here() - drawn);
    assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
    assert_eq!(drawn + report.retired, read);
    publish(&mut machine, &sent);
    assert!(machine.rdp_output_deferred() && !machine.rdp_output_sent());
    let report = run_once(&mut machine, p.here() - read);
    assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
    assert_eq!(read + report.retired, reread);
    renderer.complete(&mut machine);
    assert_eq!(
        run_once(&mut machine, p.here() - reread).exit,
        ExecutionExit::BudgetExhausted
    );
    assert_eq!((reg(&machine, color), reg(&machine, later)), (1, 0));
}

/// Every kind of guest access that sent output holds back.
/// Later output is deferred at that time and stays so.
#[test]
fn every_access_to_sent_output_waits_for_it_alone() {
    type AddAccess<'a> = &'a dyn Fn(&mut Program) -> u64;
    const LATER: u32 = COLOR_IMAGE + 0x10_0000 + 0x8000;
    let load = |p: &mut Program| p.lw(COLOR, 4).0;
    let store = |p: &mut Program| p.store(COLOR, 8, 9);
    let dma = |register: u16| {
        move |p: &mut Program| {
            p.store(SP, 0x00, 0);
            p.store(SP, 0x04, COLOR_IMAGE);
            p.store(SP, register, 7)
        }
    };
    let fetch = |p: &mut Program| {
        p.store(T1, 0x00, COLOR_IMAGE);
        p.store(T1, 0x04, COLOR_IMAGE + 8)
    };
    let accesses: [(&str, AddAccess); 5] = [
        ("load", &load),
        ("store", &store),
        ("DMA read", &dma(0x08)),
        ("DMA write", &dma(0x0c)),
        ("command fetch", &fetch),
    ];
    for (name, access) in accesses {
        let mut p = Program::new();
        let mut commands = IMAGES.to_vec();
        commands.push(FILL_RECTANGLE);
        let taken = p.submit(&commands) + 1;
        p.submit(&[[0x3f10_000f, LATER], FILL_RECTANGLE]);
        let at = access(&mut p);

        let mut machine = p.machine(true);
        assert_eq!(run_once(&mut machine, taken).retired, taken);
        machine.send_rdp_output().unwrap();
        let report = run_once(&mut machine, p.here() - taken);
        assert_eq!(report.exit, ExecutionExit::RdpOutputPending, "{name}");
        assert_eq!(taken + report.retired, at, "{name}");
        // A renderer that wrote SyncPipe commands.
        publish(&mut machine, &[(COLOR_IMAGE, [0x27, 0, 0, 0])]);
        assert!(machine.rdp_output_deferred(), "{name}");
        let report = run_once(&mut machine, 1);
        assert_eq!(report.exit, ExecutionExit::BudgetExhausted, "{name}");
        // The later draw begins a capture, so it joins no other submission.
        assert!(machine.publish_rdp_output(), "{name}");
        let later = machine.take_rdp_commands().unwrap();
        assert!(later.submission_boundaries.is_empty(), "{name}");
    }
}
