// SPDX-License-Identifier: GPL-3.0-or-later

//! Winit reports XdndActionPrivate and discards the source's actions.
//! Register an XDND proxy on our window. Winit keeps its own event queue.

use std::os::{fd::AsFd, unix::ffi::OsStrExt};
use std::path::PathBuf;
use std::rc::Rc;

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
                    if let Some(retired) = drag.take_if(|d| d.source == e.window)
                        && let Some(mut completion) =
                            retired.offer.as_ref().and_then(Offer::completion)
                    {
                        // A later window can reuse the same XID.
                        completion.source = None;
                    }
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
    source: Window,
    offer: Option<Offer>,
    copy: bool,
    dropped: Option<(Timestamp, WindowWrapper<&'a RustConnection>)>,
}

// The source is owed a single Finished from Drop until selection completes.
// Either side can retire the transfer first. Home can also disappear after
// the event loop has stopped, when aborting the listener won't poll it again.
pub(super) struct Completion {
    site: Rc<Proxy>,
    source: Option<Window>,
    accepted: bool,
}

impl Drop for Completion {
    fn drop(&mut self) {
        let Some(source) = self.source else { return };
        let _ = self.site.watch_source(source, EventMask::NO_EVENT);
        let _ = self
            .site
            .reply(source, self.site.atoms.XdndFinished, self.accepted);
        let _ = self.site.conn.flush();
    }
}

impl Offer {
    fn completion(&self) -> Option<Completion> {
        self.key.upgrade()?.pending.take()
    }
}

impl Drop for Offer {
    fn drop(&mut self) {
        self.completion();
    }
}

impl Proxy {
    // This dedicated connection watches only the proxy and a pending source.
    fn watch_source(&self, source: Window, mask: EventMask) -> Result<()> {
        self.conn
            .change_window_attributes(source, &ChangeWindowAttributesAux::new().event_mask(mask))?
            .check()?;
        Ok(())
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
            if drag.copy
                && let Some(key) = drag.offer.as_ref().and_then(|o| o.key.upgrade())
            {
                if source == self.proxy
                    || self
                        .watch_source(source, EventMask::STRUCTURE_NOTIFY)
                        .is_err()
                {
                    *current = None;
                    return Ok(());
                }
                key.pending.set(Some(Completion {
                    site: self.clone(),
                    source: Some(source),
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
        let drag = current.take().unwrap();
        let Some(offer) = drag.offer else {
            return Ok(());
        };
        let Some(mut completion) = offer.completion() else {
            return Ok(()); // Home already retired this transfer.
        };
        if reply.property == a.XdndSelection {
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
        let (conn, screen) = x11rb::connect(None)?;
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
        // Start at an accepted Position. Hold the request across the next Enter.
        let key = Rc::default();
        let mut drag = Some(Drag {
            source: id,
            offer: Some(Offer {
                target: site.target.clone(),
                key: Rc::downgrade(&key),
            }),
            copy: true,
            dropped: None,
        });
        let send = |source, kind| ClientMessageEvent::new(32, window, kind, [source, 0, 0, 0, 0]);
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
        drop(key);
        site.conn.get_input_focus()?.reply()?;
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
