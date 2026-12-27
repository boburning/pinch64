// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::future::poll_fn;
use std::rc::Rc;
use std::task::{Poll, Waker};
use std::time::Duration;

use x11rb::connection::RequestConnection;
use x11rb::protocol::dpms::{self, ConnectionExt as _, DPMSMode};
use x11rb::protocol::screensaver::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, ScreenSaver};
use x11rb::xcb_ffi::XCBConnection;
use zbus::{Connection, Proxy, connection::Builder};

/// Ask the desktop through its session bus. Without a desktop, a plain X
/// server blanks the screen by itself, so ask that too. Both forget the
/// request when the player's connection to them closes.
pub struct Request {
    end: Rc<End>,
    _server: Option<XCBConnection>,
}

impl Request {
    pub fn new() -> Self {
        let end = Rc::new(End::default());
        let ended = end.clone();
        // Not every desktop has the service.
        let _ = slint::spawn_local(async move {
            if let Ok(bus) = Connection::session().await {
                let _ = hold(&bus, &ended).await;
            }
        });
        Self {
            end,
            _server: suspend(),
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        self.end.set();
    }
}

#[derive(Default)]
struct End {
    done: Cell<bool>,
    waker: RefCell<Option<Waker>>,
}

impl End {
    fn set(&self) {
        self.done.set(true);
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }

    async fn wait(&self) {
        poll_fn(|context| {
            if self.done.get() {
                return Poll::Ready(());
            }
            self.waker.replace(Some(context.waker().clone()));
            Poll::Pending
        })
        .await;
    }
}

async fn desktop(bus: &Connection) -> zbus::Result<Proxy<'_>> {
    Proxy::new(
        bus,
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
    )
    .await
}

/// A stuck service must not collect requests.
const ANSWER: Duration = Duration::from_secs(5);

/// Not every desktop knows this call, and then nothing changes.
pub fn wake() {
    let _ = slint::spawn_local(async move {
        let _ = async {
            let bus = Builder::session()?.method_timeout(ANSWER).build().await?;
            report_use(&bus).await
        }
        .await;
    });
    let _ = light();
}

async fn report_use(bus: &Connection) -> zbus::Result<()> {
    desktop(bus).await?.call("SimulateUserActivity", &()).await
}

/// Hold the desktop's idle inhibition until `end`. Even if that comes before
/// the answer, take back what was granted.
async fn hold(bus: &Connection, end: &End) -> zbus::Result<()> {
    let desktop = desktop(bus).await?;
    let cookie: u32 = desktop
        .call("Inhibit", &("Pinch64", "Playing a game"))
        .await?;
    end.wait().await;
    desktop.call("UnInhibit", &(cookie,)).await
}

/// Under Wayland the X server only shows other programs' windows.
fn server() -> Option<XCBConnection> {
    if ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        return None;
    }
    Some(crate::x11::connect().ok()?.0)
}

/// End the X server's own screen saver and turn the screen back on.
fn light() -> Option<()> {
    let server = server()?;
    server.force_screen_saver(ScreenSaver::RESET).ok()?;
    if server
        .extension_information(dpms::X11_EXTENSION_NAME)
        .ok()?
        .is_some()
    {
        let screen = server.dpms_info().ok()?.reply().ok()?;
        if screen.state && screen.power_level != DPMSMode::ON {
            server.dpms_force_level(DPMSMode::ON).ok()?;
        }
    }
    // Wait until the server has seen it all.
    server.get_input_focus().ok()?.reply().ok()?;
    Some(())
}

