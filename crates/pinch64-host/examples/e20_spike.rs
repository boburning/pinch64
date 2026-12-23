//! E20 bridge spike (#4): run captured SM64 RSP tasks on a machine whose CPU
//! is parked in an authored stub, and compare the RSP/RDP-written RDRAM with
//! an ordinary continuation from the same capture. Research branch only.
//!
//! cargo run --release -p pinch64-host --example e20_spike \
//!   --features rdp,native-rsp,e20-research -- IMAGE FIELDS TASKS

use pinch64_core::{
    ControllerState, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};
use pinch64_host::{CartridgeField, CartridgeSession, RdpDevice, Renderer};
use std::time::Instant;

thread_local!(static STUB_CPU: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) });

/// Calling thread's CPU seconds (CLOCK_THREAD_CPUTIME_ID), so renderer
/// threads are excluded and the reading is not tick-granular.
fn thread_cpu() -> f64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `t` is a valid timespec for the call to fill.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.tv_sec as f64 + t.tv_nsec as f64 * 1e-9
}

const SP_STATUS: u32 = 0xA404_0010;

fn ports() -> [Option<ControllerState>; 4] {
    [Some(ControllerState::default()), None, None, None]
}

fn phys(pc: u64) -> u32 {
    (pc as u32) & 0x1FFF_FFFF
}

/// The store about to clear SP halt, as its value, when the next instruction
/// is one or is a jump whose delay slot is one (both retire in one step).
fn starting_store(m: &Machine) -> Option<u32> {
    let cpu = m.observe_cpu();
    let pc = phys(cpu.pc.0);
    let word = m.observe_word(PhysicalAddress(pc))?;
    let is_jump = matches!(word >> 26, 2 | 3) || (word >> 26 == 0 && matches!(word & 0x3F, 8 | 9));
    let store = if is_jump {
        m.observe_word(PhysicalAddress(pc + 4))?
    } else {
        word
    };
    if store >> 26 != 0x2B {
        return None; // not SW
    }
    let base = ((store >> 21) & 31) as u8;
    let rt = ((store >> 16) & 31) as u8;
    let offset = (store & 0xFFFF) as u16 as i16 as i64;
    let address = (cpu.register(base)? as i64).wrapping_add(offset) as u32;
    let value = cpu.register(rt)? as u32;
    (address == SP_STATUS && value & 1 != 0).then_some(value)
}

/// (address, value) of the SW about to run, if the next instruction is one.
fn next_store(m: &Machine) -> Option<(u32, u32)> {
    let cpu = m.observe_cpu();
    let word = m.observe_word(PhysicalAddress(phys(cpu.pc.0)))?;
    if word >> 26 != 0x2B {
        return None;
    }
    let base = ((word >> 21) & 31) as u8;
    let rt = ((word >> 16) & 31) as u8;
    let offset = (word & 0xFFFF) as u16 as i16 as i64;
    Some((
        (cpu.register(base)? as i64).wrapping_add(offset) as u32,
        cpu.register(rt)? as u32,
    ))
}

fn halted(m: &Machine) -> bool {
    m.e20_sp_status().is_some_and(|s| s & 1 != 0)
}

