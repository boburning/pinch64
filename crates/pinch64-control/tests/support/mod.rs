// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent loopback peer for CLI and gamepad tests.

use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    thread,
    time::{Duration, Instant},
};

pub const TIMEOUT: Duration = Duration::from_secs(5);

pub struct Peer {
    pub connection: BufReader<TcpStream>,
    id: u64,
}

impl Peer {
    pub fn accept(listener: &TcpListener) -> Result<Self> {
        listener.set_nonblocking(true)?;
        let start = Instant::now();
        let socket = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && start.elapsed() < TIMEOUT => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e.into()),
            }
        };
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        let mut peer = Self {
            connection: BufReader::new(socket),
            id: 0,
        };
        peer.expect(json!({"op":"hello","token":"synthetic"}))?;
        Ok(peer)
    }

    pub fn expect(&mut self, mut expected: Value) -> Result<()> {
        let mut line = String::new();
        self.connection.read_line(&mut line)?;
        self.id += 1;
        expected["id"] = json!(self.id);
        assert_eq!(serde_json::from_str::<Value>(&line)?, expected);
        Ok(())
    }

    pub fn reply(&mut self, mut reply: Value) -> Result<()> {
        reply["id"] = json!(self.id);
        if reply.get("ok").is_none() {
            reply["ok"] = json!(true);
        }
        writeln!(self.connection.get_mut(), "{reply}")?;
        Ok(())
    }

    pub fn expect_closed(&mut self) -> Result<()> {
        let mut next = String::new();
        assert_eq!(
            self.connection.read_line(&mut next)?,
            0,
            "unexpected request {next}"
        );
        Ok(())
    }
}

pub fn serve(
    file: &Path,
    peer: impl FnOnce(&mut Peer) -> Result<()> + Send + 'static,
) -> Result<thread::JoinHandle<Result<()>>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let info = json!({"address":listener.local_addr()?.to_string(),"token":"synthetic","pid":42,"protocol":1});
    fs::write(file, info.to_string())?;
    Ok(thread::spawn(move || peer(&mut Peer::accept(&listener)?)))
}
