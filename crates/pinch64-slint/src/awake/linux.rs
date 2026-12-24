// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::future::poll_fn;
use std::rc::Rc;
use std::task::{Poll, Waker};

use x11rb::protocol::screensaver::ConnectionExt;
use x11rb::rust_connection::RustConnection;
use zbus::{Connection, Proxy};

/// Ask the desktop through its session bus. Without a desktop, a plain X
/// server blanks the screen by itself, so ask that too. Both forget the
/// request when the player's connection to them closes.
pub struct Request {
    end: Rc<End>,
    _server: Option<RustConnection>,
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

/// Hold the desktop's idle inhibition until `end`. Even if that comes before
/// the answer, take back what was granted.
async fn hold(bus: &Connection, end: &End) -> zbus::Result<()> {
    let desktop = Proxy::new(
        bus,
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
    )
    .await?;
    let cookie: u32 = desktop
        .call("Inhibit", &("Pinch64", "Playing a game"))
        .await?;
    end.wait().await;
    desktop.call("UnInhibit", &(cookie,)).await
}

/// Under Wayland the X server only shows other programs' windows.
fn suspend() -> Option<RustConnection> {
    if ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        return None;
    }
    let (server, _) = x11rb::connect(None).ok()?;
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
    use zbus::{Guid, connection::Builder, interface};

    use super::*;

    const COOKIE: u32 = 0x1234_5678;

    #[derive(Debug, PartialEq)]
    enum Call {
        Inhibit(String, String),
        UnInhibit(u32),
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
    }

    fn asked() -> Call {
        Call::Inhibit("Pinch64".into(), "Playing a game".into())
    }

    /// A bus with this one service, and the calls that it got.
    async fn desktop() -> (Connection, Connection, Arc<Mutex<Vec<Call>>>) {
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
            let (_service, player, calls) = desktop().await;
            let end = End::default();
            let game = async {
                while calls.lock().unwrap().is_empty() {
                    yield_now().await;
                }
                // The request lasts as long as the game.
                async_io::Timer::after(std::time::Duration::from_millis(50)).await;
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
            let (_service, player, calls) = desktop().await;
            let end = End::default();
            end.set();
            or(async { hold(&player, &end).await.unwrap() }, async {
                async_io::Timer::after(std::time::Duration::from_secs(20)).await;
                panic!("The request was never taken back.");
            })
            .await;
            assert_eq!(*calls.lock().unwrap(), [asked(), Call::UnInhibit(COOKIE)]);
        });
    }
}