/// Step until the next task start (state just before the starting store).
/// The first search steps one instruction at a time; later ones stop at the
/// store's PC found by the first.
fn run_to_task_start(s: &mut CartridgeSession, store_pc: &mut Option<VirtualAddress>) -> u32 {
    let mut requests = 0u64;
    loop {
        requests += 1;
        if requests % 50 == 0 {
            eprintln!(
                "searching: {requests} requests, pc {:#x}",
                s.machine().observe_cpu().pc.0
            );
        }
        let known: Option<VirtualAddress> = if std::env::var_os("E20_FAST").is_some() {
            *store_pc
        } else {
            None
        };
        let mut found = None;
        let field = s.e20_run_field_with(ports(), |m, budget| {
            let mut retired = 0;
            loop {
                if retired >= budget {
                    return Some(RunReport {
                        exit: ExecutionExit::BudgetExhausted,
                        retired,
                    });
                }
                if halted(m)
                    && let Some(v) = starting_store(m)
                {
                    found = Some(v);
                    if known.is_none() {
                        eprintln!("store pc {:#x}", m.observe_cpu().pc.0);
                    }
                    return Some(RunReport {
                        exit: ExecutionExit::BudgetExhausted,
                        retired,
                    });
                }
                let r = match known {
                    Some(pc) => {
                        let r = m.run(RunRequest {
                            stop_at: Some(pc),
                            instruction_budget: budget - retired,
                            event_at: m.e20_next_field(),
                        });
                        if matches!(r.exit, ExecutionExit::ReachedPc) {
                            retired += r.retired;
                            if halted(m)
                                && let Some(v) = starting_store(m)
                            {
                                found = Some(v);
                                return Some(RunReport {
                                    exit: ExecutionExit::BudgetExhausted,
                                    retired,
                                });
                            }
                            // Step past the store and keep looking.
                            let r = m.run_to_field(1)?;
                            retired += r.retired;
                            if !matches!(r.exit, ExecutionExit::BudgetExhausted) {
                                return Some(RunReport {
                                    exit: r.exit,
                                    retired,
                                });
                            }
                            continue;
                        }
                        r
                    }
                    None => m.run_to_field(1)?,
                };
                retired += r.retired;
                if !matches!(r.exit, ExecutionExit::BudgetExhausted) {
                    return Some(RunReport {
                        exit: r.exit,
                        retired,
                    });
                }
            }
        });
        if let CartridgeField::Halted(h) = field {
            panic!("halted while capturing: {h:?}");
        }
        if let Some(v) = found {
            if store_pc.is_none() {
                *store_pc = Some(s.machine().observe_cpu().pc);
            }
            return v;
        }
    }
}

/// Ordinary continuation until SP halts again, then to the end of that field.
fn ordinary_arm(s: &mut CartridgeSession) -> (u64, f64, u16, Vec<u8>) {
    let start = Instant::now();
    let mut running = false;
    let mut done_status = 0;
    let mut done_secs = 0.0;
    let mut done_ram = Vec::new();
    let mut done = false;
    let mut fields = 0;
    eprintln!("ordinary arm");
    while !done || fields == 0 {
        let field = s.e20_run_field_with(ports(), |m, budget| {
            let mut retired = 0;
            loop {
                if retired >= budget {
                    return Some(RunReport {
                        exit: ExecutionExit::BudgetExhausted,
                        retired,
                    });
                }
                let before = m.e20_sp_status();
                let r = m.run_to_field(1)?;
                retired += r.retired;
                if std::env::var_os("E20_TRACE").is_some() && m.e20_sp_status() != before {
                    eprintln!(
                        "ordinary sp {:?} -> {:?} at {} pc {:#x}",
                        before,
                        m.e20_sp_status(),
                        m.observe_cpu().time.ticks(),
                        m.observe_cpu().pc.0
                    );
                }
                if !running && !halted(m) {
                    running = true;
                }
                if running && !done && halted(m) {
                    done = true;
                    done_status = m.e20_sp_status().unwrap_or(0);
                    done_ram = m.e20_rdram().to_vec();
                    done_secs = start.elapsed().as_secs_f64();
                }
                if !matches!(r.exit, ExecutionExit::BudgetExhausted) {
                    return Some(RunReport {
                        exit: r.exit,
                        retired,
                    });
                }
            }
        });
        if done && matches!(field, CartridgeField::Field) {
            fields += 1;
        }
        if let CartridgeField::Halted(h) = field {
            panic!("ordinary arm halted: {h:?}");
        }
    }
    (
        s.machine().observe_cpu().time.ticks(),
        done_secs,
        done_status,
        done_ram,
    )
}

/// A device-register access run by the parked CPU (bridge mechanism M1).
#[derive(Clone, Copy)]
enum RegOp {
    Store(u32, u32),
    Load(u32),
}

/// Code area above the 4 MiB SM64 is told about; never synced (contract N1).
const REG_CODE: u32 = 0x007F_0000;
const REG_RESULTS: u32 = 0x007F_8000;

fn lui(rt: u32, v: u32) -> u32 {
    0x3C00_0000 | (rt << 16) | (v >> 16)
}
fn ori(rt: u32, v: u32) -> u32 {
    0x3400_0000 | (rt << 21) | (rt << 16) | (v & 0xFFFF)
}

