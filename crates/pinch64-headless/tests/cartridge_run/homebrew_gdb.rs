// SPDX-License-Identifier: GPL-3.0-or-later

//! `cartridge gdb` on the pinned libdragon crash fixture, driven by a small
//! remote-protocol client. The expectations are the crash fixture's
//! disassembly (`store_result` at 0x8000E9C0 is `sw zero,0(zero)` then
//! `teq zero,zero`) and the stepping contract in REFERENCE_DIAGNOSTICS.md.
//! `gdb-multiarch` 15.1 was checked by hand against the same commands.

use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Stdio};

struct Client {
    child: Child,
    stream: TcpStream,
}

impl Client {
    fn start() -> Self {
        let rom =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/libdragon-crash/crash.z64");
        let mut child = Command::new(env!("CARGO_BIN_EXE_pinch64"))
            .args(["cartridge", "gdb", "--listen", "127.0.0.1:0"])
            .arg(rom)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stderr.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = line.trim().strip_prefix("Listening on ").unwrap();
        let stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(60)))
            .unwrap();
        Self { child, stream }
    }

    fn send(&mut self, body: &str) {
        let sum = body.bytes().fold(0u8, |sum, byte| sum.wrapping_add(byte));
        write!(self.stream, "${body}#{sum:02x}").unwrap();
        assert_eq!(self.byte(), b'+', "{body}");
    }

    fn byte(&mut self) -> u8 {
        let mut byte = [0];
        self.stream.read_exact(&mut byte).unwrap();
        byte[0]
    }

    fn reply(&mut self) -> String {
        while self.byte() != b'$' {}
        let mut body = Vec::new();
        loop {
            match self.byte() {
                b'#' => break,
                b'}' => {
                    let escaped = self.byte();
                    body.push(escaped ^ 0x20);
                }
                byte => body.push(byte),
            }
        }
        let sum = [self.byte(), self.byte()];
        let expected = body.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
        assert_eq!(
            std::str::from_utf8(&sum).unwrap(),
            format!("{expected:02x}")
        );
        self.stream.write_all(b"+").unwrap();
        String::from_utf8(body).unwrap()
    }

    fn ask(&mut self, body: &str) -> String {
        self.send(body);
        self.reply()
    }

    /// One 64-bit register in GDB's MIPS numbering.
    fn register(&mut self, number: u8) -> u64 {
        u64::from_str_radix(&self.ask(&format!("p{number:x}")), 16).unwrap()
    }
}

const PC: u8 = 37;
const CAUSE: u8 = 36;
const BADVADDR: u8 = 35;
const RA: u8 = 31;
const A0: u8 = 4;

#[test]
fn a_remote_client_breaks_steps_and_reads_without_changing_the_guest() {
    let mut client = Client::start();
    assert!(
        client
            .ask("qSupported:swbreak+")
            .contains("qXfer:features:read+")
    );
    let xml = client.ask("qXfer:features:read:target.xml:0,4000");
    assert!(
        xml.starts_with('l') && xml.contains("org.gnu.gdb.mips.fpu"),
        "{xml}"
    );
    assert_eq!(client.ask("?"), "S05");
    // An empty packet is unsupported, like any unknown one.
    assert_eq!(client.ask(""), "");
    // The IPL3 entry in SP memory, sign-extended.
    assert_eq!(client.register(PC), 0xffff_ffff_a400_0040);

    // With breakpoints on two consecutive instructions of `main`, stepping
    // off the first stops on the second.
    assert_eq!(client.ask("Z0,8000e9e0,4"), "OK");
    assert_eq!(client.ask("Z0,8000e9e4,4"), "OK");
    assert_eq!(client.ask("c"), "T05swbreak:;");
    assert_eq!(client.register(PC), 0xffff_ffff_8000_e9e0);
    assert_eq!(client.ask("c"), "T05swbreak:;");
    assert_eq!(client.register(PC), 0xffff_ffff_8000_e9e4);
    assert_eq!(client.ask("z0,8000e9e0,4"), "OK");
    assert_eq!(client.ask("z0,8000e9e4,4"), "OK");

    // Continue to a software breakpoint; the guest's code is unchanged.
    assert_eq!(client.ask("Z0,8000e9c0,4"), "OK");
    assert_eq!(client.ask("c"), "T05swbreak:;");
    assert_eq!(client.register(PC), 0xffff_ffff_8000_e9c0);
    assert_eq!(client.register(RA), 0xffff_ffff_8000_ea14);
    assert_eq!(client.register(A0), 42);
    assert_eq!(client.ask("m8000e9c0,8"), "ac00000000000034");
    assert_eq!(client.ask("mffffffff8000e9c0,4"), "ac000000");
    // Mapped or missing memory is an error, not a guest access.
    assert_eq!(client.ask("m00000000,4"), "E14");
    // Writes are refused.
    assert_eq!(client.ask("M8000e9c0,4:00000000"), "E01");
    assert_eq!(client.ask("m8000e9c0,4"), "ac000000");

    // Continuing on the breakpoint steps off it: the store faults.
    assert_eq!(client.ask("c"), "S0b");
    assert_eq!(client.register(CAUSE) >> 2 & 0x1f, 3);
    assert_eq!(client.register(BADVADDR), 0);
    let vector = client.register(PC);
    assert_ne!(vector, 0xffff_ffff_8000_e9c0);

    // A single step runs the handler's first instruction.
    assert_eq!(client.ask("z0,8000e9c0,4"), "OK");
    assert_eq!(client.ask("s"), "S05");
    assert_ne!(client.register(PC), vector);

    // Ctrl-C stops a continue that would otherwise never end.
    client.send("c");
    std::thread::sleep(std::time::Duration::from_millis(300));
    client.stream.write_all(&[0x03]).unwrap();
    assert_eq!(client.reply(), "S02");
    // A Ctrl-C in the same write as the continue packet still stops it.
    client.stream.write_all(b"$c#63\x03").unwrap();
    assert_eq!(client.byte(), b'+');
    assert_eq!(client.reply(), "S02");

    assert_eq!(client.ask("D"), "OK");
    assert!(client.child.wait().unwrap().success());
}

#[test]
fn a_client_that_leaves_while_the_guest_runs_ends_the_session() {
    let mut client = Client::start();
    // After the fixture's fault, its handler loops until interrupted.
    assert_eq!(client.ask("c"), "S0b");
    client.send("c");
    std::thread::sleep(std::time::Duration::from_millis(300));
    client.stream.shutdown(std::net::Shutdown::Both).unwrap();
    assert!(client.child.wait().unwrap().success());
}

#[test]
fn only_a_loopback_address_is_accepted() {
    let rom =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/libdragon-crash/crash.z64");
    let output = pinch64(&[
        "cartridge",
        "gdb",
        "--listen",
        "0.0.0.0:0",
        rom.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("only a loopback address"),
        "{output:?}"
    );
}
