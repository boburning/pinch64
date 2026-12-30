// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::fs;

const START_WORD: Word = [0x10, 0, 0, 0];
const EXTREME: Word = [0x80, 1, 0x80, 0x7f];

fn opening_words() -> Vec<Word> {
    let mut words = vec![NEUTRAL; 137];
    words[117] = START_WORD;
    words[136] = EXTREME;
    words
}

fn script(control: bool) -> String {
    let change = if control {
        ""
    } else {
        "116 0x1000 0 0\n118 0x0000 0 0\n"
    };
    format!("program {GAME}\nstart boot\n{change}136 0x8001 -128 127\nend 137\n")
}

fn report(control: Option<bool>) -> Value {
    let mut offered = [NEUTRAL; 137];
    let mut source = json!({"source":"default"});
    if let Some(withheld) = control {
        source = json!({"source":"script","script_sha256":digest(script(withheld).as_bytes())});
        offered[136] = EXTREME;
        if !withheld {
            offered[116..118].fill(START_WORD);
        }
    }
    let mut fields = vec![];
    let mut ports = vec![];
    for (i, state) in offered.into_iter().enumerate() {
        ports.extend([1].into_iter().chain(state).chain([0; 15]));
        let end = (i + 1) * 10;
        let mut poll = json!({"count":1,"guest_ticks":end,"bytes":state});
        if i == 0 {
            poll["count"] = json!(2);
            poll["first"] = json!({"guest_ticks":9,"bytes":state});
        } else if i == 116 {
            poll = Value::Null;
        }
        fields
            .push(json!({"index":i+1,"ticks":end,"outcome":"field","polls":[poll,null,null,null]}));
    }
    json!({"format":"pinch64-cartridge-run","version":2,"halt":null,"renderer":"test",
        "cartridge_sha256":GAME,"expansion_pak":false,"fields":fields,
        "save":{"kind":"eeprom","bytes":512,"initial_sha256":digest(&[0xff;512])},
        "requested_fields":137,"input":source,"input_sha256":digest(&ports)})
}

fn options() -> Options {
    Options {
        movie: "unused".into(),
        seed: None,
        write: None,
        replay: None,
        control: None,
        run: vec![],
        castle: false,
        baseline: None,
    }
}

fn load(root: &Path) -> Run {
    let path = root.join("seed.json");
    fs::write(&path, serde_json::to_vec(&report(None)).unwrap()).unwrap();
    Run::load(&path, BOOT).unwrap()
}

#[test]
fn neutral_projection_holds_start_before_it_is_consumed_and_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = options();
    let target = dir.path().join("scripts");
    options.write = Some(target.clone());
    let mut result = json!({});
    let words = opening_words();
    options
        .projected(&words, load(dir.path()), &mut result)
        .unwrap();
    assert_eq!(result["start_request"], 117);
    assert_eq!(
        fs::read_to_string(target.join("opening.txt")).unwrap(),
        script(false)
    );
    assert_eq!(
        fs::read_to_string(target.join("without-start.txt")).unwrap(),
        script(true)
    );
    assert!(
        options
            .projected(&words, load(dir.path()), &mut result)
            .is_err()
    );
    let mut exhausted = load(dir.path()).counts();
    exhausted.push(0);
    for counts in [
        vec![1; 117],
        [vec![1; 116], vec![2]].concat(),
        [vec![1; 117], vec![2]].concat(),
        exhausted,
    ] {
        assert!(project(&words, &counts).is_err());
    }
}

#[test]
fn distinguish_script_identity_offered_bytes_received_bytes_and_cadence() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = options();
    options.replay = Some(dir.path().join("positive.json"));
    options.control = Some(dir.path().join("control.json"));
    let check = |positive: &Value, control: &Value| -> Result<Value> {
        fs::write(
            options.replay.as_ref().unwrap(),
            serde_json::to_vec(positive)?,
        )?;
        fs::write(
            options.control.as_ref().unwrap(),
            serde_json::to_vec(control)?,
        )?;
        let mut result = json!({});
        options.projected(&opening_words(), load(dir.path()), &mut result)?;
        Ok(result)
    };
    let positive = report(Some(false));
    let mut control = report(Some(true));
    control["fields"][118]["polls"][0] = Value::Null;
    assert_eq!(
        check(&positive, &control).unwrap()["result"],
        "input_and_control_match_only"
    );
    for (path, new) in [
        ("/input", control["input"].clone()),
        ("/input_sha256", json!("bad")),
        ("/expansion_pak", json!(true)),
        ("/fields/0/polls/0/first/bytes/0", json!(1)),
    ] {
        let mut changed = positive.clone();
        *changed.pointer_mut(path).unwrap() = new;
        assert!(check(&changed, &control).is_err(), "{path}");
    }
    let mut moved = positive.clone();
    moved["fields"][116]["polls"][0] = json!({"count":1,"guest_ticks":1170,"bytes":START_WORD});
    moved["fields"][117]["polls"][0] = Value::Null;
    assert!(
        check(&moved, &control)
            .unwrap_err()
            .to_string()
            .contains("request 116: expected 0")
    );
    control["fields"][117]["polls"][0]["guest_ticks"] = json!(1179);
    assert!(
        check(&positive, &control)
            .unwrap_err()
            .to_string()
            .contains("request 117: control")
    );
    control["fields"][117]["polls"][0]["bytes"] = json!(START_WORD);
    assert!(
        check(&positive, &control)
            .unwrap_err()
            .to_string()
            .contains("request 117: controller")
    );
}

#[test]
fn castle_centers_only_axes_from_the_pinned_sample() {
    let mut samples = [NEUTRAL; 2048];
    samples[117] = START_WORD;
    samples[135] = [0x80, 0, 0, 0];
    samples[1610..1613].copy_from_slice(&[[0, 0, 1, 2], EXTREME, [16, 2, 127, 255]]);
    samples[2047] = [64, 0, 254, 254];
    let control = controls(&samples, true);
    assert_eq!(&control[..1611], &samples[..1611]);
    assert_eq!(control[1611..1613], [[128, 1, 0, 0], [16, 2, 0, 0]]);
    assert_eq!(control[2047], [64, 0, 0, 0]);
    assert_eq!(
        (
            CASTLE.request,
            CASTLE.scanout,
            CASTLE.positive,
            CASTLE.control
        ),
        (3514, 3584, 1774, 1774)
    );
    let withheld = controls(&samples, false);
    assert_eq!(withheld[117], NEUTRAL);
    assert_eq!(withheld[118..], samples[118..]);
}
