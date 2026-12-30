// SPDX-License-Identifier: GPL-3.0-or-later

//! Synchronous client for the local pinch64-desktop control protocol.
//! One connection owns its pads. Drop the session to release them.
//!
//! See the desktop guide for field boundaries, receipts and retry rules.
//!
//! ```no_run
//! # fn example() -> anyhow::Result<()> {
//! use pinch64_control::Session;
//! use serde_json::json;
//! use std::{path::Path, time::Duration};
//!
//! let mut s = Session::connect(Path::new("session"), Duration::from_secs(60))?;
//! let port = s.send(json!({"op":"attach", "pad":"p1", "port":1}))?;
//! assert_eq!(port["port"], 1);
//! s.send(json!({"op":"set","pads":{"p1":{"buttons":["south"]}}}))?;
//! let reply = s.send(json!({"op":"step", "fields":1}))?;
//! assert_eq!(reply["ran"], 1);
//! # Ok(()) }
//! ```

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fmt, fs,
    io::{self, BufRead, BufReader, ErrorKind, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

/// An absolute deadline for a whole operation, including a trickling peer.
/// Supervisors can share one deadline across startup, requests and shutdown.
#[derive(Clone, Copy)]
pub struct Deadline<'a> {
    end: Instant,
    cancel: Option<&'a AtomicBool>,
}

impl<'a> Deadline<'a> {
    pub fn after(timeout: Duration) -> Result<Self> {
        ensure!(!timeout.is_zero(), "timeout must be positive");
        let end = Instant::now()
            .checked_add(timeout)
            .context("timeout too long")?;
        Ok(Self { end, cancel: None })
    }

    pub fn cancellable(self, cancel: &'a AtomicBool) -> Self {
        Self {
            cancel: Some(cancel),
            ..self
        }
    }

    pub fn remaining(self) -> io::Result<Duration> {
        if self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(io::Error::new(ErrorKind::Interrupted, "cancelled"));
        }
        self.end
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| io::Error::new(ErrorKind::TimedOut, "deadline expired"))
    }

    pub fn pause(self, interval: Duration) -> io::Result<()> {
        thread::sleep(interval.min(self.remaining()?));
        Ok(())
    }

    // Kernel timeouts apply to an individual read or write. Recheck the
    // shared clock even when the last operation advanced by a single byte.
    fn socket_io<T>(self, mut attempt: impl FnMut(Duration) -> io::Result<T>) -> io::Result<T> {
        loop {
            let mut wait = self.remaining()?;
            if self.cancel.is_some() {
                wait = wait.min(Duration::from_millis(100));
            }
            match attempt(wait) {
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                result => return result,
            }
        }
    }
}

/// Open a control or diagnostic file without waiting for a FIFO writer.
/// Check before opening to avoid touching special devices, then check the
/// actual handle in case a writer replaced the path in the meantime.
pub fn open_regular(path: &Path) -> io::Result<fs::File> {
    let regular = |meta: fs::Metadata| {
        if meta.is_file() {
            Ok(())
        } else {
            Err(io::Error::new(
                ErrorKind::InvalidInput,
                "expected a regular file",
            ))
        }
    };
    regular(fs::metadata(path)?)?;
    let mut options = fs::File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.read(true).open(path)?;
    regular(file.metadata()?)?;
    Ok(file)
}

/// Wait through creation of a partially written endpoint. The returned
/// object includes its private token. Do not put it in diagnostic reports.
pub fn read_control_file(file: &Path, deadline: Deadline<'_>) -> Result<Value> {
    const MAX_BYTES: usize = 64 * 1024;
    loop {
        deadline
            .remaining()
            .context("waiting for the control file")?;
        match open_regular(file) {
            Ok(f) => {
                // A private endpoint holds a short address, token, PID
                // and version. Never follow an indefinitely growing file.
                let mut bytes = Vec::new();
                f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= MAX_BYTES, "oversized control file");
                if let Ok(info) = serde_json::from_slice(&bytes) {
                    return Ok(info);
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        deadline.pause(Duration::from_millis(50))?;
    }
}

/// Only a matching, negative reply has a known result. In particular a
/// failed quit can include the final state of each persistence target.
#[derive(Debug)]
pub struct Refused {
    pub reply: Value,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reply["error"].as_str().unwrap_or("request refused"))
    }
}

