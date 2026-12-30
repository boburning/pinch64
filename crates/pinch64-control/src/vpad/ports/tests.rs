// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::peer::{Peer, TIMEOUT, serve};

struct FakePad {
    name: String,
    changes: Vec<Changes>,
    closed: bool,
}

impl Gamepad for FakePad {
    fn open(name: String) -> Result<Self> {
        Ok(Self {
            name,
            changes: vec![],
            closed: false,
        })
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn event_node(&self, _: &AtomicBool) -> Result<String> {
        Ok(format!("event{}", self.name.chars().last().unwrap()))
    }
    fn set(&mut self, changes: Changes) -> Result<()> {
        assert!(!self.closed);
        self.changes.push(changes);
        Ok(())
    }
    fn played(&self) -> bool {
        self.name.ends_with("-4")
    }
    fn close(&mut self) -> Result<()> {
        self.closed = true;
        Ok(())
    }
}

fn observe(peer: &mut Peer, field: usize, ports: &[Value]) -> Result<()> {
    peer.expect(json!({"op":"observe"}))?;
    peer.reply(json!({"session":"test","timeline":0,"field":field,"ports":ports}))
}

fn step(peer: &mut Peer, start: usize, n: usize, states: &Value) -> Result<()> {
    peer.expect(json!({"op":"step","fields":n}))?;
    let fields = (start..start + n)
        .map(|field| {
            json!({
                "timeline":0,"field":field,"outcome":"field","ports":states,
            })
        })
        .collect::<Vec<_>>();
    peer.reply(json!({"stop":"fields","ran":n,"next_field":start+n,"fields":fields}))
}

fn four_pads(peer: &mut Peer) -> Result<()> {
    let mut ports = vec![
        json!({"port":1,"path":"event2"}),
        json!({"port":2,"path":"event4"}),
        json!({"port":3,"path":"event1"}),
        json!({"port":4,"path":"event3"}),
    ];
    peer.reply(json!({"session":"test"}))?;
    observe(peer, 0, &ports)?;
    for index in [2, 0, 3, 1] {
        ports[index]["sdl"] = json!({"buttons":["east"]});
        observe(peer, 0, &ports)?;
        ports[index]["sdl"] = json!({"buttons":[]});
    }
    // The adapter's states in SDL units, allowing a one-unit difference.
    let mut readings = [
        json!({"buttons":["south"],"left_x":16511,"left_y":-8321,"right_x":0,"right_y":0,"left_trigger":0,"right_trigger":0}),
        json!({"buttons":["west"],"left_x":0,"left_y":0,"right_x":0,"right_y":0,"left_trigger":32767,"right_trigger":0}),
        json!({"buttons":["dpad_up"],"left_x":0,"left_y":0,"right_x":32766,"right_y":0,"left_trigger":0,"right_trigger":0}),
        json!({"buttons":["right_shoulder","start"],"left_x":-25472,"left_y":0,"right_x":0,"right_y":0,"left_trigger":0,"right_trigger":0}),
    ];
    let mut expected = [
        json!({"buttons":"0x8000","x":64,"y":32}),
        json!({"buttons":"0x6000","x":0,"y":0}),
        json!({"buttons":"0x0801","x":0,"y":0}),
        json!({"buttons":"0x1010","x":-100,"y":0}),
    ];
    for field in 0..4 {
        for (port, state) in ports.iter_mut().zip(&readings) {
            port["sdl"] = state.clone();
        }
        observe(peer, field, &ports)?;
        step(peer, field, 1, &json!(expected))?;
        readings.rotate_left(1);
        expected.rotate_left(1);
    }
    step(peer, 4, 30, &json!(expected))?;
    for (index, port) in ports.iter_mut().enumerate() {
        port["rumble"] = json!({"on": index == 1,"refused":false});
    }
    observe(peer, 34, &ports)?;
    ports[2]["sdl"] = json!({"buttons":["south"]});
    observe(peer, 34, &ports)?;
    ports[2]["path"] = Value::Null;
    ports[2]["sdl"] = Value::Null;
    observe(peer, 34, &ports)?;
    expected[2] = Value::Null;
    step(peer, 34, 1, &json!(expected))?;
    ports[2]["path"] = json!("event5");
    observe(peer, 35, &ports)?;
    expected[2] = json!({"buttons":"0x0000","x":0,"y":0});
    step(peer, 35, 1, &json!(expected))?;
    peer.expect_closed()
}

#[test]
fn discovery_order_controls_rotations_rumble_and_which_pad_is_replaced() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("control");
    let server = serve(&path, four_pads)?;
    let stop = AtomicBool::new(false);
    let mut report = json!({});
    let mut pads = Vec::<FakePad>::new();
    let nodes = (0..4)
        .map(|_| published(&mut pads, &mut report, &stop))
        .collect::<Result<Vec<_>>>()?;
    let session = Session::connect(&path, TIMEOUT)?;
    let mut driver = Driver {
        session,
        report: &mut report,
        stop: &stop,
        timeout: TIMEOUT,
        field: 0,
    };
    let order = driver.inputs(&mut pads, &nodes)?;
    assert_eq!(order, [2, 0, 3, 1]);
    let target = order.iter().position(|&port| port == 1).unwrap();
    driver.rumble(1, &pads[target])?;
    driver.hotplug(&mut pads, order, 1)?;
    drop(driver);
    server.join().unwrap()?;
    assert_eq!(pads[0].changes[0], &[(0x131, 1)]);
    assert_eq!(pads[0].changes[2], &[(0x11, -1), (3, 32767)]);
    assert_eq!(pads[0].changes.last().unwrap(), &&[(0x130, 1)][..]);
    assert!(pads[0].closed);
    assert!(pads[1..].iter().all(|p| !p.closed));
    assert_eq!(report["ports"][&pads[0].name], Value::Null);
    assert_eq!(report["ports"][&pads[4].name], 3);
    assert!(
        report["checks"]
            .as_object()
            .unwrap()
            .values()
            .all(|v| v == true),
        "{report}"
    );
    Ok(())
}

