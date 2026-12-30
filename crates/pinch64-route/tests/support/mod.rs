// SPDX-License-Identifier: GPL-3.0-or-later

//! Synthetic v2 evidence shared by independent CLI and reader tests. No
//! report, clock or expected observation comes from an emulator run.

use serde_json::{Value, json};

pub const START: &str = "private-start";
pub const END: &str = "private-end";
pub const RESUME: &str = "private-resume";

pub const LOG: &[u8] = b"fieldcpu 100 200 0 0 8 0 0 0 0 0 0\n\
    private diagnostic \xff\n\
    fieldcpu 800 900 2 3 5 1 10 2 0 2 0\n\
    fieldcpu 810 940 2 3 4 1 10 2 0 2 0\n\
    fieldcpu 831 990 3 4 -2 1 10 2 0 3 0\n\
    fieldcpu 866 1100 3 4 90 2 12 3 1 3 2\n\
    fieldcpu 1866 2400 8 5 8000 3 15 3 2 5 2\n\
    fieldcpu 1916 2460 9 6 8010 4 16 4 3 6 2\n";

fn mark(name: &str, at: u64) -> Value {
    json!({"name":name,"kind":"mark","armed_request":0,"status":"matched",
        "request":at,"last_request":at+1,"ticks":(at+1)*100,"distance":0,
        "best":{"request":at,"distance":0}})
}

/// First held picture starts on request 1 and ends on 2. Two flips
/// follow before the last held picture starts on 4. The next two audio
/// batches after the first onset are 400 + 600 frames.
pub fn report() -> Value {
    let origins = [
        0x200000, 0x100000, 0x100000, 0x180000, 0x100000, 0x100000, 0x180000,
    ];
    let rows:Vec<_> = "abbaccd".chars().zip(origins).enumerate().map(|(i,(rgb,origin))| {
        let registers = [0x3302,origin,640,256,36,0x03e52239,525,3093,0x0c150c15,
            0x006c02ec,0x002501ff,0x000e0204,1024,1024].map(|n| format!("0x{n:08X}"));
        let n = [20,50,400,600,80,0,0][i];
        let audio = if n==0 {Value::Null} else {
            let segment = json!({"frames":n,"clock_hz":48_681_818,"clocks_per_sample":1521});
            let mut batch = segment.clone();
            batch["segments"] = json!([segment]);
            batch["incomplete"] = json!(false);
            batch["pcm_sha256"] = json!("e".repeat(64));
            batch
        };
        json!({"index":i+1,"ticks":(i+1)*100,"outcome":"field","audio":audio,
            "scanout":{"width":640,"height":240,"capture_stage":"renderer_scanout",
                "rgb_sha256":rgb.to_string().repeat(64)},
            "vi_memory":{"physical":registers[1],"length":1,"sha256":"f".repeat(64),"registers":registers}})
    }).collect();
    json!({
        "format":"pinch64-cartridge-run","version":2,"cartridge_sha256":"1".repeat(64),
        "renderer":"device","expansion_pak":false,"halt":null,"state_digest":"6".repeat(64),
        "requested_fields":12,"fields":rows,
        "audio":{"frames":1150,"incomplete":false,"pcm_sha256":"e".repeat(64)},
        "input":{"source":"route","route_sha256":"2".repeat(64)},
        "route":{"sha256":"2".repeat(64),"grid":"32x24","status":"completed",
            "actions":[mark(END,4),mark(START,1)]},
        "timing_contract":"exact",
    })
}

fn board(initial: &str, final_: &str) -> Value {
    json!({"kind":"eeprom","bytes":512,"initial_sha256":initial.repeat(64),
        "final_sha256":final_.repeat(64),"changed":initial!=final_,"busy":false})
}

/// Prefixes end on the two onsets, before their confirmation pictures.
/// Starting bytes `a`, earlier `b`, earned `c` and final `d` all differ.
pub fn saves() -> [Value; 5] {
    let mut play = report();
    play["route"]["script_out"] = json!({"requests":7,"written":true,"sha256":"3".repeat(64)});
    play["save"] = board("a", "d");
    play["save_written"] = json!(false);
    let prefix = |n, final_| {
        let mut run = play.clone();
        run.as_object_mut().unwrap().remove("route");
        run["fields"].as_array_mut().unwrap().truncate(n);
        run["requested_fields"] = json!(n);
        run["input"] = json!({"source":"script","script_sha256":"3".repeat(64)});
        run["save"] = board("a", final_);
        run["save_written"] = json!(true);
        run
    };
    let cold = |initial, hit| {
        let mut run = play.clone();
        run["input"]["route_sha256"] = json!("4".repeat(64));
        run["input_sha256"] = json!("5".repeat(64));
        run["save"] = board(initial, "d");
        run["route"] = json!({"sha256":"4".repeat(64),"grid":"32x24",
            "status":"completed","actions":[mark(RESUME,2)]});
        run["fields"].as_array_mut().unwrap().truncate(4);
        let colors = if hit { "aabb" } else { "aacc" };
        for (i, c) in colors.chars().enumerate() {
            run["fields"][i]["scanout"]["rgb_sha256"] = json!(c.to_string().repeat(64));
        }
        if !hit {
            run["route"]["status"] = json!("mark_missed");
            run["route"]["actions"] = json!([{"name":RESUME,"kind":"mark","armed_request":0,
                "status":"missed","best":{"request":2,"distance":500}}]);
        }
        run
    };
    let runs = [
        prefix(2, "b"),
        prefix(5, "c"),
        cold("b", false),
        cold("c", true),
    ];
    let [before, after, control, reload] = runs;
    [play, before, after, control, reload]
}