impl std::error::Error for Refused {}

pub struct Session {
    reader: BufReader<TcpStream>,
    timeout: Duration,
    next: u64,
    pending: bool,
    pub hello: Value,
}

impl Session {
    /// Wait for the endpoint, connect and authenticate. Later calls to
    /// send each receive a fresh timeout.
    pub fn connect(file: &Path, timeout: Duration) -> Result<Self> {
        Self::connect_until(file, Deadline::after(timeout)?)
    }

    pub fn connect_until(file: &Path, deadline: Deadline<'_>) -> Result<Self> {
        let timeout = deadline.remaining()?;
        let info = read_control_file(file, deadline)?;
        let address: SocketAddr = info["address"]
            .as_str()
            .context("missing address")?
            .parse()?;
        ensure!(address.ip().is_loopback(), "expected a loopback endpoint");
        let token = info["token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("missing token")?;
        let socket = TcpStream::connect_timeout(&address, deadline.remaining()?)?;
        let mut session = Self {
            reader: BufReader::new(socket),
            timeout,
            next: 0,
            pending: false,
            hello: Value::Null,
        };
        session.hello = session.send_until(json!({"op":"hello","token":token}), deadline)?;
        Ok(session)
    }

    /// A previous operation might have taken effect, but no matching reply
    /// arrived. Close this connection without sending anything else.
    pub fn pending(&self) -> bool {
        self.pending
    }

    /// Send one JSON object. The session supplies the request ID. Downcast
    /// a matching failure to Refused to inspect its completion evidence.
    pub fn send(&mut self, request: Value) -> Result<Value> {
        self.send_until(request, Deadline::after(self.timeout)?)
    }

    pub fn send_until(&mut self, mut request: Value, deadline: Deadline<'_>) -> Result<Value> {
        ensure!(!self.pending, "a previous request was interrupted");
        ensure!(request.is_object(), "a request is a JSON object");
        let id = self.next.checked_add(1).context("request IDs exhausted")?;
        request["id"] = json!(id);
        let mut message = serde_json::to_vec(&request)?;
        message.push(b'\n');
        deadline.remaining()?;
        self.next = id;
        self.pending = true;

        let mut socket = self.reader.get_ref();
        let mut remaining = message.as_slice();
        while !remaining.is_empty() {
            let sent = deadline.socket_io(|wait| {
                socket.set_write_timeout(Some(wait))?;
                socket.write(remaining)
            })?;
            ensure!(sent > 0, "the session closed the connection");
            remaining = &remaining[sent..];
        }
        let mut line = Vec::new();
        while line.last() != Some(&b'\n') {
            deadline.socket_io(|wait| {
                self.reader.get_ref().set_read_timeout(Some(wait))?;
                let chunk = self.reader.fill_buf()?;
                if chunk.is_empty() {
                    return Err(io::Error::new(
                        ErrorKind::UnexpectedEof,
                        "the session closed the connection",
                    ));
                }
                let n = chunk
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(chunk.len(), |i| i + 1);
                line.extend_from_slice(&chunk[..n]);
                self.reader.consume(n);
                Ok(())
            })?;
        }
        let reply: Value = serde_json::from_slice(&line)?;
        deadline.remaining()?;
        if reply["id"].is_null() && reply["ok"] == false {
            // A busy session or framing error precedes request decoding.
            bail!("{}", reply["error"].as_str().unwrap_or("unmatched refusal"));
        }
        ensure!(
            reply["id"] == id && reply["ok"].is_boolean(),
            "expected a reply to request {id}"
        );
        self.pending = false;
        if reply["ok"] == false {
            return Err(Refused { reply }.into());
        }
        Ok(reply)
    }
}