#[test]
fn stale_routes_extra_buttons_and_off_by_two_axes_are_refused() {
    let nodes = ["one", "two", "three", "four"].map(str::to_owned);
    let ports = ["one", "two", "one", "four"].map(|path| json!({"path":path}));
    assert_eq!(assignment(&ports, &nodes), None);
    let mut sdl = json!({"buttons":["west"],"left_trigger":32765,
        "left_x":0,"left_y":0,"right_x":0,"right_y":0,"right_trigger":0});
    assert!(!PLAYERS[1].matches(&sdl));
    sdl["left_trigger"] = json!(32766);
    assert!(PLAYERS[1].matches(&sdl));
    sdl["buttons"] = json!(["west", "east"]);
    assert!(!PLAYERS[1].matches(&sdl));
}

#[test]
fn a_wrong_motor_keeps_the_last_observation_even_if_the_next_request_fails() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("control");
    let server = serve(&path, |peer| {
        peer.reply(json!({"session":"test"}))?;
        step(peer, 0, 30, &json!([null, null, null, null]))?;
        let ports = [1, 2, 3, 4].map(|n| json!({"port":n,"rumble":{"on":n==1,"refused":false}}));
        observe(peer, 30, &ports)?;
        peer.expect(json!({"op":"observe"}))?;
        peer.reply(json!({"ok":false,"error":"lost observation"}))?;
        peer.expect_closed()
    })?;
    let mut report = json!({});
    let stop = AtomicBool::new(false);
    let session = Session::connect(&path, TIMEOUT)?;
    let mut driver = Driver {
        session,
        report: &mut report,
        stop: &stop,
        timeout: TIMEOUT,
        field: 0,
    };
    assert!(driver.rumble(3, &FakePad::open("pad-4".into())?).is_err());
    drop(driver);
    server.join().unwrap()?;
    assert_eq!(report["rumble"][0]["on"], true);
    assert_eq!(report["rumble"][3]["on"], false);
    assert_eq!(
        report["checks"]["the adapter asked port 4's pad to vibrate"],
        false
    );
    Ok(())
}
