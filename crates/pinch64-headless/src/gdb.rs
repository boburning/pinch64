// SPDX-License-Identifier: GPL-3.0-or-later

//! `cartridge gdb`: a minimal GDB remote serial protocol stub on the
//! reference machine, for one client on a loopback address.
//!
//! It offers what the stepping and breakpoint contract in
//! `docs/REFERENCE_DIAGNOSTICS.md` qualifies: register and RAM reads that
//! never advance the guest, single steps, continue, software breakpoints
//! kept by the stub (the guest's memory is never written) and Ctrl-C.
//! Anything else is refused with an error or an empty, unsupported reply.

use std::collections::BTreeSet;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::ExitCode;

use pinch64_core::{ExecutionExit, Machine, PhysicalAddress, RunRequest, VirtualAddress};

/// Instructions between checks for a Ctrl-C from the client.
const SLICE: u64 = 100_000;
/// The largest memory read answered in one packet.
const MAX_READ: usize = 0x800;
const SIGINT: u8 = 2;
const SIGILL: u8 = 4;
const SIGTRAP: u8 = 5;
const SIGABRT: u8 = 6;
const SIGFPE: u8 = 8;
const SIGSEGV: u8 = 11;

/// GDB's MIPS register numbers, with 64-bit registers throughout.
const TARGET_XML: &str = r#"<?xml version="1.0"?>
<!DOCTYPE target SYSTEM "gdb-target.dtd">
<target version="1.0">
  <architecture>mips:4000</architecture>
  <feature name="org.gnu.gdb.mips.cpu">
    <reg name="r0" bitsize="64" regnum="0"/>
    <reg name="r1" bitsize="64"/>
    <reg name="r2" bitsize="64"/>
    <reg name="r3" bitsize="64"/>
    <reg name="r4" bitsize="64"/>
    <reg name="r5" bitsize="64"/>
    <reg name="r6" bitsize="64"/>
    <reg name="r7" bitsize="64"/>
    <reg name="r8" bitsize="64"/>
    <reg name="r9" bitsize="64"/>
    <reg name="r10" bitsize="64"/>
    <reg name="r11" bitsize="64"/>
    <reg name="r12" bitsize="64"/>
    <reg name="r13" bitsize="64"/>
    <reg name="r14" bitsize="64"/>
    <reg name="r15" bitsize="64"/>
    <reg name="r16" bitsize="64"/>
    <reg name="r17" bitsize="64"/>
    <reg name="r18" bitsize="64"/>
    <reg name="r19" bitsize="64"/>
    <reg name="r20" bitsize="64"/>
    <reg name="r21" bitsize="64"/>
    <reg name="r22" bitsize="64"/>
    <reg name="r23" bitsize="64"/>
    <reg name="r24" bitsize="64"/>
    <reg name="r25" bitsize="64"/>
    <reg name="r26" bitsize="64"/>
    <reg name="r27" bitsize="64"/>
    <reg name="r28" bitsize="64"/>
    <reg name="r29" bitsize="64"/>
    <reg name="r30" bitsize="64"/>
    <reg name="r31" bitsize="64"/>
    <reg name="lo" bitsize="64" regnum="33"/>
    <reg name="hi" bitsize="64" regnum="34"/>
    <reg name="pc" bitsize="64" regnum="37"/>
  </feature>
  <feature name="org.gnu.gdb.mips.cp0">
    <reg name="status" bitsize="64" regnum="32"/>
    <reg name="badvaddr" bitsize="64" regnum="35"/>
    <reg name="cause" bitsize="64" regnum="36"/>
  </feature>
  <feature name="org.gnu.gdb.mips.fpu">
    <reg name="f0" bitsize="64" type="ieee_double" regnum="38"/>
    <reg name="f1" bitsize="64" type="ieee_double"/>
    <reg name="f2" bitsize="64" type="ieee_double"/>
    <reg name="f3" bitsize="64" type="ieee_double"/>
    <reg name="f4" bitsize="64" type="ieee_double"/>
    <reg name="f5" bitsize="64" type="ieee_double"/>
    <reg name="f6" bitsize="64" type="ieee_double"/>
    <reg name="f7" bitsize="64" type="ieee_double"/>
    <reg name="f8" bitsize="64" type="ieee_double"/>
    <reg name="f9" bitsize="64" type="ieee_double"/>
    <reg name="f10" bitsize="64" type="ieee_double"/>
    <reg name="f11" bitsize="64" type="ieee_double"/>
    <reg name="f12" bitsize="64" type="ieee_double"/>
    <reg name="f13" bitsize="64" type="ieee_double"/>
    <reg name="f14" bitsize="64" type="ieee_double"/>
    <reg name="f15" bitsize="64" type="ieee_double"/>
    <reg name="f16" bitsize="64" type="ieee_double"/>
    <reg name="f17" bitsize="64" type="ieee_double"/>
    <reg name="f18" bitsize="64" type="ieee_double"/>
    <reg name="f19" bitsize="64" type="ieee_double"/>
    <reg name="f20" bitsize="64" type="ieee_double"/>
    <reg name="f21" bitsize="64" type="ieee_double"/>
    <reg name="f22" bitsize="64" type="ieee_double"/>
    <reg name="f23" bitsize="64" type="ieee_double"/>
    <reg name="f24" bitsize="64" type="ieee_double"/>
    <reg name="f25" bitsize="64" type="ieee_double"/>
    <reg name="f26" bitsize="64" type="ieee_double"/>
    <reg name="f27" bitsize="64" type="ieee_double"/>
    <reg name="f28" bitsize="64" type="ieee_double"/>
    <reg name="f29" bitsize="64" type="ieee_double"/>
    <reg name="f30" bitsize="64" type="ieee_double"/>
    <reg name="f31" bitsize="64" type="ieee_double"/>
    <reg name="fcsr" bitsize="64" group="float"/>
    <reg name="fir" bitsize="64" group="float"/>
  </feature>
