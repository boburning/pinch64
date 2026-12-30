// SPDX-License-Identifier: GPL-3.0-or-later

//! Winit reports XdndActionPrivate and discards the source's actions.
//! Register an XDND proxy on our window. Winit keeps its own event queue.

use std::os::{fd::AsFd, unix::ffi::OsStrExt};
use std::path::PathBuf;
use std::rc::Rc;

use x11rb::{
    connection::Connection,
    protocol::{Event, xproto::*},
    wrapper::ConnectionExt as _,
    xcb_ffi::XCBConnection,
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
            let result = receive(window, target.clone()).await;
            target.set_available(false);
            if result.is_err() {
                eprintln!("Game drop unavailable. Use Open game.");
            }
        })
        .ok(),
    )
}

struct Proxy {
    conn: XCBConnection,
    atoms: Atoms,
    window: Window,
    proxy: Window,
    target: Target,
}

async fn receive(window: Window, target: Target) -> Result<()> {
    let (conn, _) = crate::x11::connect()?;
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
    let socket = async_io::Async::new(conn.as_fd().try_clone_to_owned()?)?;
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
    // Both checked XdndProxy properties are now in place.
    target.set_available(true);
    let site = Rc::new(Proxy {
        conn,
        atoms,
        window,
        proxy,
        target,
    });
    let mut drag: Option<Drag> = None;
    loop {
        // Wait for socket readiness without polling on a gameplay timer.
        while let Some(event) = site.conn.poll_for_event()? {
            match event {
                Event::DestroyNotify(e) if e.window == proxy => return Ok(()),
                Event::DestroyNotify(e) => {
                    drag.take_if(|d| d.source == e.window);
                }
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
    site: &'a Proxy,
    source: Window,
    offer: Option<Offer>,
    copy: bool,
    dropped: Option<(Timestamp, WindowWrapper<&'a XCBConnection>)>,
}

// The source is owed a single Finished from Drop until selection completes.
// Either side can retire the transfer first. Home can also disappear after
// the event loop has stopped, when aborting the listener won't poll it again.
pub(super) struct Completion {
    site: Rc<Proxy>,
    source: Window,
    accepted: bool,
}

impl Drop for Completion {
    fn drop(&mut self) {
        if self.site.watching(self.source) {
            let _ = self
                .site
                .reply(self.source, self.site.atoms.XdndFinished, self.accepted);
            let _ = self.site.conn.flush();
        }
    }
}

impl Drag<'_> {
    fn completion(&self) -> Option<Completion> {
        self.offer.as_ref()?.key.upgrade()?.pending.take()
    }
}

impl Drop for Drag<'_> {
    fn drop(&mut self) {
        drop(self.completion());
        if let Ok(cookie) = self.site.conn.change_window_attributes(
            self.source,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
        ) {
            cookie.ignore_error();
        }
    }
}

impl Proxy {
    // A queued Leave or Drop can precede DestroyNotify even though the
    // source XID already names a new window. Our watch dies with the old one.
    fn watching(&self, source: Window) -> bool {
        let Ok(cookie) = self.conn.get_window_attributes(source) else {
            return false;
        };
        cookie
            .reply()
            .is_ok_and(|attrs| attrs.your_event_mask == EventMask::STRUCTURE_NOTIFY)
    }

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
        self: &'a Rc<Self>,
        msg: ClientMessageEvent,
        current: &mut Option<Drag<'a>>,
    ) -> Result<()> {
        let a = &self.atoms;
        let data = msg.data.as_data32();
        let source = data[0];
        if msg.type_ == a.XdndEnter {
            // Unwatch the previous source before starting even a same-XID drag.
            *current = None;
            if source == self.proxy
                || self
                    .conn
                    .change_window_attributes(
                        source,
                        &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
                    )?
                    .check()
                    .is_err()
            {
                return Ok(());
            }
            let files = if data[1] & 1 == 0 {
                data[2..].contains(&a.UriList)
            } else {
                self.offers(source, a.XdndTypeList, a.UriList)
            };
            *current = Some(Drag {
                site: self,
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
            if !self.watching(source) {
                *current = None;
                return Ok(());
            }
            if drag.copy
                && let Some(key) = drag.offer.as_ref().and_then(|o| o.key.upgrade())
            {
                key.pending.set(Some(Completion {
                    site: self.clone(),
                    source,
                    accepted: false,
                }));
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
        let mut drag = current.take().unwrap();
        let Some(mut completion) = drag.completion() else {
            return Ok(()); // Home already retired this transfer.
        };
        if reply.property == a.XdndSelection
            && self.watching(drag.source)
            && let Some(offer) = drag.offer.take()
        {
            let data = self
                .conn
                .get_property(
                    // Deleting an INCR marker requests the first chunk. Just
                    // retire the whole transfer window after inspecting it.
                    false,
                    reply.requestor,
                    reply.property,
                    AtomEnum::ANY,
                    0,
                    16 * 1024,
                )?
                .reply()?;
            // A single local path fits here. Never open a prefix of a long
            // list, an INCR transfer, or an invalid multi-file offer.
            completion.accepted = data.type_ == a.UriList
                && data.format == 8
                && data.bytes_after == 0
                && single_file(&data.value).is_some_and(|path| offer.open(path));
        }
        Ok(())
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

    // Use a private X server because the source owns XdndSelection.
    #[test]
    #[ignore = "run under xvfb-run -a"]
    fn replacing_a_submitted_drop_finishes_only_its_source() -> Result<()> {
        let (conn, screen) = crate::x11::connect()?;
        let window = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn)?.reply()?;
        let site = Rc::new(Proxy {
            conn,
            atoms,
            window,
            proxy: window,
            target: Target {
                state: Default::default(),
                window: Default::default(),
            },
        });
        let a = &site.atoms;
        let source = || {
            WindowWrapper::create_window(
                &site.conn,
                0,
                window,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::default(),
            )
        };
        let first = source()?;
        let next = source()?;
        let id = first.window();
        assert_eq!(
            site.conn
                .get_selection_owner(a.XdndSelection)?
                .reply()?
                .owner,
            0
        );
        site.conn
            .set_selection_owner(id, a.XdndSelection, 0u32)?
            .check()?;
        let key = Rc::default();
        let send = |source, kind| ClientMessageEvent::new(32, window, kind, [source, 0, 0, 0, 0]);
        // Enter starts the source watch. Supply the accepted Position without
        // a running desktop. Hold the real request across the next Enter.
        let accepted = || -> Result<_> {
            let mut drag = None;
            site.command(send(id, a.XdndEnter), &mut drag)?;
            let d = drag.as_mut().unwrap();
            d.offer = Some(Offer {
                target: site.target.clone(),
                key: Rc::downgrade(&key),
            });
            d.copy = true;
            Ok(drag)
        };
        let mut drag = accepted()?;
        site.command(send(id, a.XdndDrop), &mut drag)?;
        site.conn.get_input_focus()?.reply()?;
        let Some(Event::SelectionRequest(request)) = site.conn.poll_for_event()? else {
            panic!("drop did not request data");
        };
        assert_eq!(request.owner, id);
        site.command(send(next.window(), a.XdndEnter), &mut drag)?;
        site.conn.get_input_focus()?.reply()?;
        let Some(Event::ClientMessage(reply)) = site.conn.poll_for_event()? else {
            panic!("displaced source received no completion");
        };
        assert_eq!((reply.window, reply.type_), (id, a.XdndFinished));
        assert_eq!(reply.data.as_data32(), [window, 0, 0, 0, 0]);
        site.command(send(next.window(), a.XdndLeave), &mut drag)?;
        site.conn.get_input_focus()?.reply()?;
        assert!(site.conn.poll_for_event()?.is_none());

        // Leave was queued before DestroyNotify. By dispatch, a different
        // window already owns the same XID and hasn't submitted anything.
        let mut drag = accepted()?;
        site.command(send(id, a.XdndDrop), &mut drag)?;
        site.conn.destroy_window(id)?.check()?;
        site.conn
            .create_window(
                0,
                id,
                window,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::default(),
            )?
            .check()?;
        site.command(send(id, a.XdndLeave), &mut drag)?;
        drop(key);
        site.conn.get_input_focus()?.reply()?;
        assert!(matches!(
            site.conn.poll_for_event()?,
            Some(Event::SelectionRequest(_))
        ));
        assert!(matches!(
            site.conn.poll_for_event()?,
            Some(Event::DestroyNotify(_))
        ));
        assert!(site.conn.poll_for_event()?.is_none());
        Ok(())
    }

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
