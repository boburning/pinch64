// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

const assert = require("node:assert/strict");
const createSearch = require("../../site/app.js");

// Match the generated attributes. Title letters and version digits can be
// present in the folded text even when the requested edition doesn't exist.
const records = [
  { id: "kart", dataset: { search: "mario kart 64 usa revision 0 ntsc u", identity: "NTSC-U USA, revision 0" } },
  { id: "ntsc", dataset: { search: "juicn 64 ntsc v1 0", identity: "NTSC, v1.0" } },
  { id: "pal", dataset: { search: "juicn 64 pal v1 0", identity: "PAL, v1.0" } },
  { id: "japan", dataset: { search: "japan ntsc j", identity: "NTSC-J" } },
  { id: "a", dataset: { search: "alpha ntsc a", identity: "NTSC (A)" } },
];
const search = createSearch(new Map(), records);
const results = query => records.filter(search(query).matches).map(record => record.id);
for (const separator of ["-", " ", "", "‑", " - ", "/", " / ", " — "]) {
  assert.deepEqual(results("Mario Kart NTSC" + separator + "A"), [], separator);
  assert.deepEqual(results("Mario Kart NTSC" + separator + "U"), ["kart"], separator);
  assert.deepEqual(results("juicn ntsc" + separator + "j"), [], separator);
  assert.deepEqual(results("NTSC" + separator + "J"), ["japan"], separator);
  assert.deepEqual(results("ntsc" + separator + "a"), ["a"], separator);
}
assert.deepEqual(results("Mario Kart NTSC ( U ) Rev. 0"), ["kart"]);
assert.deepEqual(results("Mario Kart NTSC-U Rev. 1"), []);
assert.deepEqual(results("JUIC’N ntsc v1.0"), ["ntsc"]);
assert.deepEqual(results("juicn pal 1.0"), ["pal"]);
assert.deepEqual(results("juicn v1.1"), []);