</target>
"#;

/// Registers in GDB's MIPS numbering: 32 GPRs, status, lo, hi, badvaddr,
/// cause, pc, 32 FPRs, fcsr and fir.
const REGISTERS: usize = 72;

/// Serve one client on `listen`, which must be a loopback address.
pub fn serve(machine: Machine, listen: SocketAddr) -> Result<ExitCode, String> {
    if !listen.ip().is_loopback() {
        return Err(format!(
            "--listen {listen}: only a loopback address is accepted"
        ));
    }
    let listener =
        TcpListener::bind(listen).map_err(|error| format!("--listen {listen}: {error}"))?;
    let bound = listener
        .local_addr()
        .map_err(|error| format!("--listen {listen}: {error}"))?;
    // Tests and scripts read the port from here when they ask for port 0.
    eprintln!("Listening on {bound}");
    let (stream, _) = listener
        .accept()
        .map_err(|error| format!("--listen {bound}: {error}"))?;
    drop(listener);
    let mut session = Session {
        machine,
        stream,
        breakpoints: BTreeSet::new(),
        buffer: Vec::new(),
    };
    match session.run() {
        // A client may leave at any point, including while a reply is on
        // its way.
        Err(error)
            if !matches!(
                error.kind(),
                ErrorKind::BrokenPipe
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::UnexpectedEof
            ) =>
        {
            Err(format!("GDB connection: {error}"))
        }
        _ => Ok(ExitCode::SUCCESS),
    }
}

struct Session {
    machine: Machine,
    stream: TcpStream,
    /// Software breakpoints, as sign-extended virtual addresses.
    breakpoints: BTreeSet<u64>,
    /// Bytes received but not yet parsed.
    buffer: Vec<u8>,
}

enum Incoming {
    Packet(Vec<u8>),
    Interrupt,
    Closed,
}

impl Session {
    fn run(&mut self) -> std::io::Result<()> {
        loop {
            let packet = match self.receive()? {
                Incoming::Packet(packet) => packet,
                // A Ctrl-C while stopped asks for nothing new.
                Incoming::Interrupt => continue,
                Incoming::Closed => return Ok(()),
            };
            let text = String::from_utf8_lossy(&packet).into_owned();
            match text.as_bytes().first() {
                Some(b'k') => return Ok(()),
                Some(b'D') => {
                    self.send("OK")?;
                    return Ok(());
                }
                _ => {}
            }
            // A client that leaves while the guest runs ends the session
            // the same way as one that leaves while it is stopped.
            let Some(reply) = self.answer(&text)? else {
                return Ok(());
            };
            self.send(&reply)?;
        }
    }

