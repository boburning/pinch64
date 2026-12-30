// SPDX-License-Identifier: GPL-3.0-or-later
//! One connection keeps Xvfb alive across all the player sessions. There is
//! no window manager. Select only viewable root children of the launched PID.

use super::Session;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    errors::ReplyError,
    protocol::{
        ErrorKind,
        xproto::{
            Atom, AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, ImageFormat, ImageOrder,
            InputFocus, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MapState, Window,
        },
        xtest,
    },
    rust_connection::RustConnection,
};

pub(super) struct Display {
    connection: RustConnection,
    root: Window,
    pid: Atom,
    protocols: Atom,
    delete: Atom,
}

fn red_fraction(pixels: &[u8], width: u16, height: u16, little_endian: bool) -> Result<f64> {
    let width = usize::from(width);
    let height = usize::from(height);
    ensure!(
        width > 0 && height > 0 && pixels.len() == 4 * width * height,
        "unexpected pixel format for the player window"
    );
    let [r, g, b] = if little_endian { [2, 1, 0] } else { [1, 2, 3] };
    let red = pixels
        .chunks_exact(width * 4)
        .step_by(4)
        .flat_map(|row| row.as_chunks::<4>().0.iter())
        .filter(|px| px[r] >= 224 && px[g] <= 32 && px[b] <= 32)
        .count();
    Ok(red as f64 / (width * height.div_ceil(4)) as f64)
}

impl Display {
    pub(super) fn open() -> Result<Self> {
        let (connection, screen) =
            x11rb::connect(None).context("use xvfb-run with a 24-bit screen")?;
        let atom = |name: &[u8]| -> Result<Atom> {
            Ok(connection.intern_atom(false, name)?.reply()?.atom)
        };
        Ok(Self {
            root: connection.setup().roots[screen].root,
            pid: atom(b"_NET_WM_PID")?,
            protocols: atom(b"WM_PROTOCOLS")?,
            delete: atom(b"WM_DELETE_WINDOW")?,
            connection,
        })
    }

