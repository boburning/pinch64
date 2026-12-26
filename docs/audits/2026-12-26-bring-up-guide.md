# Bring-up guide and symptom index

December 26, 2026. A working procedure for phase A of the
[native builds proposal](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test).
It is written from the first round of five games. It authorizes nothing and
changes no gate. Where it differs from the proposal or a tool's notes, they
are right and this file needs a fix.

It takes one new game from a cartridge image to a scored kit. Read it all
once. Then follow the steps in order. When something fails, look in the
[symptom index](#symptom-index). Add one line there for each new failure.

The base runtime, the native build and the trial tool are **not on main**.
They are on the research branch of draft pull request
[#2040](https://github.com/boburning/pinch64/pull/2040), whose
`research/pinch64-hybrid/README.md` states the timing contract and variables.
The other tools are described in the [tool notes](../../tools/bench/README.md)
and the [testing guide](../TESTING.md#routes).

Placeholders: `$EXACT` and `$BASE` are the two binaries, `$IMAGE` the
cartridge image, `$WORK` a scratch directory outside every repository. Use
absolute paths.

## 1. What a kit is and when a game is done

A kit is data only: the game's identity, which switches are on, their
settings and what checked each one. It holds no game code or data. No kit
format or signing is defined yet. In phase A, "kit run" means the native
build run live with the game's chosen settings.

The [gate text](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test)
decides. This is the short form for one game.

| Gate | What the game needs | Judged over |
|---|---|---|
| A1, code map | At least 95% of retired instructions inside mapped functions, on the scoring route and on the coverage script. On a keyed game, at most 5% of reported starts absent from the key and no wrong library name | Each of five games |
| A2, native build | The scoring route passes on the base runtime against the exact machine (actions, audio, save). Every replay checkpoint matches. At least 95% of instructions ran compiled. The live run ends in the interpreted run's state | Three of five, one unkeyed |
| A3, visible gain | A slowed span within 5% of the steady rate, or at least twice the frame rate with a named guest event recurring within 1% of its interval. Either way the scoring route still passes under the same setting, and no frame is generated or interpolated | Slowdown: two games. Rate raised: one game |
| A4, cost | Median at most 12 agent session hours a game, and the fifth game cheaper than the first | The five games |

A game is done when its scoring route, coverage script, steady rate, map,
native trial and setting (or a recorded "no slowed span") are scored, its
cost is logged and its raw outputs are kept.

## 2. Roles and separation

| Role | Does | Must never see |
|---|---|---|
| Scorer | Routes, coverage script, scene routes, keys, steady rate, scoring | Nothing is withheld |
| Map builder | Exploration, derived image, map, native build on its own inputs, cost log | Scoring route, coverage script, scene routes, their pictures and reports, answer keys, any private scoring record |
| Recompute | A fresh agent that recomputes every gate from stored outputs | The recorded results, until its own figures are written |

- One session is never both scorer and map builder. The map builder has no
  access to the scorer's private records.
- The map builder hands over a **recipe**, not a file to trust: commit,
  Python version, commands, options and digests.
- ROM bytes, maps, routes, signatures, pictures, reports, saves, states,
  plans, logs, shares and keys stay private. Public notes carry unnamed counts
  and ranges. See the
  [private-input rules](../../tools/bench/README.md#private-test-inputs).
- A frozen file is not edited. A correction is a new dated file that names
  the one it replaces and says what was wrong.
- A route never changes to make the base runtime pass, only if a check on
  the exact machine alone shows that it is weak.

## 3. The clock

- A game's cost is every hour of agent session wall time spent bringing it
  up, in any role: routes, coverage script, scene routes, map, native trial,
  setting and reruns after a failure.
- Each session logs start and stop by clock time whenever it starts, stops
  or switches game. Do not estimate later.
- Shared tool work is logged apart, as the gate says. A change to this guide
  is shared tool work. Note which game prompted it.
- Making an answer key and the scoring runs are logged apart too, per game,
  and reported beside the gated figure. The owner agreed to this rule for the
  second round, as
  [clarified on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8094314789).
- Also log per game: emulator wall time, process count, manual facts and
  patches, and what was slow. Total CI minutes for the round.
- Work in the frozen order, one game at a time. Start no work on the next
  game before this game's kit is handed over for scoring.

Log line:

```text
date | start | stop | order number | role | task | per game or shared | notes
```

## 4. Steps

### 4.0 Set up

Inputs: a commit of `main`, the research branch head, the game's image.

```sh
cargo build --locked --release -p pinch64-headless --features rdp              # $EXACT
cargo build --locked --release -p pinch64-headless --features rdp,native-rsp,hybrid   # $BASE
```

- Build both from **one commit** of the research branch, the one that is
  scored. Copy each binary out before the next build.
  Follow [build output cleanup](../DEVELOPMENT.md#build-output-cleanup).
- Use one Vulkan device. With software Vulkan set `LP_NUM_THREADS=2`.
- Unset every `PINCH64_*` variable, then set only what a step names.
- The base runtime for comparisons is
  `PINCH64_HYBRID=rsp PINCH64_HYBRID_COMPILER=cranelift`. Without the
  `hybrid` feature these do nothing, so check that the base run's final state
  digest differs from the exact run's.
- Work from a scratch directory, with disposable copies of every save.

Done: both binaries exist and the image boots on `$EXACT` with `--render`.
Record: commit, host, Vulkan device, image and binary digests (private).

### 4.1 Scoring route and coverage script (scorer)

Inputs: the image and `$EXACT`. Write on the exact machine alone.

Look and steer:

```sh
$EXACT cartridge run --render --format json --fields N --input play.script \
  --shots $WORK/shots --shot-fields A..B:STEP --picture-stats $IMAGE
$EXACT cartridge run --render --fields N --input play.script \
  --state-out R=$WORK/r.state $IMAGE
$EXACT cartridge run --render --fields M --input play.script \
  --state $WORK/r.state $IMAGE
```

Develop play as fixed-field legs resumed from states, then turn them into
waits. `--state` does not combine with `--route`, so each route draft runs
from boot and takes minutes. Format: [Routes](../TESTING.md#routes).

Route rules:

- From boot, at most 14,000 requests. At least 3,600 requests between the
  action `play` and the last named action.
- At least 10 named actions of at least 5 kinds (new area, menu choice,
  counter change, hit, item, pause, special move, save confirmed, save
  visible). `play` is the first clear picture of the world in play.
- No input before the game's first picture.
- Wait where the game sets the timing: logos, menus, loads, talk pages,
  cutscenes, animated menus. Never place a wait because another runtime
  drifted there.
- Nothing may depend on something that runs on its own clock: an enemy, a
  moving platform, a timer. Put combat in the coverage script.
- Keep tap loops at 4 requests a round or fewer. End each with a wait that
  shows the talk is over.
- Mark a stable `region`, not a whole moving picture. Arm every action
  before its picture can show. Starting values: `tol 0.50 hold 4` for a flat
  screen, `tol 3.00 hold 3` for still text. Measure the nearest non-matching
  picture and keep at least a factor of two for small regions.
- Include one in-game save where the game has one, and a `reload.route` that
  boots with the written save and marks the saved progress. The save check
  also needs `return.route`: that boot as fixed input, one mark and no wait.
  If a blank save cannot reach play in time, make a setup save by script.
- For input that must land on a given game frame, use `count reads`.

Checks, all on the exact machine. Run the jitter copy **first** on each
draft of the play section.

1. The route completes and every action matches, none at its armed request.
2. A second run gives the same state digest and action requests.
3. The `--route-script-out` script replayed with `--input` gives that digest.
4. Jitter: a copy with 11 idle requests after `play` completes and passes
   [`route_compare.py --same-actions --align play`](../../tools/bench/README.md#compare-one-route-on-two-machines).
   Keep the largest difference at 25 or less.
5. Phase: a copy whose longest fixed-input stretch after `play` starts 1
   request later passes the same way. Make such a copy for every segment
   with an action that depends on a position or a moment.
6. `reload.route` completes with the save from check 1.

Coverage script: fixed input, no waits, at most 14,000 requests, at least
3,600 of play. It holds what the route left out: a fight, a hit, a pickup,
water, another area, a talk. Freeze with it an event list, a `coverage.route`
(the same input and one `mark` per event) and `count-from`, the request of
its first play input. Two exact runs and `coverage.route` must end in one
state digest.

Done: all checks pass, files and digests are frozen.
Record: commit, commands, digests, actions with tolerances, cost.

### 4.2 Steady rate and slowed span (scorer)

Do this when the route is written, **before any kit run**.

```sh
$EXACT cartridge run --render --format json --vi-memory 1 --fields N \
  --route route.route $IMAGE > $WORK/route-frames.json
python3 -I -B tools/bench/route_frames.py --start play --end LAST \
  $WORK/route-frames.json
```

Add the game's save option. If the reader says `VI gamma dither`, record
again with `--no-vi-gamma-dither` on every machine compared, and check that
actions still match. It refuses interlaced pictures.
See [frame flips](../../tools/bench/README.md#count-frame-flips-between-actions).

The steady rate is the most common count of frames per guest second in play
on the scoring route (`mode`). Look at the histogram. The gate lets a scene
with another target rate freeze its own **steady interval**: two further
marks outside the span, with the reason. In round one the owner also accepted
an interval for a game whose scoring route was mostly menus and still
screens, so that it could not show the rate, as
[recorded on #1893](https://github.com/boburning/pinch64/issues/1893#issuecomment-8092889399).
Put the marks in a stretch of continuous play in the scene route's clip.
Choose it from exact-machine runs alone, and freeze it before any kit run.

Find a slowed span:

- Look first in play on the scoring route. A route is usually calm, and
  loads and menus do not count.
- Then run with no input through a long attract sequence. A save with
  scripted input is another source.
  A saved state is not: another build refuses it.
- Floors on the exact machine: at least 3 guest seconds, at least 9 in 10
  flips to a different picture, at least 15% under the steady rate.
- The base runtime at defaults must also be at least 15% under.
- The kit run must come within 5% of the steady rate.
- Check the pictures move. A still redrawn with noise dither counts as a
  frame.

Write a scene route that boots, plays itself and has two marks
`scene-start` and `scene-end`. Arm both from the start of the run, so only
pictures place them. Pick pictures far from their neighbours (round one used
`tol 2.00`).

Done: the steady rate (or interval) is frozen, and a span is frozen or "none
found" is recorded with what was searched.
Record: both rates, span length, flips, frames and changes in place.

### 4.3 Code map (map builder)

Inputs: the image and `$EXACT`. Nothing of the scorer's.

```sh
python3 -I tools/bench/explore.py script --out $WORK/start.script --fields F \
  FIRST:EVERY:COUNT:BUTTONS            # only if menus must be passed
python3 -I tools/bench/explore.py run --binary $EXACT --work $WORK/x --seed 1 \
  --rounds 60 --tries 1 --fields 600 --keep 50 \
  [--start-fields F --start-script $WORK/start.script] $IMAGE
python3 -I tools/bench/map_build.py --no-sweep --out $WORK/MAP.toml $IMAGE \
  $WORK/x/nodes/*/retire.json
```

`--work` must be new. See
[explore](../../tools/bench/README.md#explore-a-cartridge-from-snapshots) and
[map build](../../tools/bench/README.md#build-a-code-map-from-retire-records).

**Derived image.** Use one when the game runs words that the cartridge lacks
(compressed or relocated code). The builder's `absent_from_image` count shows
it.

```sh
python3 -I tools/bench/explore.py image --binary $EXACT --work $WORK/x \
  --out $WORK/DERIVED.z64 $IMAGE
python3 -I tools/bench/map_build.py --no-sweep --derived-image \
  --out $WORK/MAP.derived.toml $WORK/DERIVED.z64 $WORK/x/nodes/*/retire.json
```

The builder refuses an output file that exists, so the second map has its
own name. For such a game, `MAP.toml` in 4.4 and 4.6 means
`MAP.derived.toml`. For a game that uses the Expansion Pak, give `--expansion-pak` to
both `explore.py run` and `explore.py image`: the image step refuses a run
made with other launch options. Details:
[derived images](../../tools/bench/README.md#derive-an-image-from-guest-memory).

- Use `--no-sweep`. Swept starts are guesses about code that did not run and
  they failed the key check in round one.
- Expect a summary of counts, with `own_records` near 100%. That is not the
  score: the scorer measures on runs the builder never saw.

Done: the recipe rebuilds the same map in a new work directory.
Record: commit, Python version, start script, options, the manifest, image
layout, map digest, manual facts (count and each one), cost. If the builder
adds a manual fact, keep a copy of the map from before the first one.

### 4.4 Native build trial

The map builder tries the native build with the same trial tool, using
`--input` and its own script in place of a route. The scorer runs this step
on the scoring route.

First, the scoring route on the base runtime against the exact machine
(scorer). Run `$EXACT` and `$BASE` on the same route, image, commit and save,
each with `--render --format json --fields 14000` and `--save-out`. Then:

```sh
python3 -I tools/bench/route_compare.py --align play exact.json base.json
python3 -I -B tools/bench/route_audio.py --align play --skip 0 --fields N \
  exact.json base.json
```

`N` is the smaller, over the two reports, of (number of `fields` entries,
minus the `play` request, minus 1). One more and the reader refuses.

The [save check](../../tools/bench/README.md#check-a-save-made-in-play):

1. Base run of the route with `--render --format json --fields N` and
   `--route-script-out play.script` gives
   `play.json`. Use `--no-vi-gamma-dither` on all five runs if the game
   dithers.
2. Base runs with `--render --format json --input play.script` through two
   actions that bracket the save: `--fields` is each action's `request` plus
   1, and each has its own `--save-out`. They give `before.json` and
   `after.json` and the two saves that step 3 boots.
3. Exact cold boots of `return.route` (one mark, no wait) with each save,
   `--render --format json --fields N` and `--input-digest` give `control.json` and `reload.json`. The control is
   **meant** to exit 1 with `mark_missed`. The reload exits 0.

```sh
python3 -I tools/bench/route_save.py [--pak 1] --start A --end B --resume MARK \
  play.json before.json after.json control.json reload.json
```

A Controller Pak game uses `--controller-pak` and `--pak-out 1=FILE` in place
of `--save` and `--save-out`, starting from a formatted card
(`formatted_pak()` in `tools/bench/survey.py`).

Then the trial, from a checkout of the research branch:

```sh
python3 -I research/pinch64-hybrid/tools/native_trial.py --binary $BASE \
  --map MAP.toml --image MAP_IMAGE --work $WORK/trial --keep-log \
  $IMAGE -- --render --route route.route --fields 14000 --save init.bin
```

`MAP_IMAGE` is the image the map's offsets refer to (the derived one if
used). `$IMAGE` is what runs. `--work` must be new or empty. The tool needs
its sibling `native_plan.py` and `tools/bench/map_share.py`, so run it from a
whole checkout. Check `--help` for the options your copy has.

It prints one JSON object. `passed` needs all nine `conditions`:

| Condition | Meaning |
|---|---|
| `runs_succeeded` | The interpreted and compiled runs both exit 0 |
| `final_state_equal` | Both end in the same machine state |
| `report_equal` | Both whole reports are equal |
| `same_instructions` | The log's retired count and faults equal the live run's |
| `every_checkpoint_matches` | The replay reaches every checkpoint |
| `replay_ran_compiled` | The replay ran more compiled than interpreted |
| `one_start` | The recording began once |
| `parts_add_up` | The share's parts sum to the retired count |
| `share_reached` | At least 95% ran in compiled functions |

Exit 0 passed, 1 not passed, 2 usage or a step that could not run. The CPU
time ratio is reported and is no gate. Make no speed claim from runs that
shared the host.

Done: comparison, audio and save pass, and the trial exits 0.
Record: all reports, `compiled_percent`, the trial output and its work
directory with the bus log (`--keep-log`), binaries' digests, exit codes.

### 4.5 Slowdown setting

Skip if 4.2 froze no slowed span. Say so.

| Setting | Trial option | Default | What it moves |
|---|---|---|---|
| `PINCH64_HYBRID_DRAWING` | `--drawing-percent` | 100 | Keeps this percent of the drawing time of triangles, and of rectangles outside fill cycle |
| `PINCH64_HYBRID_RSP` | `--rsp-half-ticks` | 3, least 1 | RSP cost, in half ticks a word |
| `PINCH64_HYBRID_FILL`, `_DATA_FILL` | `--fill-instructions`, `--data-fill-instructions` | 44 each, least 0 | Cost of an instruction and a data cache line fill |
| `PINCH64_HYBRID_CPU` | `--cpu-quarter-ticks` | 4, least 4 | CPU cost. It is at its floor, so there is nothing to remove |

Run the scene route on `$EXACT` and on `$BASE` at defaults. Then try these
on `$BASE` in order. Each run is
`--render --format json --fields N --vi-memory 1 --picture-stats --route scene.route`,
with `--no-vi-gamma-dither` where 4.2 needed it and the save option if the
scene uses one.

1. RSP at 1.
2. RSP at 1 with drawing at 50.
3. RSP at 1 with drawing at 0. This is a bound test. If it equals step 2,
   drawing time is not what holds the span.
4. Add both fill costs at 0.

Count frames with `route_frames.py --start scene-start --end scene-end`.
Which cost binds differs between games: round one had spans moved by the RSP
cost, by drawing time and by fill cost. Record every setting tried. The gate
asks for the highest slowdown-removal setting that passes the scoring route.
Do not call a setting the highest unless runs show it.

If no setting changes the frame count and the frames sit on a whole divisor
of the field rate, the game very likely sets that rate. That span does not
qualify. The second way, a raised rate, has a
[catalogue of methods](2026-12-24-frame-rate-methods.md). No method in it has
been taken through the gate.

Then check the chosen setting (scorer):

```sh
python3 -I tools/bench/route_compare.py --earlier --align play exact.json kit.json
```

- Run the scoring route with the same setting. Use `--earlier`: under
  slowdown removal actions may come sooner but keep their order. A later
  action must still be within 30 requests. Record the plain comparison too.
  `--earlier` shows no frame rate and not that a picture is the same moment.
- Repeat audio and save under the setting.
- Run `native_trial.py` with the setting's options on the scene route and on
  the scoring route. It takes no setting from the environment. Check
  `flat_contract` in its output. On the scene route, put `--vi-memory 1` (and
  `--no-vi-gamma-dither` where used) among the run options after `--`: the
  tool adds only `--format json`, and the frame reader needs the VI probe. Run `route_frames.py` on the work
  directory's `interpreted.json` and `compiled.json`: they must agree.
- Compare pictures of exact and kit runs at the start, middle and end of the
  span, then have an independent agent review them.

Done: the span is within 5% of the steady rate and every check passes, or the
miss is recorded with its numbers. Record: every run and setting.

### 4.6 Scoring (scorer)

Rebuild the builder's recipe first: map, records, derived image. Score only
if every digest matches.

```sh
$EXACT cartridge run --render --route route.route --fields N \
  --retire-from PLAY_REQUEST --retire-record route.retire.json $IMAGE
$EXACT cartridge run --render --input coverage.script --fields N \
  --retire-from COUNT_FROM --retire-record coverage.retire.json $IMAGE
python3 -I tools/bench/map_share.py route.retire.json MAP.toml $IMAGE
python3 -I tools/bench/map_share.py coverage.retire.json MAP.toml $IMAGE
python3 -I tools/bench/map_key.py MAP.toml $IMAGE KEY.json      # keyed game only
```

- For a map over a derived image, give `map_share.py` `--derived-image` and
  that image. It reports `derived, unverified`: your rebuild is the check.
  Give `map_key.py` the derived image too, in place of `$IMAGE`: it needs the
  image the map's offsets refer to, and takes no flag for it.
- The owner accepted the exact machine's records for A1. See
  [the owner's answers](2026-12-22-native-builds-proposal.md#owners-answers-so-far).
- Report which coverage events the run reached.
- Exit status: 0 pass, 1 fail, 2 unusable input. `map_share.py` also has 3,
  unscored.
- A2 and A3 come from 4.4 and 4.5, all at one commit.

Done: each gate has a verdict and a saved report.
Record: tool commit, commands, verdicts. Publish unnamed counts only.

### 4.7 Cost log and recompute

Close the game's clock and add its lines. **Keep every raw output** until the
recompute is done: reports, bus logs, work directories, frame reports,
pictures, commands and binaries' digests.

After the fifth game, before any result is called, a fresh agent with no
knowledge of the recorded figures recomputes all four gates from the stored
outputs. It writes its figures first, then compares. Ask it to check in
particular:

- that each steady rate follows the gate's definition or a frozen interval;
- that each comparison used the right mode;
- that every summary sentence holds under every way of counting, above all
  the fifth game against the first;
- which claims cannot be checked from what was kept.

Then record the outcome row. Corrections are added, not written over.

## Symptom index

"Round one" means the first round's private records.

| Symptom | Likely cause | What to do | Recorded in |
|---|---|---|---|
| Route passes checks, then fails the jitter copy | An action depends on something on its own clock | Remove it from the route. Run jitter first | [#1887](https://github.com/boburning/pinch64/issues/1887) |
| Jitter passes but a strike or jump misses when a segment shifts by 1 request | Input counted from a distant hand-over | Run the phase copy. Shorten segments and wait just before them | Round one |
| Shifts of 2 and 4 pass, an odd shift fails | Game frame parity lengthens a stick stretch and turns the camera | Fix position against walls. Test odd shifts | Round one |
| A fixed-field input is seen a frame early or late | The change sits on a controller read | Check with `--controller-polls`. Move it or use `count reads` | Round one |
| Route fails only on the base runtime, at a boot menu | A button was down at the game's first pad read | No input before the first picture. Reproduce on exact first | [#1893](https://github.com/boburning/pinch64/issues/1893) |
| Fixed-field answer to a talk goes wrong on another machine | Text types for a different time | Use a route with waits and short loops | Round one |
| Reference actions move after a `main` change | Exact timing changed | Remake the reference at the candidate's commit | [#1906](https://github.com/boburning/pinch64/pull/1906) |
| Menu picture does not match the same line elsewhere | Half-transparent menu over another background | One reference per place, on text rows | Round one |
| A counter mark cannot tell two values apart | Digits are about a cell of the 32x24 grid | Use another action, or list it unmarked | Round one |
| `--shots` run fails at start or writes nothing | Directory missing, or an empty range `A..A` (ranges are half-open) | Make the directory. Use `A..B` with B above A | Round one |
| Disk fills during shot runs | Each signature comes with a large picture file | Shoot windows only. Delete pictures, keep signatures | Round one |
| Run exits at once with `output_paths` | `--state-out` or `--route-script-out` file exists | Use new names | Round one |
| `--state` refused with `--route` | Not supported | Develop as scripts from states, then add waits | [TESTING](../TESTING.md#headless-cartridge-field-runs) |
| Resumed script refused: `declares start boot save` | The save option is missing with `--state` | Give `--save` again | Round one |
| `route_compare.py` refuses a jitter or phase copy | Two route files | Add `--same-actions` | [Tool notes](../../tools/bench/README.md#compare-one-route-on-two-machines) |
| Kit route fails `outside_window` with every action early | Plain comparison used for a faster run | Add `--earlier`. Record both | [#1893](https://github.com/boburning/pinch64/issues/1893) |
| `route_audio.py` exits 2 | `--fields` is past the end of a run, often by one | Take the smaller span of the two reports | Round one scripts |
| `route_save.py` control run exits 1 | By design: the earlier save must miss the mark | Check the reason is `mark_missed` | [Tool notes](../../tools/bench/README.md#check-a-save-made-in-play) |
| Save check fails `control_matched` | Dither noise lets the mark match both saves | Record all five runs with `--no-vi-gamma-dither` | Round one |
| Save differs "before" the route's save | The game saves by itself | Choose a mark that tells the two times apart | Round one |
| `route_frames.py` says `VI gamma dither` | Noise makes every scanout new | `--no-vi-gamma-dither` on every machine | [#1943](https://github.com/boburning/pinch64/pull/1943) |
| Steady rate from the route is zero or a menu's rate | Route is mostly menus and still screens | Freeze a steady interval before any kit run | [#1893](https://github.com/boburning/pinch64/issues/1893) |
| No slow second anywhere in routes or coverage | Calm play, and loads do not count | Search demo reels, then play from a save | [#1893](https://github.com/boburning/pinch64/issues/1893) |
| Span keeps its rate at every setting | The game sets that rate | Drop the span for slowdown removal | [#1893](https://github.com/boburning/pinch64/issues/1893) |
| RSP and drawing changes are not enough | Another cost binds | Try fill costs at 0 | [#1893](https://github.com/boburning/pinch64/issues/1893) |
| Base run equals the exact run in state | `hybrid` feature or variables missing | Rebuild, set variables, compare digests | Round one |
| `native_trial.py` exits 2 before any run | Work directory in use, or tool copied without its sibling files | New directory. Run from a whole checkout | Tool source, round one scripts |
| Checkpoint equality cannot be rechecked later | The trial deletes the bus log | Pass `--keep-log` | [#1895](https://github.com/boburning/pinch64/issues/1895) |
| Key check fails on many absent starts | Swept starts | Build with `--no-sweep` | [#1891](https://github.com/boburning/pinch64/issues/1891) |
| Starts in the middle of functions, all absent | `call_elsewhere` starts of an older builder | Use a current `map_build.py` | [#2034](https://github.com/boburning/pinch64/pull/2034) |
| Share low with many `excluded` where overlays share addresses | Older reader excluded by address alone | Use `map_share.py` version 3 or later | [#2033](https://github.com/boburning/pinch64/pull/2033) |
| Every start in loaded modules counts absent | Key lists fixed-address code only | Use a version 2 key with modules | [#2035](https://github.com/boburning/pinch64/pull/2035) |
| `by_address_only` above zero | Key function without words matches any map section | Do not gate on that result | [#2036](https://github.com/boburning/pinch64/issues/2036) |
| "No wrong library name" passes trivially | The maps carry no library names | Say so beside the verdict | [#1895](https://github.com/boburning/pinch64/issues/1895) |
| Exploration ends with a `pinch64 run ended with status 1`, no manifest | Guest halt under random input: stick held over a controller reset | Stop before the failing round and record the halt | [#2030](https://github.com/boburning/pinch64/issues/2030) |
| Low `share_with_idle` on a route record | Old record version places no idle lap | Read `share`. Record with a current build | Round one |
| Recipe rebuild has other digests | Hand-over corrupted, or other commit or Python | Do not score it. Ask again | Round one |
| Long replay lost | The container restarted | Keep commands to hand and rerun from the start | Round one |
| A summary says a clause holds "on every reading" and it does not | Not every way of counting was computed | Compute each. Recompute independently | [#1895](https://github.com/boburning/pinch64/issues/1895) |
| Cost totals miss reruns | Work was timed by estimate afterwards | Log start and stop by clock | Round one |

## Gaps

The sources do not document these. Do not guess. Raise them.

- Choosing the games, drawing their order, writing the freeze record and
  making an answer key.
- A public tool for the phase copy, and for finding the menu presses that a
  start script needs.
- Finding a slowed span other than by long idle runs and counting.
- Which intermediate drawing and fill values to try, and what makes a setting
  "the highest".
- The measure and size of the A3 picture review, and a tried method for a
  raised rate.
- The base runtime's own A1 shares: it does not feed the retire record.
- A frame count for interlaced pictures.
- How large raw outputs grow, where they are kept, and how CI minutes are
  collected.
- The kit format and its signing.
- Derived-image dumps have been compared between two hosts only.