    /// The reply to one packet, or `None` if the client left while the
    /// guest ran.
    fn answer(&mut self, packet: &str) -> std::io::Result<Option<String>> {
        Ok(Some(match packet {
            "?" => stop(SIGTRAP),
            "g" => self.registers(),
            // A signal passed back to the target means nothing to the
            // guest, which has already taken its exception.
            _ if packet == "s" || packet.starts_with('S') => self.step(),
            _ if packet == "c" || packet.starts_with('C') => return self.resume(),
            "qAttached" => "1".into(),
            "qC" | "qfThreadInfo" | "qsThreadInfo" | "qOffsets" | "vCont?" => String::new(),
            _ if packet.starts_with("qSupported") => {
                "PacketSize=1000;qXfer:features:read+;swbreak+".into()
            }
            _ if packet.starts_with("qXfer:features:read:target.xml:") => {
                xfer(&packet["qXfer:features:read:target.xml:".len()..])
            }
            _ if packet.starts_with('H') => "OK".into(),
            _ if packet.starts_with('p') => self.register_packet(&packet[1..]),
            _ if packet.starts_with('m') => self.memory(&packet[1..]),
            _ if packet.starts_with("Z0,") => self.breakpoint(&packet[3..], true),
            _ if packet.starts_with("z0,") => self.breakpoint(&packet[3..], false),
            // Writes to registers or memory would change the guest.
            _ if matches!(packet.as_bytes().first(), Some(b'G' | b'P' | b'M' | b'X')) => {
                "E01".into()
            }
            _ => String::new(),
        }))
    }

    fn registers(&self) -> String {
        (0..REGISTERS).map(|index| self.register(index)).collect()
    }

    fn register_packet(&self, number: &str) -> String {
        match usize::from_str_radix(number, 16) {
            Ok(index) if index < REGISTERS => self.register(index),
            _ => "E01".into(),
        }
    }

    /// One register as 16 big-endian hex digits, or `x` digits when the
    /// stub cannot read it.
    fn register(&self, index: usize) -> String {
        let cpu = self.machine.observe_cpu();
        let debug = self.machine.debug_registers();
        let value = match index {
            0..32 => cpu.register(index as u8),
            32 => debug.status.map(u64::from),
            33 => Some(debug.lo),
            34 => Some(debug.hi),
            35 => debug.bad_vaddr.map(|address| address.0),
            36 => debug.cause.map(u64::from),
            37 => Some(cpu.pc.0),
            // FPRs, fcsr and fir are not observable yet.
            _ => None,
        };
        value.map_or_else(|| "x".repeat(16), |value| format!("{value:016x}"))
    }

    /// RAM through KSEG0 or KSEG1, read without a CPU access.
    fn memory(&self, arguments: &str) -> String {
        let Some((address, length)) = arguments.split_once(',') else {
            return "E01".into();
        };
        let (Ok(address), Ok(length)) = (
            u64::from_str_radix(address, 16),
            usize::from_str_radix(length, 16),
        ) else {
            return "E01".into();
        };
        let mut bytes = String::new();
        for offset in 0..length.min(MAX_READ) {
            let Some(byte) = unmapped(address.wrapping_add(offset as u64))
                .and_then(|physical| self.machine.observe_bytes(physical, 1))
            else {
                break;
            };
            bytes += &format!("{:02x}", byte[0]);
        }
        if bytes.is_empty() && length > 0 {
            return "E14".into();
        }
        bytes
    }

    fn breakpoint(&mut self, arguments: &str, insert: bool) -> String {
        let Some(Ok(address)) = arguments
            .split(',')
            .next()
            .map(|address| u64::from_str_radix(address, 16))
        else {
            return "E01".into();
        };
        let address = sign_extend(address);
        if insert {
            self.breakpoints.insert(address);
        } else {
            self.breakpoints.remove(&address);
        }
        "OK".into()
    }

    fn step(&mut self) -> String {
        let report = self.machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        self.forward_output();
        stop_for(report.exit, false)
    }

    /// Copy the guest's IS-Viewer text to stdout as it appears.
    fn forward_output(&mut self) {
        let output = self.machine.take_is_viewer_output();
        if !output.bytes.is_empty() {
            let mut stdout = std::io::stdout().lock();
            // The client session matters more than a closed stdout.
            let _ = stdout
                .write_all(&output.bytes)
                .and_then(|()| stdout.flush());
        }
    }

