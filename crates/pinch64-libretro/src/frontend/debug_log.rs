// SPDX-License-Identifier: GPL-3.0-or-later

//! Homebrew debug text from the IS-Viewer 64 and SummerCart64 USB boards,
//! as frontend log lines.

use pinch64_core::{IsViewerOutput, Sc64UsbOutput};
use pinch64_host::CartridgeSession;

/// The UNFLoader and libdragon datatype of a text packet.
const TEXT_DATATYPE: u8 = 1;
/// A line longer than this is logged in pieces.
const LINE_LIMIT: usize = 4096;

/// One board's text, split into lines with a prefix.
#[derive(Default)]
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

    fn line(&self, bytes: &[u8]) -> String {
        let text = String::from_utf8_lossy(bytes);
        format!("{}{}\n", self.prefix, text.trim_end_matches('\r'))
    }

    /// Append `bytes` and move each finished line to `out`. `dropped`
    /// counts bytes or packets the board discarded before this drain.
    fn push(&mut self, bytes: &[u8], dropped: u64, unit: &str, out: &mut Vec<String>) {
        for &byte in bytes {
            if byte == b'\n' {
                out.push(self.line(&self.partial));
                self.partial.clear();
            } else {
                self.partial.push(byte);
                if self.partial.len() == LINE_LIMIT {
                    out.push(self.line(&self.partial));
                    self.partial.clear();
                }
            }
        }
        if dropped != 0 {
            if !self.partial.is_empty() {
                out.push(self.line(&self.partial));
                self.partial.clear();
            }
            out.push(format!(
                "{}{dropped} {unit} dropped: the guest sent more than the core keeps between frames\n",
                self.prefix
            ));
        }
    }
}

/// The debug boards' text since the last frame.
pub(crate) struct DebugLog {
    is_viewer: Lines,
    usb: Lines,
}

impl DebugLog {
    pub(crate) fn new() -> Self {
        Self {
            is_viewer: Lines::new("Pinch64 IS-Viewer: "),
            usb: Lines::new("Pinch64 SC64 USB: "),
        }
    }

    /// Drain both boards and return the finished lines, IS-Viewer first.
    /// Packets that are not text are not logged.
    pub(crate) fn drain(&mut self, session: &mut CartridgeSession) -> Vec<String> {
        let mut lines = Vec::new();
        self.push(
            session.take_is_viewer_output(),
            session.take_sc64_usb_output(),
            &mut lines,
        );
        lines
    }

    fn push(&mut self, viewer: IsViewerOutput, usb: Sc64UsbOutput, lines: &mut Vec<String>) {
        self.is_viewer
            .push(&viewer.bytes, viewer.dropped, "bytes", lines);
        let text: Vec<u8> = usb
            .packets
            .into_iter()
            .filter(|packet| packet.datatype == TEXT_DATATYPE)
            .flat_map(|packet| packet.bytes)
            .collect();
        self.usb.push(&text, usb.dropped, "packets", lines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_core::{CartridgeImage, Sc64UsbPacket};
    use pinch64_host::LaunchHardware;

    #[test]
    fn lines_wait_for_their_end_and_report_drops() {
        let mut log = DebugLog::new();
        let mut lines = Vec::new();
        let viewer = |bytes: &[u8], dropped| IsViewerOutput {
            bytes: bytes.to_vec(),
            dropped,
        };
        let usb = |packets: &[(u8, &[u8])], dropped| Sc64UsbOutput {
            packets: packets
                .iter()
                .map(|&(datatype, bytes)| Sc64UsbPacket {
                    datatype,
                    bytes: bytes.to_vec(),
                })
                .collect(),
            dropped,
        };
        log.push(
            viewer(b"one\r\ntw", 0),
            usb(&[(5, b"beat"), (1, b"usb ")], 0),
            &mut lines,
        );
        assert_eq!(lines, ["Pinch64 IS-Viewer: one\n"]);
        lines.clear();
        log.push(viewer(b"o\n", 3), usb(&[(1, b"line\n")], 2), &mut lines);
        assert_eq!(
            lines,
            [
                "Pinch64 IS-Viewer: two\n",
                "Pinch64 IS-Viewer: 3 bytes dropped: the guest sent more than the core keeps between frames\n",
                "Pinch64 SC64 USB: usb line\n",
                "Pinch64 SC64 USB: 2 packets dropped: the guest sent more than the core keeps between frames\n",
            ]
        );
        // A line without an end is logged once it reaches the limit.
        lines.clear();
        log.push(viewer(&[b'x'; LINE_LIMIT + 1], 0), usb(&[], 0), &mut lines);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].len(), "Pinch64 IS-Viewer: \n".len() + LINE_LIMIT);
    }

    #[test]
    fn the_libdragon_usb_log_reaches_the_frontend_log() {
        let raw = include_bytes!(
            "../../../pinch64-headless/tests/fixtures/libdragon-sc64-usb/usblog.z64"
        );
        let image = CartridgeImage::from_bytes(raw.to_vec()).unwrap();
        let hardware = LaunchHardware {
            is_viewer: true,
            ..LaunchHardware::default()
        };
        let mut session = CartridgeSession::boot_image(image, None, hardware, None).unwrap();
        session.attach_sd_card(None).unwrap();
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
}
