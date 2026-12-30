// SPDX-License-Identifier: GPL-3.0-or-later

// Authored evidence, independent of the survey reader. The script and
// Controller Pak pins were recorded with the prior runner at b2228052.

use pinch64_artifacts::digest;
use serde_json::{Value, json};

pub const START: &str = "a25b6fcc9e49ac153124a88cd788105ba7714c8b0f83609df37ba575f55e3535";
pub const VARIED: &str = "858f51613872bf257e9fdc729d5f5e142bcd410ee8f0552da77350fa2879c46b";

pub fn report(image: &str, pak: bool) -> Value {
    let mut fields = Vec::new();
    for i in 1u32..=120 {
        let mut registers = vec!["0x00000000"; 14];
        registers[0] = "0x00003202";
        fields.push(json!({
            "index":i,"ticks":i*10,"outcome":"field",
            "scanout":{"capture_stage":"renderer_scanout","width":320,"height":240,
                "rgb_sha256":digest(&i.to_be_bytes())},
            "vi_memory":{"registers":registers,"physical":"0x00000000","length":4,"sha256":digest(&[0;4])},
            "rdp_draws":{"targets":[{"triangles":0,"texture_rectangles":0,"fill_rectangles":0}],
                "unassigned":0,"omitted":0},
            "audio":{"clock_hz":48_681_818,"clocks_per_sample":1104,"frames":1,
                "segments":[{"clock_hz":48_681_818,"clocks_per_sample":1104,"frames":1}],
                "pcm_sha256":digest(&[1;4]),"incomplete":false},
        }));
    }
    let profile = json!({"name":"exact","version":1,"costs":{}});
    let mut report = json!({"format":"pinch64-cartridge-run","version":2,"renderer":"test",
        "cartridge_sha256":image,"expansion_pak":false,"requested_fields":120,
        "fields":fields,"halt":null,"input":{"source":"script","script_sha256":if pak {VARIED}else{START}},
        "save":{"kind":"eeprom","bytes":512,"initial_sha256":digest(&[0xff;512])},
        "audio":{"frames":120,"pcm_sha256":digest(&[1;4*120]),"incomplete":false},
        "timing_contract":"exact","timing":{"schema":1,"requested":profile,
            "effective":[{"event":"boot","request":0,"ticks":0,"profile":profile}]}
    });
    if pak {
        report["paks"] = json!([{"kind":"controller","initial_sha256":"aa8fd4aba426dd6bef902fa6e081a4c6df6a266418288fd54f882b66b8b817e6"},null,null,null]);
    }
    report
}
