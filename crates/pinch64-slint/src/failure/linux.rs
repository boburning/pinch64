// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::time::Duration;

use async_io::{Timer, block_on};
use futures_lite::future::or;
use zbus::zvariant::Value;
use zbus::{Connection, Proxy};

/// The most that a desktop which doesn't answer holds up the exit.
const PATIENCE: Duration = Duration::from_secs(3);

/// Ask the desktop to show this until the player dismisses it. A notification
/// needs none of the libraries whose absence it can be about, and stays when
/// this process ends.
pub fn notify(title: &str, text: &str) {
    block_on(or(
        async {
            // Not every desktop has the service, and a server has no desktop.
            if let Ok(bus) = Connection::session().await {
                let _ = send(&bus, title, text).await;
            }
        },
        async {
            Timer::after(PATIENCE).await;
        },
    ));
}

async fn send(bus: &Connection, title: &str, text: &str) -> zbus::Result<u32> {
    let desktop = Proxy::new(
        bus,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await?;
    // Where the text can have markup, a path or an option must not become some.
    let abilities: Vec<String> = desktop.call("GetCapabilities", &()).await?;
    let text = if abilities.iter().any(|it| it == "body-markup") {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    } else {
        text.to_owned()
    };
    // Critical ones stay, and show while the desktop holds others back.
    let hints = HashMap::from([("urgency", Value::U8(2))]);
    let never: i32 = 0;
    desktop
        .call(
            "Notify",
            &(
                "Pinch64",
                0u32,
                "dialog-error",
                title,
                text,
                Vec::<&str>::new(),
                hints,
                never,
            ),
        )
        .await
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use futures_lite::future::zip;
    use zbus::zvariant::OwnedValue;
    use zbus::{Guid, connection::Builder, interface};

    use super::*;

    type Shown = (String, String, u8, i32);

    struct Desktop {
        markup: bool,
        shown: Arc<Mutex<Vec<Shown>>>,
    }

    #[interface(name = "org.freedesktop.Notifications")]
    impl Desktop {
        fn get_capabilities(&self) -> Vec<&str> {
            let mut abilities = vec!["body", "persistence"];
            abilities.extend(self.markup.then_some("body-markup"));
            abilities
        }

        #[allow(clippy::too_many_arguments)]
        fn notify(
            &self,
            name: &str,
            replaces: u32,
            _icon: &str,
            title: String,
            text: String,
            actions: Vec<String>,
            hints: HashMap<String, OwnedValue>,
            expires: i32,
        ) -> u32 {
            assert_eq!((name, replaces, actions.len()), ("Pinch64", 0, 0));
            let urgency = u8::try_from(&hints["urgency"]).unwrap();
            let shown = (title, text, urgency, expires);
            self.shown.lock().unwrap().push(shown);
            7
        }
    }

    #[test]
    fn the_desktop_shows_the_text_as_it_is_until_it_is_dismissed() {
        for (markup, text) in [
            (false, "Cannot check /a & b/<c>"),
            (true, "Cannot check /a &amp; b/&lt;c&gt;"),
        ] {
            let shown = Arc::new(Mutex::new(Vec::new()));
            let desktop = Desktop {
                markup,
                shown: shown.clone(),
            };
            let sent = block_on(async {
                let (service, player) = UnixStream::pair().unwrap();
                let (_service, player) = zip(
                    Builder::async_io_unix_stream(service)
                        .server(Guid::generate())
                        .unwrap()
                        .p2p()
                        .serve_at("/org/freedesktop/Notifications", desktop)
                        .unwrap()
                        .build(),
                    Builder::async_io_unix_stream(player).p2p().build(),
                )
                .await;
                let _service = _service.unwrap();
                send(&player.unwrap(), "Title", "Cannot check /a & b/<c>").await
            });
            assert_eq!(sent.unwrap(), 7);
            let critical = 2;
            let never = 0;
            assert_eq!(
                *shown.lock().unwrap(),
                [("Title".into(), text.into(), critical, never)]
            );
        }
    }
}
