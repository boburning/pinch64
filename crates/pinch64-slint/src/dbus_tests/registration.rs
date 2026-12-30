// SPDX-License-Identifier: GPL-3.0-or-later

//! Play the accessibility bus and registry, and ask about the player while it registers.
//! Orca does so and waits for each answer, 15 seconds long just after a start (#2547).

use accesskit::{ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, TreeUpdate};
use async_io::{Async, Timer};
use futures_lite::future::{block_on, or};
use std::{
    env, io,
    os::unix::net::UnixListener,
    process::{Child, Command, Stdio},
    sync::mpsc::{Sender, channel},
    time::Duration,
};
use zbus::{
    Connection, Guid,
    connection::Builder,
    fdo, interface,
    object_server::ResponseDispatchNotifier,
    zvariant::{OwnedObjectPath, OwnedValue},
};

const TEST: &str =
    "dbus_tests::registration::a_screen_reader_gets_answers_while_the_player_registers";
const CLIENT: &str = "PINCH64_TEST_ACCESSIBILITY_CLIENT";
const NAME: &str = ":1.7";
const REGISTRY: &str = ":1.0";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
/// Bounds only a failure. The client answers at once or not at all.
const LIMIT: Duration = Duration::from_secs(10);

/// An object as AT-SPI names it: the connection and the path.
type Object = (String, OwnedObjectPath);

#[derive(Debug, PartialEq)]
enum Answer {
    Version(zbus::Result<String>),
    Role(zbus::Result<u32>),
    Parent(zbus::Result<Object>),
}

/// Read a property of the client's root.
async fn property(bus: &Connection, interface: &str, name: &str) -> zbus::Result<OwnedValue> {
    bus.call_method(
        Some(NAME),
        ROOT,
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &(interface, name),
    )
    .await?
    .body()
    .deserialize()
}

/// The part of a message bus that a client needs before its first call.
struct Daemon(Option<Sender<Answer>>);

#[interface(name = "org.freedesktop.DBus")]
impl Daemon {
    /// Ask on the accessibility bus as soon as the client has its name.
    async fn hello(&self, #[zbus(connection)] bus: &Connection) -> ResponseDispatchNotifier<&str> {
        let (response, sent) = ResponseDispatchNotifier::new(NAME);
        if let Some(answers) = self.0.clone() {
            let conn = bus.clone();
            bus.executor()
                .spawn(
                    async move {
                        sent.await;
                        let version =
                            property(&conn, "org.a11y.atspi.Application", "AtspiVersion").await;
                        let version = version.and_then(|v| Ok(v.try_into()?));
                        let _ = answers.send(Answer::Version(version));
                    },
                    "first question",
                )
                .detach();
        }
        response
    }
    fn add_match(&self, _rule: &str) {}
    fn remove_match(&self, _rule: &str) {}
    fn get_name_owner(&self, _name: &str) -> &str {
        REGISTRY
    }
}

/// Accessibility is on for this session.
struct Status;

#[interface(name = "org.a11y.Status")]
impl Status {
    #[zbus(property)]
    fn is_enabled(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn screen_reader_enabled(&self) -> bool {
        true
    }
}

struct Registry(Sender<Answer>);

#[interface(name = "org.a11y.atspi.Socket")]
impl Registry {
    /// Ask before answering. No later moment can prove that the client was ready.
    async fn embed(
        &self,
        client: Object,
        #[zbus(connection)] bus: &Connection,
    ) -> fdo::Result<Object> {
        let accessible = "org.a11y.atspi.Accessible";
        let role = bus
            .call_method(
                Some(client.0.as_str()),
                &client.1,
                Some(accessible),
                "GetRole",
                &(),
            )
            .await
            .and_then(|reply| reply.body().deserialize());
        let _ = self.0.send(Answer::Role(role));
        let parent = property(bus, accessible, "Parent").await;
        let parent = parent.and_then(|v| Ok(v.try_into()?));
        let _ = self.0.send(Answer::Parent(parent));
        Ok((REGISTRY.into(), OwnedObjectPath::try_from(ROOT).unwrap()))
    }
}

struct Window;

impl ActivationHandler for Window {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        None
    }
}
impl ActionHandler for Window {
    fn do_action(&mut self, _request: ActionRequest) {}
}
impl DeactivationHandler for Window {
    fn deactivate_accessibility(&mut self) {}
}

/// This test's own process, running only the client. It never outlives the test.
struct Player(Child);

impl Player {
    fn start(address: &str) -> io::Result<Self> {
        // The client library reads the addresses from its environment.
        Command::new(env::current_exe()?)
            .args(["--exact", TEST])
            .env(CLIENT, "1")
            .env("DBUS_SESSION_BUS_ADDRESS", address)
            .env("AT_SPI_BUS_ADDRESS", address)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map(Self)
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn within_limit<T>(work: impl Future<Output = zbus::Result<T>>) -> zbus::Result<T> {
    or(work, async {
        Timer::after(LIMIT).await;
        Err(io::Error::from(io::ErrorKind::TimedOut).into())
    })
    .await
}

async fn serve(
    listener: &Async<UnixListener>,
    first: Option<Sender<Answer>>,
    registry: Sender<Answer>,
) -> zbus::Result<Connection> {
    let (stream, _) = listener.accept().await?;
    Builder::async_io_unix_stream(stream.into_inner()?)
        .server(Guid::generate())?
        .p2p()
        .method_timeout(LIMIT)
        .serve_at("/org/freedesktop/DBus", Daemon(first))?
        .serve_at("/org/a11y/bus", Status)?
        .serve_at(ROOT, Registry(registry))?
        .build()
        .await
}

#[test]
fn a_screen_reader_gets_answers_while_the_player_registers() {
    if env::var_os(CLIENT).is_some() {
        let _adapter = accesskit_unix::Adapter::new(Window, Window, Window);
        io::copy(&mut io::stdin(), &mut io::sink()).unwrap();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("bus");
    let listener = Async::<UnixListener>::bind(&socket).unwrap();
    let _player = Player::start(&format!("unix:path={}", socket.display())).unwrap();
    let (asked, answers) = channel();
    let _session = block_on(within_limit(serve(&listener, None, asked.clone()))).unwrap();
    let _accessibility =
        block_on(within_limit(serve(&listener, Some(asked.clone()), asked))).unwrap();
    // The answers can overtake each other on their way here.
    let got: Vec<_> = (0..3)
        .map(|_| answers.recv_timeout(LIMIT * 2).unwrap())
        .collect();
    let registry = (REGISTRY.into(), OwnedObjectPath::try_from(ROOT).unwrap());
    for expected in [
        Answer::Version(Ok("2.1".into())),
        Answer::Role(Ok(75)), // ATSPI_ROLE_APPLICATION
        Answer::Parent(Ok(registry)),
    ] {
        assert!(got.contains(&expected), "{expected:?} missing in {got:?}");
    }
}