    fn candidate(&self, window: Window, pid: u32, picture: bool) -> Result<Option<f64>> {
        let conn = &self.connection;
        let owner = conn
            .get_property(false, window, self.pid, AtomEnum::CARDINAL, 0, 2)?
            .reply()?;
        if owner.bytes_after != 0
            || !owner
                .value32()
                .is_some_and(|mut values| values.next() == Some(pid) && values.next().is_none())
            || conn.get_window_attributes(window)?.reply()?.map_state != MapState::VIEWABLE
        {
            return Ok(None);
        }
        if !picture {
            return Ok(Some(0.0));
        }
        let bounds = conn.get_geometry(window)?.reply()?;
        ensure!(
            conn.setup()
                .pixmap_formats
                .iter()
                .any(|f| f.depth == bounds.depth && f.bits_per_pixel == 32),
            "use a 24-bit Xvfb screen"
        );
        let image = conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                window,
                0,
                0,
                bounds.width,
                bounds.height,
                u32::MAX,
            )?
            .reply()?;
        let red = red_fraction(
            &image.data,
            bounds.width,
            bounds.height,
            conn.setup().image_byte_order == ImageOrder::LSB_FIRST,
        )?;
        Ok((red > 0.2).then_some(red))
    }

    pub(super) fn wait(
        &self,
        player: &mut Session,
        save: Option<(&Path, &[u8])>,
    ) -> Result<(Window, f64)> {
        let deadline = Instant::now() + Duration::from_secs(120);
        // There is no window manager on Xvfb. After a launcher window
        // closes, the next player can receive FocusOut as it maps, pausing
        // the guest before the first save. Activate only this child's own
        // visible window before waiting for its picture and save together.
        let mut focus = save.is_some();
        loop {
            let pid = player.running()?;
            let ready = save
                .is_none_or(|(path, expected)| fs::read(path).is_ok_and(|bytes| bytes == expected));
            if ready || focus {
                for window in self.connection.query_tree(self.root)?.reply()?.children {
                    match self.candidate(window, pid, save.is_some() && !focus) {
                        Ok(Some(_)) if focus => {
                            self.focus(window)?;
                            focus = false;
                            break;
                        }
                        Ok(Some(red)) => return Ok((window, red)),
                        Ok(None) => {}
                        // A transient window can vanish after the tree query.
                        Err(err)
                            if matches!(err.downcast_ref::<ReplyError>(),
                            Some(ReplyError::X11Error(x)) if matches!(x.error_kind, ErrorKind::Window | ErrorKind::Drawable)) =>
                            {}
                        Err(err) => return Err(err),
                    }
                }
            }
            if Instant::now() >= deadline {
                ensure!(ready, "did not find the expected 32 KiB SRAM");
                ensure!(
                    save.is_none(),
                    "did not find the guest picture in the player window"
                );
                anyhow::bail!("the player window did not appear");
            }
            sleep(Duration::from_millis(250));
        }
    }

    pub(super) fn close(&self, window: Window) -> Result<()> {
        let protocols = self
            .connection
            .get_property(false, window, self.protocols, AtomEnum::ATOM, 0, u32::MAX)?
            .reply()?;
        ensure!(
            protocols
                .value32()
                .is_some_and(|mut values| values.any(|a| a == self.delete)),
            "the player does not support window close"
        );
        let message = ClientMessageEvent::new(
            32,
            window,
            self.protocols,
            [self.delete, CURRENT_TIME, 0, 0, 0],
        );
        self.connection
            .send_event(false, window, EventMask::NO_EVENT, message)?
            .check()?;
        Ok(())
    }

    pub(super) fn focus(&self, window: Window) -> Result<()> {
        self.connection
            .set_input_focus(InputFocus::PARENT, window, CURRENT_TIME)?
            .check()?;
        sleep(Duration::from_millis(500));
        Ok(())
    }

    pub(super) fn press(&self, keys: &[u32]) -> Result<()> {
        let conn = &self.connection;
        let (lo, hi) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let map = conn.get_keyboard_mapping(lo, hi - lo + 1)?.reply()?;
        let columns = map.keysyms_per_keycode;
        ensure!(columns > 0, "empty keyboard mapping");
        for &key in keys {
            let index = map
                .keysyms
                .chunks_exact(usize::from(columns))
                .position(|row| row[0] == key)
                .context("missing Xvfb key")?;
            let code = u8::try_from(index)? + lo;
            for kind in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
                xtest::fake_input(conn, kind, code, CURRENT_TIME, NONE, 0, 0, 0)?.check()?;
                sleep(Duration::from_millis(150));
            }
            sleep(Duration::from_millis(300));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truecolor_byte_orders_and_sampling_grid() -> Result<()> {
        for (little, px) in [(true, [32, 32, 224, 0]), (false, [0, 224, 32, 32])] {
            let mut data = px.repeat(15);
            data[0..4].fill(0);
            data[12..24].fill(0); // unsampled second row
            assert_eq!(red_fraction(&data, 3, 5, little)?, 5. / 6.);
            assert_eq!(red_fraction(&data, 3, 5, !little)?, 0.);
            assert!(red_fraction(&data, 3, 4, little).is_err());
        }
        assert!(red_fraction(&[], 0, 0, true).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires an isolated 24-bit Xvfb screen"]
    fn xvfb_pid_filter_picture_key_input_and_client_close() -> Result<()> {
        use x11rb::{
            COPY_DEPTH_FROM_PARENT,
            protocol::{
                Event,
                xproto::{CreateWindowAux, PropMode, WindowClass},
            },
            wrapper::ConnectionExt as _,
        };
        let display = Display::open()?;
        let conn = &display.connection;
        let window = conn.generate_id()?;
        let attrs = CreateWindowAux::new()
            .background_pixel(0xff0000)
            .event_mask(EventMask::KEY_PRESS);
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            display.root,
            0,
            0,
            64,
            64,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &attrs,
        )?
        .check()?;
        conn.change_property32(
            PropMode::REPLACE,
            window,
            display.pid,
            AtomEnum::CARDINAL,
            &[1234],
        )?
        .check()?;
        conn.change_property32(
            PropMode::REPLACE,
            window,
            display.protocols,
            AtomEnum::ATOM,
            &[display.delete],
        )?
        .check()?;
        assert_eq!(display.candidate(window, 1234, true)?, None);
        conn.map_window(window)?.check()?;
        assert_eq!(display.candidate(window, 1234, true)?, Some(1.));
        assert_eq!(display.candidate(window, 4321, true)?, None);
        let mut owner = Session::start(std::process::Command::new("sleep").arg("20"))?;
        conn.change_property32(
            PropMode::REPLACE,
            window,
            display.pid,
            AtomEnum::CARDINAL,
            &[owner.running()?],
        )?
        .check()?;
        let save = tempfile::NamedTempFile::new()?;
        assert_eq!(
            display.wait(&mut owner, Some((save.path(), &[])))?,
            (window, 1.)
        );
        assert_eq!(conn.get_input_focus()?.reply()?.focus, window);
        display.press(&[xkeysym::key::Tab])?;
        display.close(window)?;
        let (mut tab, mut close) = (false, false);
        while let Some(event) = conn.poll_for_event()? {
            match event {
                Event::KeyPress(event) => tab |= event.event == window,
                Event::ClientMessage(event) => {
                    close |= event.window == window && event.data.as_data32()[0] == display.delete
                }
                _ => {}
            }
        }
        assert!(tab && close);
        Ok(())
    }
}
