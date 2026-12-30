# Bring-up guide and symptom index

December 26, 2026, updated December 29. A working procedure for phase A of the
[native builds proposal](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test).
It is written from the first round of five games and updated after the second.
It authorizes nothing and changes no gate. Where it differs from the proposal or
a tool's notes, they are right and this file needs a fix.

It takes one new game from a cartridge image to a scored kit. Read it all
once. Then follow the steps in order. When something fails, look in the
[symptom index](#symptom-index). Add one line there for each new failure.

The trial tool and the base runtime as scored are **not on main**. Parts of the
runtime are being moved there under
[#2127](https://github.com/boburning/pinch64/issues/2127). Use the branch and
commit that the round names. The research branch is that of draft pull request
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
- These separation rules are phase A's. Catalogue bring-up keeps the route
  comparison against the exact machine and drops this isolation, as the
  [implementation plan](../IMPLEMENTATION_PLAN.md) records. A share measured
  on a route the map builder has seen is then not independent evidence. The
  rule that a route never changes to make the base runtime pass still holds.
- The map builder hands over a **recipe**, not a file to trust: commit,
  Python version, commands, options and digests.
- ROM bytes, maps, routes, signatures, pictures, reports, saves, states,
  plans, logs, shares and keys stay private. Public notes carry unnamed counts
  and ranges. See the
  [private-input rules](../../tools/bench/README.md#private-test-inputs).
- A frozen file is not edited. A correction is a new dated file that names
  the one it replaces and says what was wrong.
- A route never changes to make the base runtime pass. It changes only if a
  check on the exact machine alone shows that it is weak. So choose robust
  marks up front. A missed mark on the base runtime is recorded, not repaired.

**Hand-over.** A recipe is only as good as its text. Every hand-over has all
of these:

- The commits and binaries' digests, the Python version and every command
  with its options.
- The full text of every input script, and a digest of each.
- A digest of every exploration manifest, of the map, of any derived image
  and of the trial script.
- The record order of the map build.
- Where a generator writes the scripts: the generator, its digest and the
  digest of each output. Paste it from the file with a command such as `cat`.
  Never retype it. Run the pasted text once in an empty directory and compare
  the outputs' digests before you send it.

## 3. The clock

- A game's cost is every hour of agent session wall time spent bringing it
  up, in any role: routes, coverage script, scene routes, map, native trial,
  setting and reruns after a failure.
- Each session logs start and stop by clock time whenever it starts, stops
  or switches game. Do not estimate later. Each role's own log is the source.
  A summary kept by someone else must agree with it.
- A game's cost is the **sum** of the role hours. Two sessions side by side
  for one hour are two hours.
- Time redone after a restart or a crash counts. Log the restart: when, what
  was lost and what was run again.
- Note other jobs on the same host. They slow runs and lengthen a game.
- Phase A's median limit is **12 agent session hours**, from the gate. A median
  from an earlier round is not the limit.
- The fifth-against-first comparison belongs to phase A's five games. For
  catalogue games after it, cost is reported and is not a gate, by the
  [December 28 direction](../DECISIONS.md#december-28-speed-direction-for-native-builds).
  Report each game's cost with the order and basis of choice and its route
  depth, and say which games were brought up with isolated roles.
- For catalogue games there is no limit in hours
  ([D33](../DECISIONS.md#december-28-speed-direction-for-native-builds), changed
  December 30, 2026). Put each game's cost and its causes in the private cost
  log. When a game costs clearly more than the ones before it, post an unnamed
  note on [#3](https://github.com/boburning/pinch64/issues/3) with the cost, the
  kind of cause and whether going on is worthwhile. The working agent decides
  on that. Keep a game that is given up
  in the cost report. If the log shows the same main cause in two or more games,
  improve this guide or the tools before starting another.
- Shared tool work is logged apart, as the gate says. A change to this guide
  is shared tool work. Note which game prompted it.
- Making an answer key and the scoring runs are logged apart too, per game,
  and reported beside the gated figure. The search for a slowdown setting is
  the game's cost. The checks of the chosen setting are scoring. The owner
  agreed to the rule on keys and scoring runs for the second round, as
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

A fresh checkout needs the renderer submodule and a Vulkan driver:

```sh
git submodule update --init third_party/parallel-rdp-standalone
```

Without the submodule, cargo fails because it cannot read `config.mk`. Set
`CARGO_TARGET_DIR` outside the checkout.

```sh
cargo build --locked --release -p pinch64-headless --features rdp              # $EXACT
cargo build --locked --release -p pinch64-headless --features rdp,native-rsp,hybrid   # $BASE
```

- Build `$BASE` from the round's commit on the research branch. On `main`,
  `--features hybrid` adds only a separate `pinch64-hybrid` command that
  compiles native plans; its `pinch64` ignores the `PINCH64_HYBRID*`
  variables.
- For A2 and A3, build both from **one commit**, the one that is scored. Copy
  each binary out before the next build.
  Follow [build output cleanup](../DEVELOPMENT.md#build-output-cleanup).
- The map may be built with `$EXACT` of another commit, such as one of
  `main`. Name it. Score A1 with the exact binary of **that** commit, and A2
  and A3 with the scored commit's two binaries.
- Two builds of one commit can have different file digests. Compare state
  digests, not binary digests, to show that they behave alike.
- Use one Vulkan device. With software Vulkan set `LP_NUM_THREADS=2`.
- Unset every `PINCH64_*` variable, then set only what a step names.
- The base runtime for comparisons is
  `PINCH64_HYBRID=rsp PINCH64_HYBRID_COMPILER=cranelift`. Without the
  `hybrid` feature these do nothing, so check that the base run's final state
  digest differs from the exact run's.
- Run the tool commands from the root of the named checkout. Bare file names
  such as `MAP.toml` stand for files in `$WORK`: give their full paths. Use
  disposable copies of every save.

Boot check, a few hundred requests:

```sh
$EXACT cartridge run --render --format json --fields 600 $IMAGE
```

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
from boot and takes minutes. A full run has taken 3 to 10 minutes, and one set
of checks has many runs. Format: [Routes](../TESTING.md#routes).

Make the `--shots` directory first. A picture at every request of a long run
takes several GB: keep the signatures and delete the pictures. Keep boot
inputs identical between drafts. A skip press changed there can move when the
title appears, and every later fixed-field input then misses. Some menus read
the stick and not the D-pad: use stick taps.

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
- In a game whose play runs well below 30 frames a second, hold a press in
  play for 6 requests or more. A shorter one can be ignored.
- Keep tap loops at 4 requests a round or fewer. End each with a wait that
  shows the talk is over.
- Mark a stable `region`, not a whole moving picture. Arm every action
  before its picture can show. Starting values: `tol 0.50 hold 4` for a flat
  screen, `tol 3.00 hold 3` for still text. Measure the nearest non-matching
  picture and keep at least a factor of two for small regions.
- Stop a tap loop before a pause. The next tap may confirm "continue" at
  once.
- A game may seed a random layout from guest timing finer than a request. No
  action or state may depend on the layout. Run a copy that shifts the segment
  that chooses it: jitter and phase copies may not find this.
- Include one in-game save where the game has one, and a `reload.route` that
  boots with the written save and marks the saved progress. The save check
  also needs `return.route`: that boot as fixed input, one mark and no wait.
  If a blank save cannot reach play in time, make a setup save by script.
- For input that must land on a given game frame, use `count reads`.

**Choose marks that hold on another runtime.** You write on the exact machine
alone, and the route is then fixed.

- The base runtime can run play at another frame rate. In a game that moves
  per frame, the view and the player then end a few pixels away. Exact-machine
  checks do not show this.
- In moving play, mark only things fixed to the screen: HUD bars, counters,
  overlays, or a plain area that does not depend on position. Do not mark the
  view. A wide region over the view can pass every exact check and miss on
  base.
- For a counter, mark the cells of the digit only. A digit can be one or two
  cells. Measure the pictures of both values. If they do not differ, use
  another action.
- A mark over a translucent box or a bright effect moves with what shows
  through it. Mark the opaque text or set the tolerance from the nearest
  other picture. If that leaves no margin, do not mark it.
- Take a reference well after a page appears, never during its fade.
- A tight tolerance on a slowly drifting view fails the jitter copy. Wait for
  the view to rest, or loosen.
- Where two screens or save slots differ in one small part, make the region
  hold that part and use a tight tolerance. A title can tell two menus apart
  when a blinking highlight hides the one differing line.
- Keep animated cursors out of the region.
- Look at the picture at each matched request. A region a few cells off can
  match a black screen.
- Take a reference from the same character and setup as the run.
- Where the only thing a save changes on screen is a coarse timer, make the
  route long enough to change it, check the saved value in the save bytes and
  mark that digit. Check the save bytes, not a menu's label: leaving a
  settings screen by "cancel" can still write the change.

Checks, all on the exact machine. Run the jitter copy **first** on each
draft of the play section.

1. The route completes and every action matches, none at its armed request.
2. A second run gives the same state digest and action requests.
3. The `--route-script-out` script replayed with `--input` gives that digest.
4. Jitter: a copy with 11 idle requests after `play` completes and passes
   [`cargo xtask bench route compare --same-actions --align play`](../../tools/bench/README.md#compare-one-route-on-two-machines).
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

**Base calibration.** After the checks and before the freeze, one run of the
route on `$BASE` may be compared with check 1. Record the result, also a miss.
Change a mark only if a run on the exact machine alone shows that it is weak.
Never choose or tune a mark from base pictures: it would be chosen to pass and
is not independent evidence. If a mark was changed that way, the unchanged
route is the one judged.

Done: all checks pass, files and digests are frozen.
Record: commit, commands, digests, actions with tolerances, cost.

### 4.2 Steady rate and slowed span (scorer)

Do this when the route is written, **before any kit run**.

```sh
$EXACT cartridge run --render --format json --vi-memory 1 --fields N \
  --route route.route $IMAGE > $WORK/route-frames.json
cargo xtask bench route frames --start play --end LAST \
  $WORK/route-frames.json
```

Add the game's save option. If the reader says `VI gamma dither`, record
again with `--no-vi-gamma-dither` on every machine compared, and check that
actions still match. It refuses interlaced pictures.

- Dithered route signatures can fail to match without dither, mostly on dark
  pictures. Then make a measurement copy of the route with no-dither
  signatures. It is not the scoring route. Check that it ends in the same state
  digest.
- A mode switch can give blank scanouts, and some menus are interlaced. The
  reader then refuses the span. Count segments that stay in one
  non-interlaced mode.
- The reader refuses a run with any missed mark.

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
  scripted input is another source. A saved state is not: another build
  refuses it.
- Floors on the exact machine: at least 3 guest seconds, at least 9 in 10
  flips to a different picture, at least 15% under the steady rate.
- The base runtime at defaults must also be at least 15% under.
- The kit run must come within 5% of the steady rate.
- Check the pictures move. A still redrawn with noise dither counts as a
  frame.
- Look at the flip gaps inside a window that meets the floors. One long hitch
  at a load can meet them.
- Run the base floor before calling a span. A screen can be slow on the exact
  machine and at full rate on base.

Write a scene route that boots, plays itself and has two marks
`scene-start` and `scene-end`. Arm both from the start of the run, so only
pictures place them. Pick pictures far from their neighbours. Base and exact
pictures of one moment differ too, so `tol 2.00` can be too tight.
Use the widest tolerance that the nearest other picture allows, set from exact
runs before any base run.

Done: the steady rate (or interval) is frozen, and a span is frozen or "none
found" is recorded with what was searched.
Record: both rates, span length, flips, frames and changes in place.

### 4.3 Code map (map builder)

Inputs: the image and `$EXACT`. Nothing of the scorer's.

**Which method first.** A comparison on two games ([#2233](https://github.com/boburning/pinch64/issues/2233#issuecomment-8178620484))
gives this order:

1. **Scripted play.** Record a short scripted walk through the main actions, areas
   and menus with `--retire-record`. It found the most functions for each field
   of play in both games: clearly in one, narrowly in the other. There the longer
   deep runs found more in total.
2. **An exploration from deep in the game.** Save a state in a later area with
   `cartridge run --render --state-out`, for example after loading a save of a
   finished game, and give it to `explore.py run` as `--start-state`. After one
   exploration from the opening, a deep one added 69 or more functions where a
   second from the opening added 34 or fewer. Scripted play and deep runs find
   different functions, so use both. The state needs the same build and launch
   options as the exploration, and it changes how script fields count: see
   [deep starts](../../tools/bench/README.md#explore-a-cartridge-from-snapshots).
3. **One exploration from the opening**, as below. A second one with another seed
   adds little to the map. It is still needed as the holdout.

Two games and one deep place in each do not show how other games behave. A public
save is a game input: keep it and the state out of Git, and name both in the recipe.

First look at the menus with `--shots`. Random input passes simple menus. Write
a start script when a menu needs particular presses, or when a long opening
stands before play. From boot, every line of a start script must lie before
`--start-fields`.

```sh
python3 -I tools/bench/explore.py script --out $WORK/start.script --fields F \
  FIRST:EVERY:COUNT:BUTTONS            # only if menus must be passed
python3 -I tools/bench/explore.py run --binary $EXACT --work $WORK/x --seed 1 \
  --rounds 60 --tries 1 --fields 600 --keep 50 \
  [--start-fields F --start-script $WORK/start.script] $IMAGE
python3 -I tools/bench/map_build.py --no-sweep --out $WORK/MAP.toml $IMAGE \
  $WORK/x/nodes/*/retire.json
```

In `explore.py script`, each press is
`FIRST:EVERY:COUNT:BUTTONS`: `COUNT` presses of the hexadecimal `BUTTONS`,
`EVERY` fields apart from field `FIRST`, each held for `--hold` fields. For
example `2400:1:1:1000` is one START at field 2400. It presses buttons only. For
stick taps, write the lines by hand as `FIELD 0xBUTTONS X Y`, one line for the
press and one for the release:

```text
500 0x0000 0 -80
503 0x0000 0 0
```

`--work` must be new. See
[explore](../../tools/bench/README.md#explore-a-cartridge-from-snapshots) and
[map build](../../tools/bench/README.md#build-a-code-map-from-retire-records).

**Run long explorations detached.** One has taken from 40 minutes to 2 hours
or more. After a restart or a kill, repeat the identical command with
`--resume`: the same binary, tool and arguments
([explore](../../tools/bench/README.md#explore-a-cartridge-from-snapshots)).
When a run failed because the guest stopped, see the
[symptom index](#symptom-index) instead.
Start each one so that it outlives the shell and writes its exit status to its
own file:

```sh
export EXACT IMAGE WORK
nohup sh -c 'python3 -I tools/bench/explore.py run --binary "$EXACT" \
  --work "$WORK/x1" --seed 1 --rounds 80 --fields 600 --keep 50 "$IMAGE"
  echo $? > "$WORK/x1.status"' > "$WORK/x1.log" 2>&1 &
```

Add the start options it needs. No status file and no process means it was
killed: repeat the command with `--resume`. Only a run that stopped before it
wrote `recipe.json` needs a new directory. Several can run side by side. With
software Vulkan, `LP_NUM_THREADS=1` each.

**More than one exploration.** A game with several modes may need a start
script for each. All their records go into one `map_build.py` call. State the
order of the records in the recipe. Always add one record with no input: a
start script that skips the title also skips the attract sequence.

```sh
$EXACT cartridge run --render --format json --fields N --input NAME.script \
  --retire-record NAME.retire.json $IMAGE > NAME.json
```

`NAME.script` is empty for the idle record.

**Judging reach.** The own-record share and a second-seed holdout do not show
what was never reached. No rule says how much is enough. Use these:

- Look at the end pictures of the kept segments. List the areas and modes seen.
  Sampled contact sheets can miss short screens, so "not seen" is not "not
  reached".
- For each mode, record a short run and score it with `map_share.py`. Count
  instructions outside the map, not functions added. A mode can add very few
  functions and still run code that the map lacks. More records can even give
  fewer functions.
- Say plainly in the hand-over what was **not** reached.

**When exploration adds no functions in play.** In some games, such as an action
game where random input cannot survive, the player dies and sits on continue
screens. Then:

- Make **scripted survival records**: a start script that picks the easiest
  difficulty and most lives, then autofire, a movement pattern, and any special
  weapon at intervals. Vary the pattern between records.
- Record each with `--retire-record` as above and add it to the map build.
  Judge each by the functions it adds.
- Also script walks through menus that random input did not pass.
- A later start that is only further into a scripted run may add nothing either.
  A start in another area can. Check what each adds.
- Count every script, record and run in the recipe and in the cost.

A generator that writes these scripts is part of the recipe. See the hand-over
rules in [section 2](#2-roles-and-separation).

**Derived image.** Use one when the game runs words that the cartridge lacks
(compressed or relocated code). The builder's `absent_from_image` count shows
it. No threshold is set. Zero means that no derived image is needed.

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

`explore.py image` reads one exploration. To cover several, dump memory at
chosen fields and join the dumps:

```sh
$EXACT cartridge run --render --format json --fields N --input NAME.script \
  --memory 0:0x400000 --memory-out NAME.bin $IMAGE
python3 -I tools/bench/derived_image.py --out $WORK/DERIVED.z64 $IMAGE \
  NAME.bin OTHER.bin
```

- Use `--no-sweep` for the kit's map. Swept starts are guesses about code that
  did not run and they failed the key check in round one.
- To look for functions that no run reached, build a second map with
  `--check-sweep`. It keeps a guess only where two signs of code agree. The
  check stayed under the 5% limit in five games, two of them with the rule
  fixed beforehand
  ([#2233](https://github.com/boburning/pinch64/issues/2233#issuecomment-8177930285)).
- Expect a summary of counts, with `own_records` near 100%. That is not the
  score: the scorer measures on runs the builder never saw.

**Holdout.** Run one exploration again with another seed and
`--work $WORK/h`, and keep its records out of the map. For a map over a
derived image, give `map_share.py` `--derived-image`, that map and that image,
here and under Judging reach. `map_share.py` takes `RECORD MAP IMAGE`, one record a call. Loop and sum:

```sh
for r in $WORK/h/nodes/*/retire.json; do
  python3 -I tools/bench/map_share.py "$r" MAP.toml $IMAGE
done > $WORK/holdout.txt
python3 -I -c 'import json,sys
s=open(sys.argv[1]).read().strip(); d=json.JSONDecoder(); i=k=n=t=0
while i<len(s):
    o,i=d.raw_decode(s,i); k+=1; n+=o["inside"]; t+=o["retired"]
    while i<len(s) and s[i].isspace(): i+=1
print(k,"records",n,"of",t,100*n/t)' $WORK/holdout.txt
```

Check that the number of records is the number you scored: a refused record
prints no result.

**Recheck** means running every exploration and record again into new places
and getting the same digests. It costs the explorations' time again.

Done: the recipe rebuilds the same map in a new work directory.
Record: commit, Python version, every script, options, every manifest, record
order, what was reached and not reached, image
layout, map digest, manual facts (count and each one), the identity of the
game's graphics microcode (its version text or a digest, and which of the two;
no tool on `main` prints it yet, so write "unknown" if you don't have it), cost. If the builder
adds a manual fact, keep a copy of the map from before the first one.

### 4.4 Native build trial

The map builder tries the native build with the same trial tool, using
`--input` and its own script in place of a route. The script should reach play:
check it with `--shots` on the exact machine. A script that is also one of the
map's records is not holdout evidence. The builder's form, with no save option
unless the game needs one:

```sh
python3 -I research/pinch64-hybrid/tools/native_trial.py --binary $BASE \
  --map MAP.toml --image MAP_IMAGE --work $WORK/trial --keep-log \
  $IMAGE -- --render --input trial.script --fields N
```

The scorer runs this step on the scoring route.

First, the scoring route on the base runtime against the exact machine
(scorer). Run `$EXACT` and `$BASE` on the same route, image, commit and save,
each with `--render --format json --fields 14000` and `--save-out`. Then:

```sh
cargo xtask bench route compare --align play exact.json base.json
cargo xtask bench route audio --align play --skip 0 --fields N \
  exact.json base.json
```

`N` is the smaller, over the two reports, of (number of `fields` entries,
minus the `play` request, minus 1). One more and the reader refuses.

The [save check](../../tools/bench/README.md#check-a-save-made-in-play):

1. Base run with `--route route.route --render --format json --fields N` and
   `--route-script-out play.script` gives
   `play.json`. Use `--no-vi-gamma-dither` on all five runs if the game
   dithers.
2. Base runs with `--render --format json --input play.script` through two
   actions that bracket the save: `--fields` is each action's `request` plus
   1, and each has its own `--save-out`. They give `before.json` and
   `after.json` and the two saves that step 3 boots.
3. Exact cold boots with `--route return.route` (one mark, no wait) and
   `--save` with each save,
   `--render --format json --fields N` and `--input-digest` give `control.json` and `reload.json`. The control is
   **meant** to exit 1 with `mark_missed`. The reload exits 0.

```sh
cargo xtask bench route save --start A --end B --resume MARK \
  play.json before.json after.json control.json reload.json
```

For a Controller Pak game add `--pak 1` to the comparison. Use
`--controller-pak` and `--pak-out 1=FILE` in place of `--save` and
`--save-out` in the runs. Start from a formatted card, such as the
one in the survey fixture (`card()` in
`crates/pinch64-bench/src/survey/recipe.rs`).

The save check on the compiled build is not a gate, but run it too: the same
five runs, with the `$BASE` runs of steps 1 and 2 under `PINCH64_HYBRID=native`,
`PINCH64_HYBRID_FUNCTIONS=$WORK/trial/functions` and
`PINCH64_HYBRID_COMPILER=cranelift`, after the trial has made that directory.
The second round did this for some games only.

Then the trial, from a checkout of the research branch:

```sh
python3 -I research/pinch64-hybrid/tools/native_trial.py --binary $BASE \
  --map MAP.toml --image MAP_IMAGE --work $WORK/trial --keep-log \
  $IMAGE -- --render --route route.route --fields 14000 --save init.bin
```

`init.bin` is a **disposable copy** of the route's setup save. Leave `--save`
out when the route starts from a blank save.

A trial of about 14,000 requests has taken 10 to 25 minutes, more beside other
work. Plan for up to 4 GB for its bus log.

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

The nine conditions compare interpreted and compiled code. Both share one
timing contract, so a fault common to both does not show. The comparison of
actions, audio and save with the exact machine is what shows that nothing
changed the route, and only for that route. On the scoring route, also
compare the trial's `compiled.json` with the exact run using
`cargo xtask bench route compare` and `cargo xtask bench route audio`.

Some counts are not gates. Record them:

- `built` below the plan's count, with `left_out` above 0: functions in
  KSEG1, such as boot code, are interpreted. TLB-mapped functions are built.
- `regions_mismatched` above 0: prepared code did not equal memory, as with
  code that shares addresses. It is not run.
- `inexact_dropped` above 0: not explained. Say so.
- A repeated line in `functions/*/index` of the work directory would mean that
  two functions got one name. Expect none.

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

Count frames with `cargo xtask bench route frames --start scene-start --end scene-end`.
Which cost binds differs between games: round one had spans moved by the RSP
cost, by drawing time and by fill cost. Record every setting tried. The gate
asks for the highest slowdown-removal setting that passes the scoring route.
Do not call a setting the highest unless runs show it: that needs the scoring
route's checks on more than one setting.

At full rate, a long fixed-input walk can end somewhere else. A steady-rate
mark **outside the span** can then be missed, and the trial and
`cargo xtask bench route frames` fail on the run. Keep steady marks out of the scene route used
for the trial, or expect this. If it happens, make a copy without only those
mark lines, keep the frozen route unchanged and report both results. A missed
span mark is a miss.

If no setting changes the frame count and the frames sit on a whole divisor
of the field rate, the game very likely sets that rate. That span does not
qualify. The second way, a raised rate, has a
[catalogue of methods](2026-12-24-frame-rate-methods.md). No method in it has
been taken through the gate.

Then check the chosen setting (scorer):

```sh
cargo xtask bench route compare --earlier --align play exact.json kit.json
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
  tool adds only `--format json`, and the frame reader needs the VI probe.
  Run `cargo xtask bench route frames` on the work directory's
  `interpreted.json` and `compiled.json`. The results must agree.
- Compare pictures of exact and kit runs at the start, middle and end of the
  span, then have an independent agent review them. The pairs are at slightly
  different guest moments. Where something shows in one and not the other,
  take neighbouring pictures of both runs before calling it a fault. Stills do
  not show flicker or motion.

Done: the span is within 5% of the steady rate and every check passes, or the
miss is recorded with its numbers. Record: every run and setting.

### 4.6 Scoring (scorer)

Rebuild the builder's recipe first: scripts, explorations, records, derived
image, map. Score only if every digest matches. The explorations take hours and
are most of the scoring time.

Score A1 with the exact binary of the commit the map was built with
([4.0](#40-set-up)). Take `PLAY_REQUEST` from a plain run of that binary with
`--format json`. Then check that the record run ends in the plain run's state
digest, and in that of the route's check 1. Give every run the route's save
option and its own disposable copy of any setup save. `COUNT_FROM` is the
request frozen with the coverage script. Run `coverage.route` in place of
`--input` to get the marked events and the record from one run.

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
- One `map_share.py` call takes one record. Its arguments are `RECORD MAP
  IMAGE`; a call without the image does not run.
- A share says nothing about code that the route and script did not run. Say
  how far into the game they went.
- Exit status: 0 pass, 1 fail, 2 unusable input. Both `map_share.py` and
  `map_key.py` also have 3, unscored. In `map_key.py` this means positive
  `by_address_only`: retain the diagnostic JSON but mark the clause not
  shown, not pass or fail.
- A2 and A3 come from 4.4 and 4.5, all at one commit.

**Answer key.** Check this **before** a game is chosen as keyed: does its
decompilation give a complete list of function addresses without a build? A
finished matching decompilation may give many addresses only through its link.
Count definitions against addresses. Making a key from part of the files leaves
the clause open unless the owner accepts it.

- Read the decompilation as data. Do not build or run it. Keep no names or
  source text if its licence does not allow that.
- A symbol file with image offsets needs no build, also where code shares
  addresses.
- A decompilation's whole-image digest may be of its built image. Check each
  compressed segment's digest.
- Check completeness: direct-call targets that are not listed (take a `jal`'s
  upper 4 bits from the caller), and the key's words against a memory dump.
- Report starts absent by kind as well as in total.

Done: each gate has a verdict and a saved report.
Record: tool commit, commands, verdicts. Publish unnamed counts only.

### 4.7 Cost log and recompute

Close the game's clock and add its lines. **Keep every raw output** until the
recompute is done: reports, bus logs, work directories, frame reports,
pictures, commands and binaries' digests. A deleted bus log leaves its
checkpoint clause to be read and not replayed. Plan the disk for them: the logs,
explorations and reports of one game can take several GB.

After the fifth game, before any result is called, a fresh agent with no
knowledge of the recorded figures recomputes all four gates from the stored
outputs. It writes its figures first, then compares. If it saw the recorded
figures first, call it a recheck, not a blind recompute. Ask it to check in
particular:

- that each steady rate follows the gate's definition or a frozen interval;
- that each comparison used the right mode;
- that every summary sentence holds under every way of counting, above all
  the fifth game against the first;
- which claims cannot be checked from what was kept;
- that every route, mark or tolerance changed after a base or kit run rests
  on an exact-machine check alone, and otherwise what the verdict is under
  the unchanged one.

Then record the outcome row. Corrections are added, not written over.

## Symptom index

"Round one" and "Round two" mean those rounds' private records.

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
| `cargo xtask bench route compare` refuses a jitter or phase copy | Two route files | Add `--same-actions` | [Tool notes](../../tools/bench/README.md#compare-one-route-on-two-machines) |
| Kit route fails `outside_window` with every action early | Plain comparison used for a faster run | Add `--earlier`. Record both | [#1893](https://github.com/boburning/pinch64/issues/1893) |
| `cargo xtask bench route audio` exits 2 | `--fields` is past the end of a run, often by one | Take the smaller span of the two reports | Round one scripts |
| Control boot for `cargo xtask bench route save` exits 1 | The earlier save must miss the mark | Check the reason is `mark_missed` | [Tool notes](../../tools/bench/README.md#check-a-save-made-in-play) |
| Save check fails `control_matched` | Dither noise lets the mark match both saves | Record all five runs with `--no-vi-gamma-dither` | Round one |
| Save differs "before" the route's save | The game saves by itself | Choose a mark that tells the two times apart | Round one |
| `cargo xtask bench route frames` says `VI gamma dither` | Noise makes every scanout new | `--no-vi-gamma-dither` on every machine | [#1943](https://github.com/boburning/pinch64/pull/1943) |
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
| `map_key.py` exits 3 (`by_address_only` above zero) | Key function without words matches any map section | Keep diagnostic counts; clause not shown, do not gate | [#2036](https://github.com/boburning/pinch64/issues/2036) |
| "No wrong library name" passes trivially | The maps carry no library names | Say so beside the verdict | [#1895](https://github.com/boburning/pinch64/issues/1895) |
| Exploration ends with a `pinch64 run ended with status 1`, no manifest | Guest halt under random input: stick held over a controller reset | Stop before the failing round and record the halt | [#2030](https://github.com/boburning/pinch64/issues/2030) |
| Low `share_with_idle` on a route record | Old record version places no idle lap | Read `share`. Record with a current build | Round one |
| Recipe rebuild has other digests | Hand-over corrupted, or other commit or Python | Do not score it. Ask again | Round one |
| Long replay lost | The container restarted | Keep commands to hand and rerun from the start | Round one |
| A summary says a clause holds "on every reading" and it does not | Not every way of counting was computed | Compute each. Recompute independently | [#1895](https://github.com/boburning/pinch64/issues/1895) |
| Cost totals miss reruns | Work was timed by estimate afterwards | Log start and stop by clock | Round one |
| Cargo fails: cannot read `config.mk` | The renderer submodule is missing | Run the `git submodule update` of 4.0 | Round two |
| Exploration stops at a restart | The container restarted | Repeat the identical command with `--resume`, and run it detached with a status file | Round two, [#2273](https://github.com/boburning/pinch64/pull/2273) |
| Exploration adds no functions in play | Random input cannot survive or cannot pass a step | Add scripted survival records and menu walks | Round two |
| A later-started exploration adds nothing | The same limit holds from there | Start in another area, and check what scripted play adds | Round two |
| A mode adds few functions but runs much code outside the map | Function count does not measure reach | Score a short record of each mode | Round two |
| A contact sheet shows no sign of a screen that ran | Sampling skips short screens | Take pictures closer together before saying "not reached" | Round two |
| Holdout `map_share.py` call with several records fails | It takes one record | Loop and sum (4.3) | Round two |
| A recipe's generator does not give the stated digests | It was retyped into the hand-over | Paste it from the file and check the outputs before sending | Round two |
| Move-the-cursor input does nothing | The menu reads the stick, not the D-pad | Use stick taps | Round two |
| A press in play is ignored | Play runs well below 30 frames a second | Hold it 6 requests or more | Round two |
| Pause closes again at once | A tap loop's next press confirms "continue" | Stop the loop before the pause | Round two |
| Route passes its checks, fails on base with identical earlier requests | A random layout seeded from guest timing | Nothing may depend on it. Shift the choosing segment | Round two |
| Mark passes on exact, missed on base, though menus match | Play moves per frame, so the view ends elsewhere | Mark screen-fixed things. Record the miss; do not repair it | Round two |
| Counter mark matches before and after the change | The digit is one or two cells of a wide region | Mark the digit's cells and measure both values | Round two |
| Mark over a translucent box or effect misses in the jitter copy | What shows through moves with absolute time | Mark opaque parts, widen as neighbours allow, or drop it | Round two |
| A wait never holds though its reference is 0 away once | Reference taken during a fade | Take it well after the page appears | Round two |
| A tight mark on a drifting view gives a large jitter difference | The camera still moves when it arms | Loosen, or wait for rest | Round two |
| Two save slots look the same | Only a small part differs | Region on that part, tight tolerance | Round two |
| Mark matches a black or wrong screen | Region a few cells off | Look at the picture at the matched request | Round two |
| A mark matches thousands of requests late | Reference from another character or setup | Take it from the same one | Round two |
| A mark matches a sister page at arming | The pages differ in a few letters | Region on the differing column, tighter tolerance | Round two |
| A saved-data mark is near its tolerance on the reload boot | An animated cursor over it | A region the cursor never covers | Round two |
| Save summary looks the same before and after | Only a coarse timer changes | Make the route long enough; check the save bytes | Round two |
| A setting changed though the screen was left by "cancel" | The game writes it anyway | Check the save bytes | Round two |
| A first wait times out with `--no-vi-gamma-dither` | Dark pictures differ much without dither | A measurement copy with no-dither signatures | Round two |
| `cargo xtask bench route frames`: "need each field's own RGB8 renderer scanout" | Blank scanouts at mode switches, or interlaced menus | Count segments within one mode | Round two |
| Window meets the slowed-span floors but is not slow | One long hitch at a load | Look at the flip gaps | Round two |
| A screen is slow on exact and at full rate on base | Only exact timing shows it | No span: run the base floor first | Round two |
| Span marks missed on base at `tol 2.00` | Base and exact pictures of one moment differ | Set a wider tolerance from exact runs, up front | Round two |
| Steady mark missed under a setting, span marks matched | The fixed-input walk ends elsewhere at full rate | A trial copy without the steady marks. Keep both results | Round two |
| Trial's `built` is below the plan's; `left_out` above 0 | Functions in KSEG1 are not compiled | Expected. Check the compiled share | Round two |
| `regions_mismatched` above 0 | Prepared code differs from memory, as with shared addresses | Affects only the compiled share. Record it | Round two |
| `inexact_dropped` above 0, trial passes | Not determined | Record it | Round two |
| Key check: absent starts at the vectors and in boot code | The decompilation lists no functions there | Count them and say so | Round two |
| Key check: kind `retired` mostly absent | Starts guessed from retirement are not listed | Read the total; report per kind | Round two |
| Many call targets in no segment of the key | A `jal`'s upper bits come from its caller | Take the top 4 bits from the caller | Round two |
| Decompressed image does not have the decompilation's digest | That digest is of its built image | Check each compressed segment | Round two |
| Many matched functions have no address in the repository | The linker gives them, not a symbol file | Check before choosing the game as keyed | Round two |
| Cost totals differ between logs | Times kept twice, or a restart not logged | The role's own log, with restarts noted | Round two |

## Gaps

The sources do not document these. Do not guess. Raise them.

- Choosing the games, drawing their order, writing the freeze record. A public
  method or tool for making an answer key.
- How much exploration is enough, and how to reach later areas that need play
  with a purpose. The second round's explorations mostly stayed in opening
  areas. Survival scripts are written by hand for each game.
- Public tools for the phase copy, for finding the menu presses that a start
  script needs, and for scripted survival input.
- Which marks in moving play hold on another runtime, beyond marking
  screen-fixed things. No check on the exact machine alone shows the weakness.
- Finding a slowed span other than by long runs and counting.
- Which intermediate drawing and fill values to try, and what makes a setting
  "the highest".
- How large the A3 picture review must be and what measure it uses, and how to
  judge flicker and motion. A tried method for a raised rate.
- The base runtime's own A1 shares: it does not feed the retire record.
- A fault that interpreted and compiled code share, on anything a route does not
  run. The trial cannot see it.
- Why `inexact_dropped` is above 0 on some games.
- A frame count for interlaced pictures.
- Where large raw outputs are kept, and how CI minutes are collected.
- The kit format and its signing.
- Derived-image dumps have been compared between two hosts only.