fn suspend() -> Option<XCBConnection> {
    let server = server()?;
    server
        .screensaver_query_version(1, 1)
        .ok()?
        .reply()
        .ok()
        .filter(|version| (version.server_major_version, version.server_minor_version) >= (1, 1))?;
    server.screensaver_suspend(1).ok()?.check().ok()?;
    Some(server)
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use async_io::block_on;
    use futures_lite::future::{or, yield_now, zip};
    use zbus::{Guid, interface};

    use super::*;

    // Force a blank on a private server only. No sleep or desktop service.
    #[test]
    #[ignore = "set PINCH64_TEST_XVFB=1 on a private Xvfb display without Wayland"]
    fn wakes_the_x_screen_and_can_hold_it_during_play() -> Result<(), Box<dyn std::error::Error>> {
        use x11rb::{connection::Connection, protocol::screensaver::State};

        assert_eq!(
            std::env::var("PINCH64_TEST_XVFB").as_deref(),
            Ok("1"),
            "only blank a private Xvfb display"
        );
        let (observer, screen) = crate::x11::connect()?;
        let root = observer.setup().roots[screen].root;
        observer.force_screen_saver(ScreenSaver::ACTIVE)?.check()?;
        let state = || observer.screensaver_query_info(root)?.reply();
        assert_eq!(state()?.state, u8::from(State::ON));
        light().expect("wake the X screen");
        assert_eq!(state()?.state, u8::from(State::OFF));
        let hold = suspend().expect("suspend the X screen saver");
        assert_ne!(
            observer.setup().resource_id_base,
            hold.setup().resource_id_base
        );
        Ok(())
    }

    const COOKIE: u32 = 0x1234_5678;

    #[derive(Debug, PartialEq)]
    enum Call {
        Inhibit(String, String),
        UnInhibit(u32),
        Used,
    }

    struct Desktop(Arc<Mutex<Vec<Call>>>);

    #[interface(name = "org.freedesktop.ScreenSaver")]
    impl Desktop {
        fn inhibit(&self, name: String, reason: String) -> u32 {
            self.0.lock().unwrap().push(Call::Inhibit(name, reason));
            COOKIE
        }

        #[zbus(name = "UnInhibit")]
        fn uninhibit(&self, cookie: u32) {
            self.0.lock().unwrap().push(Call::UnInhibit(cookie));
        }

        fn simulate_user_activity(&self) {
            self.0.lock().unwrap().push(Call::Used);
        }
    }

    fn asked() -> Call {
        Call::Inhibit("Pinch64".into(), "Playing a game".into())
    }

    /// A bus with this one service, and the calls that it got.
    async fn stand_in() -> (Connection, Connection, Arc<Mutex<Vec<Call>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (service, player) = UnixStream::pair().unwrap();
        let (service, player) = zip(
            Builder::async_io_unix_stream(service)
                .server(Guid::generate())
                .unwrap()
                .p2p()
                .serve_at("/org/freedesktop/ScreenSaver", Desktop(calls.clone()))
                .unwrap()
                .build(),
            Builder::async_io_unix_stream(player).p2p().build(),
        )
        .await;
        (service.unwrap(), player.unwrap(), calls)
    }

    #[test]
    fn the_desktop_is_asked_once_and_released_with_its_cookie() {
        block_on(async {
            let (_service, player, calls) = stand_in().await;
            let end = End::default();
            let game = async {
                while calls.lock().unwrap().is_empty() {
                    yield_now().await;
                }
                // The request lasts as long as the game.
                async_io::Timer::after(Duration::from_millis(50)).await;
                assert_eq!(*calls.lock().unwrap(), [asked()]);
                end.set();
            };
            let (held, ()) = zip(hold(&player, &end), game).await;
            held.unwrap();
            assert_eq!(*calls.lock().unwrap(), [asked(), Call::UnInhibit(COOKIE)]);
        });
    }

    #[test]
    fn a_game_paused_before_the_answer_leaves_no_request_behind() {
        block_on(async {
            let (_service, player, calls) = stand_in().await;
            let end = End::default();
            end.set();
            or(async { hold(&player, &end).await.unwrap() }, async {
                async_io::Timer::after(Duration::from_secs(20)).await;
                panic!("The request was never taken back.");
            })
            .await;
            assert_eq!(*calls.lock().unwrap(), [asked(), Call::UnInhibit(COOKIE)]);
        });
    }

    #[test]
    fn a_gamepad_in_a_menu_counts_as_use() {
        block_on(async {
            let (_service, player, calls) = stand_in().await;
            report_use(&player).await.unwrap();
            assert_eq!(*calls.lock().unwrap(), [Call::Used]);
        });
    }
}