/// Run `ops` on the parked CPU as uncached straight-line code that ends in a
/// self-branch, and return the loaded words in order with the ticks taken.
fn run_regs(m: &mut Machine, ops: &[RegOp]) -> (Vec<u32>, u64) {
    let mut code = Vec::new();
    let mut loads = 0u32;
    for op in ops {
        match *op {
            RegOp::Store(addr, value) => {
                code.extend([lui(9, addr), ori(9, addr), lui(8, value), ori(8, value)]);
                code.push(0xAD28_0000); // sw t0, 0(t1)
            }
            RegOp::Load(addr) => {
                let slot = 0xA000_0000 | (REG_RESULTS + 4 * loads);
                code.extend([lui(9, addr), ori(9, addr), 0x8D28_0000]); // lw t0, 0(t1)
                code.extend([lui(10, slot), ori(10, slot), 0xAD48_0000]); // sw t0, 0(t2)
                loads += 1;
            }
        }
    }
    let park = 0xA000_0000u32 | (REG_CODE + 4 * code.len() as u32);
    code.extend([0x1000_FFFF, 0]);
    assert!(m.e20_store_words(PhysicalAddress(REG_CODE), &code));
    m.e20_park(VirtualAddress(0xFFFF_FFFF_A000_0000 | u64::from(REG_CODE)));
    let t0 = m.observe_cpu().time.ticks();
    let park = VirtualAddress(0xFFFF_FFFF_0000_0000 | u64::from(park));
    let r = m.run(RunRequest {
        stop_at: Some(park),
        instruction_budget: 10_000,
        event_at: None,
    });
    assert!(matches!(r.exit, ExecutionExit::ReachedPc), "{:?}", r.exit);
    let ram = m.e20_rdram();
    let out = (0..loads as usize)
        .map(|i| {
            let a = REG_RESULTS as usize + 4 * i;
            u32::from_be_bytes(ram[a..a + 4].try_into().unwrap())
        })
        .collect();
    (out, m.observe_cpu().time.ticks() - t0)
}

/// Advance machine time with the CPU parked in a cached self-branch.
fn advance_parked(m: &mut Machine, ticks: u64) {
    let park = REG_CODE + 0x4000;
    assert!(m.e20_store_words(PhysicalAddress(park), &[0x1000_FFFF, 0]));
    m.e20_park(VirtualAddress(0xFFFF_FFFF_8000_0000 | u64::from(park)));
    let end = m.observe_cpu().time.ticks() + ticks;
    while m.observe_cpu().time.ticks() < end {
        let now = m.observe_cpu().time.ticks();
        m.run(RunRequest {
            stop_at: None,
            instruction_budget: u64::MAX / 4,
            event_at: Some(pinch64_core::GuestTime::from_ticks((now + 20_000).min(end))),
        });
    }
}

/// Bridge register check: interrupt acknowledge, VI origin and an AI buffer
/// through the parked CPU, after a completed task.
fn register_check(m: &mut Machine) {
    const MI_INTR: u32 = 0xA430_0008;
    const SP_STATUS: u32 = 0xA404_0010;
    const VI_ORIGIN: u32 = 0xA440_0004;
    const VI_CURRENT: u32 = 0xA440_0010;
    const AI_DRAM: u32 = 0xA450_0000;
    const AI_LEN: u32 = 0xA450_0004;
    const AI_STATUS: u32 = 0xA450_000C;
    use RegOp::*;
    println!("rdram_bytes={}", m.e20_rdram().len());
    let (v, t) = run_regs(m, &[Load(MI_INTR), Store(SP_STATUS, 0x8), Load(MI_INTR)]);
    println!(
        "sp_ack: mi_intr_before={:#x} after={:#x} ticks={t}",
        v[0], v[1]
    );
    let (v, t) = run_regs(m, &[Load(VI_ORIGIN)]);
    let old = v[0];
    let (w, t2) = run_regs(
        m,
        &[
            Store(VI_ORIGIN, 0x0070_0000),
            Load(VI_ORIGIN),
            Store(VI_ORIGIN, old),
            Load(VI_ORIGIN),
        ],
    );
    println!(
        "vi_origin: old={old:#x} written_readback={:#x} restored={:#x} ticks={}",
        w[0],
        w[1],
        t + t2
    );
    // A silent 4 KiB AI buffer in the unsynced area.
    let (v, t) = run_regs(
        m,
        &[
            Load(AI_STATUS),
            Load(AI_LEN),
            Store(AI_DRAM, 0x0070_0000),
            Store(AI_LEN, 0x1000),
            Load(AI_LEN),
            Load(AI_STATUS),
        ],
    );
    println!(
        "ai_buffer: status_before={:#x} len_before={:#x} len_after={:#x} status_after={:#x} ticks={t}",
        v[0], v[1], v[2], v[3]
    );
    advance_parked(m, 1_600_000);
    let (v, _) = run_regs(
        m,
        &[
            Load(MI_INTR),
            Load(AI_LEN),
            Store(AI_STATUS, 0),
            Store(VI_CURRENT, 0),
            Load(MI_INTR),
        ],
    );
    println!(
        "after_one_field_parked: mi_intr={:#x} ai_len={:#x} mi_intr_after_ai_vi_ack={:#x}",
        v[0], v[1], v[2]
    );
}