    /// Run until a breakpoint, a guest exception delivery, an unsupported
    /// stop or a Ctrl-C.
    fn resume(&mut self) -> std::io::Result<Option<String>> {
        // A stop at the current PC retires nothing, so step off it first.
        if self.breakpoints.contains(&self.machine.observe_cpu().pc.0) {
            let report = self.machine.run(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: None,
            });
            self.forward_output();
            // The guest handles its own interrupts, as below.
            if !matches!(
                report.exit,
                ExecutionExit::BudgetExhausted | ExecutionExit::InterruptDelivered
            ) {
                return Ok(Some(stop_for(report.exit, false)));
            }
            // The next instruction may be another breakpoint.
            if self.breakpoints.contains(&self.machine.observe_cpu().pc.0) {
                return Ok(Some(stop_for(ExecutionExit::ReachedPc, true)));
            }
        }
        loop {
            // One breakpoint can be the request's stop. With more, each
            // instruction is a request of its own.
            let (stop_at, budget) = match self.breakpoints.len() {
                0 => (None, SLICE),
                1 => (
                    self.breakpoints.first().map(|&pc| VirtualAddress(pc)),
                    SLICE,
                ),
                _ => (None, 1),
            };
            let mut retired = 0;
            while retired < SLICE {
                let report = self.machine.run(RunRequest {
                    stop_at,
                    instruction_budget: budget,
                    event_at: None,
                });
                retired += report.retired.max(1);
                self.forward_output();
                // The guest handles its own interrupts.
                if !matches!(
                    report.exit,
                    ExecutionExit::BudgetExhausted | ExecutionExit::InterruptDelivered
                ) {
                    return Ok(Some(stop_for(report.exit, true)));
                }
                if self.breakpoints.contains(&self.machine.observe_cpu().pc.0) {
                    return Ok(Some(stop_for(ExecutionExit::ReachedPc, true)));
                }
            }
            match self.interrupted()? {
                Some(true) => return Ok(Some(stop(SIGINT))),
                Some(false) => {}
                None => return Ok(None),
            }
        }
    }

    /// Whether the client sent Ctrl-C, without waiting, or `None` if it
    /// closed the connection.
    fn interrupted(&mut self) -> std::io::Result<Option<bool>> {
        // A Ctrl-C can arrive in the same read as the packet that started
        // the run, ahead of any later packet.
        let pending = self
            .buffer
            .iter()
            .position(|&byte| byte == b'$')
            .unwrap_or(self.buffer.len());
        if let Some(at) = self.buffer[..pending].iter().position(|&byte| byte == 0x03) {
            self.buffer.remove(at);
            return Ok(Some(true));
        }
        self.stream.set_nonblocking(true)?;
        let mut chunk = [0; 256];
        let read = self.stream.read(&mut chunk);
        self.stream.set_nonblocking(false)?;
        match read {
            Ok(0) => Ok(None),
            Ok(count) => {
                let interrupt = chunk[..count].contains(&0x03);
                self.buffer
                    .extend(chunk[..count].iter().filter(|&&byte| byte != 0x03));
                Ok(Some(interrupt))
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(Some(false)),
            Err(error) => Err(error),
        }
    }

    fn receive(&mut self) -> std::io::Result<Incoming> {
        loop {
            // Drop acknowledgements and noise before a packet.
            while let Some(&byte) = self.buffer.first() {
                match byte {
                    b'$' => break,
                    0x03 => {
                        self.buffer.remove(0);
                        return Ok(Incoming::Interrupt);
                    }
                    _ => {
                        self.buffer.remove(0);
                    }
                }
            }
            if let Some(end) = self.buffer.iter().position(|&byte| byte == b'#')
                && self.buffer.len() >= end + 3
            {
                let body = self.buffer[1..end].to_vec();
                let sum = std::str::from_utf8(&self.buffer[end + 1..end + 3])
                    .ok()
                    .and_then(|text| u8::from_str_radix(text, 16).ok());
                self.buffer.drain(..end + 3);
                let valid = sum == Some(checksum(&body));
                self.stream.write_all(if valid { b"+" } else { b"-" })?;
                if valid {
                    return Ok(Incoming::Packet(unescape(&body)));
                }
                continue;
            }
            let mut chunk = [0; 4096];
            let count = self.stream.read(&mut chunk)?;
            if count == 0 {
                return Ok(Incoming::Closed);
            }
            self.buffer.extend_from_slice(&chunk[..count]);
        }
    }

    fn send(&mut self, reply: &str) -> std::io::Result<()> {
        let mut body = Vec::with_capacity(reply.len());
        for &byte in reply.as_bytes() {
            if matches!(byte, b'#' | b'$' | b'}' | b'*') {
                body.extend([b'}', byte ^ 0x20]);
            } else {
                body.push(byte);
            }
        }
        let mut packet = Vec::with_capacity(body.len() + 4);
        packet.push(b'$');
        packet.extend_from_slice(&body);
        packet.extend(format!("#{:02x}", checksum(&body)).bytes());
        loop {
            self.stream.write_all(&packet)?;
            // Wait for the acknowledgement; resend on a NAK.
            let mut ack = [0; 1];
            loop {
                if self.stream.read(&mut ack)? == 0 {
                    return Err(ErrorKind::UnexpectedEof.into());
                }
                match ack[0] {
                    b'+' => return Ok(()),
                    b'-' => break,
                    0x03 => {}
                    other => self.buffer.push(other),
                }
            }
        }
    }
}

