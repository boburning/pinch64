// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

fn options() -> Options {
    Options {
        cache: "private".into(),
        fields: 1,
        timeout: Duration::from_secs(1),
        renderer: None,
        expansion_pak: false,
        input: None,
        rsp_blocks: vec![],
        base: "base".into(),
        candidate: "candidate".into(),
        roms: vec!["rom".into()],
    }
}

fn report() -> Value {
    let segment = json!({"frames":3,"clock_hz":48681818,"clocks_per_sample":1521});
    let mut audio = segment.clone();
    audio["segments"] = json!([segment]);
    audio["pcm_sha256"] = json!("c".repeat(64));
    audio["incomplete"] = json!(false);
    let poll = json!({"guest_ticks":90,"bytes":[0,0,0,0],"count":2,"first":{"guest_ticks":50,"bytes":[128]}});
    json!({"fields":[{"index":1,"ticks":100,"outcome":"field","polls":[poll,null,null,null],
        "scanout":null,"audio":audio}], "cartridge_sha256":"image","expansion_pak":false,
        "renderer":null,"halt":null,"save":null,"eeprom_activity":null,"input_sha256":"a".repeat(64),
        "state_digest":"b".repeat(64),"audio":{"frames":3,"pcm_sha256":"c".repeat(64),"incomplete":false}})
}

#[test]
fn identical_malformed_reports_cannot_earn_a_checkpoint() {
    let options = options();
    let check = |r: &Value| options.check_case(r, &json!({}), "image");
    check(&report()).unwrap();
    for key in [
        "input_sha256",
        "eeprom_activity",
        "save",
        "renderer",
        "halt",
    ] {
        let mut sample = report();
        sample.as_object_mut().unwrap().remove(key);
        assert!(check(&sample).is_err(), "{key}");
    }
    for (path, value) in [
        (
            "/save",
            json!({"kind":"sram","busy":false,"bytes":32768,"changed":false}),
        ),
        ("/audio/incomplete", json!(true)),
        ("/cartridge_sha256", json!("different")),
        ("/fields/0/polls/0", json!({})),
        ("/fields/0/polls/0/bytes", json!([true])),
        ("/fields/0/polls/0/count", json!(1)),
        ("/fields/0/polls/0/first/guest_ticks", json!(99)),
        ("/fields/0/audio", json!(null)),
        ("/fields/0/audio/incomplete", json!(true)),
        ("/fields/0/audio/frames", json!(2)),
        ("/fields/0/audio/segments", json!([])),
        ("/fields/0/outcome", json!("no_field")),
        ("/fields", json!([])),
    ] {
        let mut sample = report();
        *sample.pointer_mut(path).unwrap() = value;
        assert!(check(&sample).is_err(), "{path}");
    }
    let mut legacy = report();
    legacy["fields"][0]["polls"][0] = json!({"bytes":[0],"guest_ticks":100});
    check(&legacy).unwrap();
}

#[test]
fn enforce_renderer_save_and_generated_work_on_the_selected_arm() {
    let mut options = options();
    let mut sample = report();
    let mut execution = json!({"rsp_blocks":{"enabled":true,"issued":{"generated":0}}});
    assert!(options.check_case(&sample, &execution, "image").is_err());
    execution["rsp_blocks"]["issued"]["generated"] = json!(1);
    sample["renderer"] = json!("device");
    options.renderer = Some("device".into());
    assert!(options.check_case(&sample, &execution, "image").is_err());
    sample["fields"][0]["scanout"] = json!({"width":640,"height":240,"rgb_sha256":"f".repeat(64)});
    options.check_case(&sample, &execution, "image").unwrap();
    sample["fields"][0]["scanout"]["capture_stage"] = json!("renderer_scanout");
    sample["save"] = json!({"kind":"eeprom","busy":false,"bytes":512,"changed":true,
        "initial_sha256":"a".repeat(64),"final_sha256":"b".repeat(64)});
    assert!(options.check_case(&sample, &execution, "image").is_err());
    sample["eeprom_activity"] = json!({"writes_accepted":0,"writes_busy":0,"reads_busy":0});
    options.check_case(&sample, &execution, "image").unwrap();
    sample["save"]["changed"] = json!(false);
    assert!(options.check_case(&sample, &execution, "image").is_err());
}
