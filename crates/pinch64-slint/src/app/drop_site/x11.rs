// SPDX-License-Identifier: GPL-3.0-or-later

//! Winit reports XdndActionPrivate and discards the source's actions.
//! Register an XDND proxy on our window. Winit keeps its own event queue.

use std::os::{fd::AsFd, unix::ffi::OsStrExt};
use std::path::PathBuf;

use x11rb::{
    connection::Connection,
    protocol::{Event, xproto::*},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use super::{Offer, Target};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

x11rb::atom_manager! {
    Atoms: Cookies {
        XdndProxy, XdndAware, XdndEnter, XdndLeave, XdndPosition, XdndStatus,
        XdndDrop, XdndFinished, XdndTypeList, XdndActionList, XdndActionCopy,
        XdndSelection, UriList: b"text/uri-list",
    }
}

#[derive(Default)]
pub(super) struct Listener(Option<slint::JoinHandle<()>>);

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

pub(super) fn listen(window: Window, target: Target) -> Listener {
    Listener(
        slint::spawn_local(async move {
            if receive(window, target).await.is_err() {
                eprintln!("Game drop unavailable. Use Open game.");
            }
        })
        .ok(),
    )
}

struct Proxy {
    conn: RustConnection,
    atoms: Atoms,
    window: Window,
    proxy: Window,
    target: Target,
}

async fn receive(window: Window, target: Target) -> Result<()> {
    let (conn, _) = x11rb::connect(None)?;
    let atoms = Atoms::new(&conn)?.reply()?;
    let proxy = conn.generate_id()?;
    // An unmapped child lives at most as long as the player window. XDND
    // sources validate a proxy by checking its self-reference.
    conn.create_window(
        0,
        proxy,
        window,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &CreateWindowAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
    )?
    .check()?;
    let socket = async_io::Async::new(conn.stream().as_fd().try_clone_to_owned()?)?;
    conn.change_property32(
        PropMode::REPLACE,
        proxy,
        atoms.XdndAware,
        AtomEnum::ATOM,
        &[5],
    )?
    .check()?;
    for id in [proxy, window] {
        conn.change_property32(
            PropMode::REPLACE,
            id,
            atoms.XdndProxy,
            AtomEnum::WINDOW,
            &[proxy],
        )?
        .check()?;
    }
    let site = Proxy {
        conn,
        atoms,
        window,
        proxy,
        target,
    };
    let mut drag = None;
    loop {
        // Wait for socket readiness without polling on a gameplay timer.
        while let Some(event) = site.conn.poll_for_event()? {
            match event {
                Event::DestroyNotify(_) => return Ok(()),
                Event::ClientMessage(msg) if msg.window == window && msg.format == 32 => {
                    site.command(msg, &mut drag)?;
                }
                Event::SelectionNotify(reply) => site.selection(reply, &mut drag)?,
                _ => {}
            }
        }
        site.conn.flush()?;
        socket.readable().await?;
    }
}

struct Drag<'a> {
    source: Window,
    offer: Option<Offer>,
    copy: bool,
    dropped: Option<(Timestamp, WindowWrapper<&'a RustConnection>)>,
}

impl Proxy {
    // A source can disappear during a drag. An invalid offer should not
    // disable the target for subsequent file managers.
    fn offers(&self, source: Window, property: Atom, atom: Atom) -> bool {
        let Ok(cookie) = self
            .conn
            .get_property(false, source, property, AtomEnum::ATOM, 0, 256)
        else {
            return false;
        };
        cookie.reply().is_ok_and(|reply| {
            reply.type_ == u32::from(AtomEnum::ATOM)
                && reply
                    .value32()
                    .is_some_and(|mut values| values.any(|v| v == atom))
        })
    }

    fn reply(&self, source: Window, kind: Atom, accepted: bool) -> Result<()> {
        // Replies identify the visible window, even when sent by the proxy.
        let mut data = [self.window, u32::from(accepted), 0, 0, 0];
        if accepted {
            data[if kind == self.atoms.XdndStatus { 4 } else { 2 }] = self.atoms.XdndActionCopy;
        }
        let event = ClientMessageEvent::new(32, source, kind, data);
        self.conn
            .send_event(false, source, EventMask::NO_EVENT, event)?
            .ignore_error();
        Ok(())
    }

    fn command<'a>(
        &'a self,
        msg: ClientMessageEvent,
        current: &mut Option<Drag<'a>>,
    ) -> Result<()> {
        let a = &self.atoms;
        let data = msg.data.as_data32();
        let source = data[0];
        if msg.type_ == a.XdndEnter {
            let files = if data[1] & 1 == 0 {
                data[2..].contains(&a.UriList)
            } else {
                self.offers(source, a.XdndTypeList, a.UriList)
            };
            *current = Some(Drag {
                source,
                offer: if files { self.target.begin() } else { None },
                copy: false,
                dropped: None,
            });
            return Ok(());
        }
        let Some(drag) = current.as_mut().filter(|d| d.source == source) else {
            return Ok(());
        };
        if msg.type_ == a.XdndLeave {
            *current = None;
        } else if msg.type_ == a.XdndPosition && drag.dropped.is_none() {
            drag.copy = drag.offer.as_ref().is_some_and(Offer::current)
                && (data[4] == a.XdndActionCopy
                    || self.offers(source, a.XdndActionList, a.XdndActionCopy));
            self.reply(source, a.XdndStatus, drag.copy)?;
        } else if msg.type_ == a.XdndDrop && drag.dropped.is_none() {
            if drag.copy && drag.offer.as_ref().is_some_and(Offer::current) {
                // A source can supply CurrentTime for more than one drop.
                // Give each transfer its own destination for late replies.
                let receiver = WindowWrapper::create_window(
                    &self.conn,
                    0,
                    self.proxy,
                    0,
                    0,
                    1,
                    1,
                    0,
                    WindowClass::INPUT_ONLY,
                    0,
                    &CreateWindowAux::default(),
                )?;
                self.conn
                    .convert_selection(
                        receiver.window(),
                        a.XdndSelection,
                        a.UriList,
                        a.XdndSelection,
                        data[2],
                    )?
                    .ignore_error();
                drag.dropped = Some((data[2], receiver));
            } else {
                *current = None;
                self.reply(source, a.XdndFinished, false)?;
            }
        }
        Ok(())
    }

    fn selection(&self, reply: SelectionNotifyEvent, current: &mut Option<Drag<'_>>) -> Result<()> {
        let a = &self.atoms;
        let Some((time, receiver)) = current.as_ref().and_then(|drag| drag.dropped.as_ref()) else {
            return Ok(());
        };
        if reply.requestor != receiver.window()
            || reply.selection != a.XdndSelection
            || reply.target != a.UriList
            || reply.time != *time
        {
            return Ok(());
        }
        let drag = current.take().unwrap();
        let accepted = if reply.property == a.XdndSelection
            && let Some(offer) = drag.offer.filter(Offer::current)
        {
            let data = self
                .conn
                .get_property(
                    true,
                    reply.requestor,
                    reply.property,
                    AtomEnum::ANY,
                    0,
                    16 * 1024,
                )?
                .reply()?;
            // A single local path fits here. Never open a prefix of a long
            // list, an INCR transfer, or an invalid multi-file offer.
            data.type_ == a.UriList
                && data.format == 8
                && data.bytes_after == 0
                && single_file(&data.value).is_some_and(|path| offer.open(path))
        } else {
            false
        };
        self.reply(drag.source, a.XdndFinished, accepted)
    }
}

fn single_file(bytes: &[u8]) -> Option<PathBuf> {
    let mut paths = std::str::from_utf8(bytes)
        .ok()?
        .lines()
        .filter(|s| !s.is_empty() && !s.starts_with('#'));
    let path = paths.next()?;
    if paths.next().is_some() || !path.starts_with("file:/") || path.contains(['\r', '\0']) {
        return None;
    }
    let url = url::Url::parse(path).ok()?;
    if url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let path = url.to_file_path().ok()?;
    (path.is_absolute() && !path.as_os_str().as_bytes().contains(&0)).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_one_local_uri_in_the_entire_offer() {
        assert_eq!(
            single_file(b"# comment\r\nfile:///games/a%20b.zip\r\n"),
            Some("/games/a b.zip".into())
        );
        for invalid in [
            &b"file:///a\nfile:///a"[..],
            b"file:///a\r\nfile:///b\r\n",
            b"file:///a\nhttps://example.org/b",
            b"file://server/game",
            b"file:relative",
            b"file:///a%00b",
            b"# no files\n",
        ] {
            assert_eq!(single_file(invalid), None);
        }
    }
}