/// The stop reply for an execution exit. A delivered guest exception stops
/// the client before the guest's handler runs.
fn stop_for(exit: ExecutionExit, breakpoint: bool) -> String {
    match exit {
        ExecutionExit::ReachedPc if breakpoint => format!("T{SIGTRAP:02x}swbreak:;"),
        // A step that delivers an interrupt stops on the vector.
        ExecutionExit::ReachedPc
        | ExecutionExit::BudgetExhausted
        | ExecutionExit::InterruptDelivered => stop(SIGTRAP),
        ExecutionExit::TlbFaultDelivered { .. }
        | ExecutionExit::AddressErrorDelivered { .. }
        | ExecutionExit::WatchpointDelivered { .. } => stop(SIGSEGV),
        ExecutionExit::ReservedInstructionDelivered { .. }
        | ExecutionExit::Cop0UnusableDelivered
        | ExecutionExit::Cop1UnusableDelivered
        | ExecutionExit::Cop2UnusableDelivered => stop(SIGILL),
        ExecutionExit::ArithmeticOverflowDelivered
        | ExecutionExit::FloatingPointExceptionDelivered => stop(SIGFPE),
        ExecutionExit::SoftwareExceptionDelivered { .. } => stop(SIGTRAP),
        _ => stop(SIGABRT),
    }
}

fn stop(signal: u8) -> String {
    format!("S{signal:02x}")
}

fn xfer(arguments: &str) -> String {
    let Some((offset, length)) = arguments.split_once(',') else {
        return "E01".into();
    };
    let (Ok(offset), Ok(length)) = (
        usize::from_str_radix(offset, 16),
        usize::from_str_radix(length, 16),
    ) else {
        return "E01".into();
    };
    let rest = TARGET_XML.get(offset.min(TARGET_XML.len())..).unwrap_or("");
    if rest.len() <= length {
        format!("l{rest}")
    } else {
        format!("m{}", &rest[..length])
    }
}

/// GDB may send a 32-bit program's addresses without sign extension.
fn sign_extend(address: u64) -> u64 {
    if address <= u64::from(u32::MAX) {
        i64::from(address as u32 as i32) as u64
    } else {
        address
    }
}

/// The physical address behind a KSEG0 or KSEG1 address.
fn unmapped(address: u64) -> Option<PhysicalAddress> {
    let address = sign_extend(address);
    (0xffff_ffff_8000_0000..0xffff_ffff_c000_0000)
        .contains(&address)
        .then_some(PhysicalAddress(address as u32 & 0x1fff_ffff))
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes
        .iter()
        .fold(0, |sum: u8, &byte| sum.wrapping_add(byte))
}

fn unescape(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len());
    let mut bytes = body.iter();
    while let Some(&byte) = bytes.next() {
        if byte == b'}' {
            if let Some(&next) = bytes.next() {
                out.push(next ^ 0x20);
            }
        } else {
            out.push(byte);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivered_exceptions_name_their_signal() {
        assert_eq!(
            stop_for(ExecutionExit::FloatingPointExceptionDelivered, true),
            "S08"
        );
        assert_eq!(
            stop_for(ExecutionExit::ArithmeticOverflowDelivered, true),
            "S08"
        );
        assert_eq!(stop_for(ExecutionExit::Cop1UnusableDelivered, true), "S04");
        assert_eq!(stop_for(ExecutionExit::InterruptDelivered, false), "S05");
        assert_eq!(stop_for(ExecutionExit::ReachedPc, true), "T05swbreak:;");
        assert_eq!(stop_for(ExecutionExit::TlbShutdown, true), "S06");
    }
}
