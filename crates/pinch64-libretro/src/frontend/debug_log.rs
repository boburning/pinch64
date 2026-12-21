// SPDX-License-Identifier: GPL-3.0-or-later

//! Homebrew debug text from the IS-Viewer 64 and SummerCart64 USB boards,
//! as frontend log lines.

use pinch64_core::{IsViewerOutput, Sc64UsbOutput};
use pinch64_host::CartridgeSession;

/// The UNFLoader and libdragon datatype of a text packet.
const TEXT_DATATYPE: u8 = 1;
/// A line longer than this is logged in pieces.
const LINE_LIMIT: usize = 4096;
/// More lines than this in one frame are counted instead of logged, so a
/// flood of short lines cannot stall the frontend.
const LINES_PER_FRAME: usize = 256;

/// One board's text, split into lines with a prefix.
struct Lines {
    prefix: &'static str,
    partial: Vec<u8>,
}

impl Lines {
    fn new(prefix: &'static str) -> Self {
        Self {
            prefix,
            partial: Vec::new(),
        }
    }

    /// The log line for `bytes`. Control characters other than tab, which
    /// could drive a terminal or end a C string early, become U+FFFD.
    fn line(&self, bytes: &[u8]) -> String {
        let text: String = String::from_utf8_lossy(bytes)
            .trim_end_matches('\r')
            .chars()
            .map(|c| {
                if c.is_control() && c != '\t' {
                    char::REPLACEMENT_CHARACTER
                } else {
                    c
                }
            })
            .collect();
        format!("{}{text}\n", self.prefix)
    }

    /// Append `bytes` and move each finished line to `out`. `dropped`
    /// counts bytes or packets the board discarded before this drain.
    fn push(&mut self, bytes: &[u8], dropped: u64, unit: &str, out: &mut Vec<String>) {
        for &byte in bytes {
            if byte == b'\n' {
                out.push(self.line(&self.partial));
                self.partial.clear();
                continue;
            }
            if self.partial.len() == LINE_LIMIT {
                out.push(self.line(&self.partial));
                self.partial.clear();
            }
            self.partial.push(byte);
        }
        if dropped != 0 {
            self.end(out);
            out.push(format!(
                "{}{dropped} {unit} dropped: the guest sent more than the core keeps between frames\n",
                self.prefix
            ));
        }
    }

    /// Log an unfinished line as it is.
    fn end(&mut self, out: &mut Vec<String>) {
        if !self.partial.is_empty() {
            out.push(self.line(&self.partial));
            self.partial.clear();
        }
    }
}

/// The debug boards' text since the last frame.
pub(crate) struct DebugLog {
    is_viewer: Lines,
    usb: Lines,
    /// Finished lines not yet returned by [`Self::drain`].
    lines: Vec<String>,
}

impl DebugLog {
    pub(crate) fn new() -> Self {
        Self {
            is_viewer: Lines::new("Pinch64 IS-Viewer: "),
            usb: Lines::new("Pinch64 SC64 USB: "),
            lines: Vec::new(),
        }
    }

    /// Move both boards' output into lines.
    pub(crate) fn take_output(&mut self, session: &mut CartridgeSession) {
        self.push(
            session.take_is_viewer_output(),
            session.take_sc64_usb_output(),
        );
    }

    /// End unfinished lines, before a reset or state load starts other text,
    /// or after the guest halted.
    pub(crate) fn end_lines(&mut self) {
        self.is_viewer.end(&mut self.lines);
        self.usb.end(&mut self.lines);
    }

    /// Drain both boards and return the finished lines, at most
    /// [`LINES_PER_FRAME`] and a count of the rest.
    pub(crate) fn drain(&mut self, session: &mut CartridgeSession) -> Vec<String> {
        self.take_output(session);
        let mut lines = std::mem::take(&mut self.lines);
        if lines.len() > LINES_PER_FRAME {
            let skipped = lines.len() - LINES_PER_FRAME;
            lines.truncate(LINES_PER_FRAME);
            lines.push(format!(
                "Pinch64: {skipped} more debug lines this frame were not logged\n"
            ));
        }
        lines
    }