fn stub_words(value: u32) -> Vec<u32> {
    vec![
        0x3C09_A404,                    // lui  t1, 0xA404
        0x3C08_0000 | (value >> 16),    // lui  t0, hi(value)
        0x3508_0000 | (value & 0xFFFF), // ori  t0, t0, lo(value)
        0xAD28_0010,                    // sw   t0, 0x10(t1)   SP_STATUS
        0x1000_FFFF,                    // park: beq zero, zero, park
        0x0000_0000,                    // nop
    ]
}

/// Stub continuation: park the CPU in a cached self-branch after starting the
/// task, advance machine time in slices until SP halts, finish one request.
fn stub_arm(s: &mut CartridgeSession, value: u32, stub: u32) -> (u64, f64, u64, u16, Vec<u8>) {
    const SLICE: u64 = 20_000;
    let words = stub_words(value);
    let m = s.e20_machine_mut();
    assert!(m.e20_store_words(PhysicalAddress(stub), &words));
    m.e20_park(VirtualAddress(0xFFFF_FFFF_8000_0000 | u64::from(stub)));
    if std::env::var_os("E20_REPEAT").is_none() {
        eprintln!("stub arm");
    }
    let start = Instant::now();
    let cpu0 = thread_cpu();
    let mut reached = false;
    let mut reached_secs = 0.0;
    let mut reached_status = 0;
    let mut reached_ram = Vec::new();
    let mut retired_total = 0;
    let mut extra = 0;
    while !reached || extra == 0 {
        let field = s.e20_run_field_with(ports(), |m, budget| {
            let mut retired = 0;
            loop {
                let now = m.observe_cpu().time.ticks();
                let next = m.e20_next_field();
                let slice = pinch64_core::GuestTime::from_ticks(now + SLICE);
                let event_at = match next {
                    Some(n) if n.ticks() <= slice.ticks() => Some(n),
                    _ => Some(slice),
                };
                let r = m.run(RunRequest {
                    stop_at: None,
                    instruction_budget: budget - retired,
                    event_at,
                });
                retired += r.retired;
                retired_total += r.retired;
                if !reached && halted(m) && m.observe_cpu().time.ticks() > now {
                    reached = true;
                    reached_secs = start.elapsed().as_secs_f64();
                    STUB_CPU.with(|c| c.set(c.get() + thread_cpu() - cpu0));
                    reached_status = m.e20_sp_status().unwrap_or(0);
                    reached_ram = m.e20_rdram().to_vec();
                    return Some(RunReport {
                        exit: ExecutionExit::BudgetExhausted,
                        retired,
                    });
                }
                match r.exit {
                    ExecutionExit::EventDue { at } if next.is_some_and(|n| n == at) => {
                        return Some(RunReport {
                            exit: r.exit,
                            retired,
                        });
                    }
                    ExecutionExit::EventDue { .. } => continue,
                    _ => {
                        return Some(RunReport {
                            exit: r.exit,
                            retired,
                        });
                    }
                }
            }
        });
        if reached {
            extra += 1;
        }
        if let CartridgeField::Halted(h) = field {
            panic!("stub arm halted: {h:?}");
        }
    }
    (
        s.machine().observe_cpu().time.ticks(),
        reached_secs,
        retired_total,
        reached_status,
        reached_ram,
    )
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let image = std::fs::read(&args[1]).expect("image");
    let fields: u32 = args[2].parse().unwrap();
    let tasks: u32 = args[3].parse().unwrap();
    // E20_EXP: 8 MiB of RDRAM, as the N1 machine has (contract N1).
    let hardware = pinch64_host::LaunchHardware {
        expansion_pak: std::env::var_os("E20_EXP").is_some(),
        ..Default::default()
    };
    let mut s = CartridgeSession::boot_with_hardware(image, None, hardware).expect("boot");
    s.set_native_rsp(true);
    let renderer = Renderer::scaled(
        RdpDevice::Own,
        std::env::var_os("E20_EXP").is_some(),
        pinch64_host::RenderScale::Native,
    )
    .expect("renderer");
    assert!(s.attach_renderer(renderer));
    for _ in 0..fields {
        s.run_field(ControllerState::default());
    }
    eprintln!("booted {fields} fields");
    if let Some(n) = std::env::var("E20_ORDINARY")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
    {
        // Ordinary-player main-thread cost per field after the boot window.
        let cpu0 = thread_cpu();
        for _ in 0..n {
            s.run_field(ControllerState::default());
        }
        println!(
            "ordinary main_thread_ms_per_field={:.3} over {n}",
            (thread_cpu() - cpu0) * 1e3 / f64::from(n)
        );
        return;
    }
    let mut store_pc = None;
    for task in 0..tasks {
        let value = run_to_task_start(&mut s, &mut store_pc);
        let capture = s.snapshot().expect("snapshot");
        let t0 = s.machine().observe_cpu().time.ticks();
        let task_type = s
            .machine()
            .e20_sp_word(PhysicalAddress(0x0400_0FC0))
            .unwrap_or(0);
        let base = s.machine().e20_rdram().to_vec();
        let stub = (0x400u32..0x10_0000)
            .step_by(64)
            .find(|a| base[*a as usize..*a as usize + 64].iter().all(|b| *b == 0))
            .expect("a zero area for the stub");

        if std::env::var_os("E20_REGS").is_some() && task_type == 1 {
            let (_, _, _, status, _) = stub_arm(&mut s, value, stub);
            println!("task {task}: graphics task halted, sp_status={status:#x}");
            register_check(s.e20_machine_mut());
            return;
        }
        if let Some(n) = std::env::var("E20_REPEAT")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
        {
            // Profiling aid: only the stub arm, repeated from the capture.
            let cpu0 = thread_cpu();
            STUB_CPU.with(|c| c.set(0.0));
            let mut ticks = 0;
            let mut arm = 0.0;
            for _ in 0..n {
                s.restore(&capture).expect("restore");
                let c = thread_cpu();
                ticks = stub_arm(&mut s, value, stub).0 - t0;
                arm += thread_cpu() - c;
            }
            println!(
                "task {task}: at={t0} type={task_type} repeat={n} stub_ticks={ticks} to_halt_ms={:.3} arm_through_next_field_ms={:.3} with_restore_ms={:.3}",
                STUB_CPU.with(|c| c.get()) * 1e3 / f64::from(n),
                arm * 1e3 / f64::from(n),
                (thread_cpu() - cpu0) * 1e3 / f64::from(n)
            );
            s.restore(&capture).expect("restore");
            s.e20_run_field_with(ports(), |m, _| m.run_to_field(1));
            continue;
        }
        let (ticks_a, secs_a, status_a, ordinary) = ordinary_arm(&mut s);
        s.restore(&capture).expect("restore");
        let (ticks_b, secs_b, retired_b, status_b, stubbed) = stub_arm(&mut s, value, stub);

        let mut written = 0usize;
        let mut mismatched = 0usize;
        let mut cpu_only = 0usize;
        for i in 0..base.len() {
            let stub_range = (stub as usize..stub as usize + 24).contains(&i);
            if stubbed[i] != base[i] && !stub_range {
                written += 1;
                if ordinary[i] != stubbed[i] {
                    mismatched += 1;
                }
            } else if ordinary[i] != base[i] && !stub_range {
                cpu_only += 1;
            }
        }
        println!(
            "task {task}: type={task_type} status_value={value:#x} stub={stub:#x} status_at_halt_ordinary={status_a:#x} status_at_halt_stub={status_b:#x} rsp_rdp_written_bytes={written} mismatched={mismatched} other_changed_in_ordinary={cpu_only} ordinary_ticks={} stub_ticks={} ordinary_s={secs_a:.3} stub_s={secs_b:.3} stub_retired={retired_b}",
            ticks_a - t0,
            ticks_b - t0
        );
        // Continue the ordinary game from the capture for the next task.
        s.restore(&capture).expect("restore");
        // Step just past the starting store and search for the next start.
        s.e20_run_field_with(ports(), |m, _| {
            m.run_to_field(1).map(|r| RunReport {
                exit: if matches!(r.exit, ExecutionExit::BudgetExhausted) {
                    ExecutionExit::BudgetExhausted
                } else {
                    r.exit
                },
                retired: r.retired,
            })
        });
    }
}