    /// IS-Viewer text first, then USB text packets; other packets are not
    /// logged.
    fn push(&mut self, viewer: IsViewerOutput, usb: Sc64UsbOutput) {
        self.is_viewer
            .push(&viewer.bytes, viewer.dropped, "bytes", &mut self.lines);
        let text: Vec<u8> = usb
            .packets
            .into_iter()
            .filter(|packet| packet.datatype == TEXT_DATATYPE)
            .flat_map(|packet| packet.bytes)
            .collect();
        self.usb
            .push(&text, usb.dropped, "packets", &mut self.lines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_core::{CartridgeImage, Sc64UsbPacket};
    use pinch64_host::LaunchHardware;

    fn viewer(bytes: &[u8], dropped: u64) -> IsViewerOutput {
        IsViewerOutput {
            bytes: bytes.to_vec(),
            dropped,
        }
    }

    fn usb(packets: &[(u8, &[u8])], dropped: u64) -> Sc64UsbOutput {
        Sc64UsbOutput {
            packets: packets
                .iter()
                .map(|&(datatype, bytes)| Sc64UsbPacket {
                    datatype,
                    bytes: bytes.to_vec(),
                })
                .collect(),
            dropped,
        }
    }

    fn take(log: &mut DebugLog) -> Vec<String> {
        std::mem::take(&mut log.lines)
    }

    #[test]
    fn lines_wait_for_their_end_and_report_drops() {
        let mut log = DebugLog::new();
        log.push(
            viewer(b"one\r\ntw", 0),
            usb(&[(5, b"beat"), (1, b"usb ")], 0),
        );
        assert_eq!(take(&mut log), ["Pinch64 IS-Viewer: one\n"]);
        log.push(viewer(b"o\n", 3), usb(&[(1, b"line\n")], 2));
        assert_eq!(
            take(&mut log),
            [
                "Pinch64 IS-Viewer: two\n",
                "Pinch64 IS-Viewer: 3 bytes dropped: the guest sent more than the core keeps between frames\n",
                "Pinch64 SC64 USB: usb line\n",
                "Pinch64 SC64 USB: 2 packets dropped: the guest sent more than the core keeps between frames\n",
            ]
        );
        // A long line is logged in pieces; one of exactly the limit is one.
        let mut long = vec![b'x'; LINE_LIMIT];
        long.push(b'\n');
        log.push(viewer(&long, 0), usb(&[], 0));
        assert_eq!(take(&mut log).len(), 1);
        log.push(viewer(&[b'x'; LINE_LIMIT + 1], 0), usb(&[], 0));
        let pieces = take(&mut log);
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].len(), "Pinch64 IS-Viewer: \n".len() + LINE_LIMIT);
        // The rest ends at a reset or state load.
        log.end_lines();
        assert_eq!(take(&mut log), ["Pinch64 IS-Viewer: x\n"]);
    }

    #[test]
    fn control_characters_do_not_reach_the_log() {
        let mut log = DebugLog::new();
        log.push(viewer(b"a\0b\x1b[2Jc\td\x7f\n", 0), usb(&[], 0));
        assert_eq!(
            take(&mut log),
            ["Pinch64 IS-Viewer: a\u{fffd}b\u{fffd}[2Jc\td\u{fffd}\n"]
        );
    }

    fn session(raw: &[u8]) -> CartridgeSession {
        let image = CartridgeImage::from_bytes(raw.to_vec()).unwrap();
        let hardware = LaunchHardware {
            is_viewer: true,
            ..LaunchHardware::default()
        };
        let mut session = CartridgeSession::boot_image(image, None, hardware, None).unwrap();
        session.attach_sd_card(None).unwrap();
        session
    }

    #[test]
    fn a_flood_of_lines_is_counted_past_the_frame_limit() {
        let raw = include_bytes!(
            "../../../pinch64-headless/tests/fixtures/libdragon-sc64-usb/usblog.z64"
        );
        let mut session = session(raw);
        let mut log = DebugLog::new();
        log.push(viewer(&[b'\n'; LINES_PER_FRAME + 5], 0), usb(&[], 0));
        let lines = log.drain(&mut session);
        assert_eq!(lines.len(), LINES_PER_FRAME + 1);
        assert_eq!(
            lines[LINES_PER_FRAME],
            "Pinch64: 5 more debug lines this frame were not logged\n"
        );
    }

    #[test]
    fn the_libdragon_usb_log_reaches_the_frontend_log() {
        let raw = include_bytes!(
            "../../../pinch64-headless/tests/fixtures/libdragon-sc64-usb/usblog.z64"
        );
        let mut session = session(raw);
        let mut log = DebugLog::new();
        let mut lines = Vec::new();
        for _ in 0..10 {
            session.run_field_with_ports([None; 4]);
            lines.extend(log.drain(&mut session));
        }
        assert_eq!(
            lines,
            [
                "Pinch64 SC64 USB: P64-USB start\n",
                "Pinch64 SC64 USB: P64-USB line 0\n",
                "Pinch64 SC64 USB: P64-USB line 1\n",
                "Pinch64 SC64 USB: P64-USB line 2\n",
                "Pinch64 SC64 USB: P64-USB done\n",
            ]
        );
    }

    #[test]
    fn the_libdragon_crash_report_reaches_the_frontend_log() {
        let raw =
            include_bytes!("../../../pinch64-headless/tests/fixtures/libdragon-crash/crash.z64");
        let mut session = session(raw);
        let mut log = DebugLog::new();
        let mut lines = Vec::new();
        for _ in 0..10 {
            session.run_field_with_ports([None; 4]);
            lines.extend(log.drain(&mut session));
        }
        assert_eq!(lines[0], "Pinch64 IS-Viewer: P64-CRASH start\n");
        assert!(
            lines.contains(
                &"Pinch64 IS-Viewer: NULL pointer dereference (write) exception at PC:8000E9C0\n"
                    .to_owned()
            ),
            "{lines:?}"
        );
    }
}
