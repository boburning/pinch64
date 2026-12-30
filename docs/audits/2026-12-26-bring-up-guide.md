# Bring-up guide and symptom index

For catalogue work follow [D33's scope](../DECISIONS.md#december-27-catalogue-scope)
and [working rules](../DECISIONS.md#december-28-speed-direction-for-native-builds).
Use the section you need or search the [symptoms](#symptom-index).
To reproduce the two earlier rounds use the [Phase A method](#reproducing-phase-a).

## 1. Choose and check a route

Within one session, work on one game at a time. Keep ROMs, maps, keys, scripts, routes, pictures,
signatures, reports, saves, states, plans and logs [private](../../tools/bench/README.md#private-test-inputs).
Publish only authorized unnamed aggregates. Check the current scope on
[#3](https://github.com/boburning/pinch64/issues/3) and
[#4](https://github.com/boburning/pinch64/issues/4). This work qualifies
neither a player default nor a distributable kit.

- Start on the exact machine. [Inspect chosen fields](../TESTING.md#shots-and-output-paths),
  develop fixed input from [states](../TESTING.md#state-files), then make
  a [route](../TESTING.md#routes) with waits and named actions from boot.
  Prefer screen-fixed marks. Check the closest wrong screen and try odd
  as well as even shifts in input. [Examples from the rounds](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#41-scoring-route-and-coverage-script-scorer)
  include menu, pause and first-read failures.
- Keep the comparison with the exact machine. **Never change a route to
  make the base runtime pass.** Record a miss. Correct a weakness only
  if a check on the exact machine alone exposes it. Preserve the original
  result, name the replacement and explain why. Match the revision,
  launch settings, inputs and intended timing profiles.
- Use the [action](../../tools/bench/README.md#compare-one-route-on-two-machines),
  [audio](../../tools/bench/README.md#compare-audio-in-play) and
  [cold save](../../tools/bench/README.md#check-a-save-made-in-play)
  comparisons on eligible runs. Record which events and how much play
  each reached. [Frame flips](../../tools/bench/README.md#count-frame-flips-between-actions)
  can reflect noise or one loading hitch. Check the pictures and gaps.
  See [rate methods and limits](2026-12-24-frame-rate-methods.md).

## 2. Prepare and test code

[#2127](https://github.com/boburning/pinch64/issues/2127#issuecomment-8202417335)
landed the opt-in headless path. Start with `cargo xtask program --help`
and the [research CLI](../../tools/bench/README.md#run-and-replay-a-cartridge-from-the-research-cli).
For a first map and a cycle of fallback, rebuild and rerun, use
[`learn`](../../tools/bench/README.md#learn-a-cartridge-with-one-command).
For a coverage investigation:

1. Record [scripted play](../TESTING.md#retirement-records) through
   different actions and menus. Then [explore from a later area](../../tools/bench/README.md#explore-a-cartridge-from-snapshots)
   with the same build and launch options as the state. Compare against an
   opening start. On [two games](https://github.com/boburning/pinch64/issues/2233#issuecomment-8178620484),
   scripted play found the most functions per field. After one opening run,
   a deep start added at least 69 functions, another opening at most 34.
   Other games and later areas remain untested by that comparison.
2. Look at end pictures, including modes random input never reached.
   Try a survival script if the game repeatedly stops on a continue screen.
   [Build the map](../../tools/bench/README.md#build-a-code-map-from-retire-records)
   in a reproducible record order. If words only exist after loading,
   [derive an image](../../tools/bench/README.md#derive-an-image-from-guest-memory)
   and use it consistently with that map. Keep the original boot cartridge.
   Use `--no-sweep` for the scored kit. Check inferred starts separately
   with `--check-sweep`. Unchecked guesses failed the key test.
3. [Measure unmapped work](../../tools/bench/README.md#measure-the-share-of-a-run-inside-a-code-map)
   per mode, including idle attribution. More records can yield fewer
   functions. Keep an unseen seed for a holdout. Catalogue work no longer
   requires separate writers and scorers. Coverage on any route the
   map builder has seen is not independent evidence. For a [key check](../../tools/bench/README.md#check-a-code-map-against-a-decompilation-key)
   read the decompilation as data. Do not build or run it. Report missing
   addresses, word evidence and unscored clauses.
4. The [public trial](../../tools/bench/README.md#run-the-public-native-trial)
   compares interpreted, compiled and replay execution. The [command](../../crates/pinch64-program/src/trial.rs)
   takes a field count. It cannot score a route. A pass leaves shared
   faults, play outside the workload, speed and device claims open.
   Keep the bus log with `--keep-log` when replay must be checked again.

For a reproducible handoff, keep the revisions, tools and versions, commands
and options, scripts and generators, record order and digests of binaries,
inputs, manifests, map, derived image and outputs. Rebuild in a fresh
directory and compare digests. Preserve the raw evidence through recomputation.
Link one private recipe from the private record.

## 3. The clock

Use the session clock below for [D35](../DECISIONS.md#d35-delivery-boundaries)
too. For D35, **include verification and device runs** in the line of
inquiry's budget even when catalogue scoring is logged separately.
Named experiments keep their own budgets.

- Count agent session wall time. A game's cost includes all roles on
  routes, coverage script, scene routes, map, native trial,
  setting and reruns after a failure.
- Each session logs start and stop by clock time whenever it starts, stops
  or switches game. Do not estimate later. Each role's own log is the source.
  A summary kept by someone else must agree with it.
- A game's cost is the **sum** of the role hours. Two sessions side by side
  for one hour are two hours.
- Time redone after a restart or a crash counts. Log the restart: when, what
  was lost and what was run again.
- Note other jobs on the same host. They slow runs and lengthen a game.
- For catalogue games report the cost, order, basis of choice, route
  depth and whether roles were isolated. Include abandoned games in the
  cost report. Log each game's cost and causes privately. Publish only
  authorized aggregates. There is no per-game hour limit. If one costs
  clearly more than its predecessors, post an unnamed note on
  [#3](https://github.com/boburning/pinch64/issues/3) with the cost,
  kind of cause and whether continuing is worthwhile. The working agent
  decides under [D33](../DECISIONS.md#december-28-speed-direction-for-native-builds).
  If the same main cause affects two or more games, improve the tools or
  this guide before starting another. Fix the relevant entry in place.
  Keep isolated incidents with the run.
- Shared tool work is logged apart, as the gate says. A change to this guide
  is shared tool work. Note which game prompted it.
- Making an answer key and the scoring runs are logged apart too, per game,
  and reported beside the cost figure. The search for a slowdown setting is
  the game's cost. The checks of the chosen setting are scoring. The owner
  agreed to the rule on keys and scoring runs for the second round, as
  [clarified on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8094314789).
- Also log per game: emulator wall time, process count, manual facts and
  patches, and what was slow. Total CI minutes for the round.
- In a frozen round work in order, one game at a time. Start no work on the next
  game before this game's kit is handed over for scoring.

Log line:

```text
date | start | stop | order number | role | task | per game or shared | notes
```

## Reproducing Phase A

A Phase A kit described a game's identity, switches, settings and checks,
without game code or data. Completion meant scoring the route, coverage
script, steady rate, map, native trial and setting (or recording no slowed
span), logging cost and keeping raw outputs. See the
[original kit criteria](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#1-what-a-kit-is-and-when-a-game-is-done).

The [frozen gates](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test)
and [full scoring procedure](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#4-steps) apply to the two historical
rounds. Follow the commits in each round's recipe, including the
[research draft](https://github.com/boburning/pinch64/pull/2040) where
specified. Its Python commands and timing settings belong to that
revision. The later Rust trial is a separate check.

- Use the [roles and recipe](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#2-roles-and-separation) for isolation,
  the [exact-machine scoring route and coverage script](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#41-scoring-route-and-coverage-script-scorer),
  and the [frozen steady rate and span](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#42-steady-rate-and-slowed-span-scorer).
  Withhold those inputs, scene routes and keys from discovery.
- Follow [map construction and holdout](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#43-code-map-map-builder),
  the [route trial](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#44-native-build-trial), [slowdown setting](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#45-slowdown-setting)
  and [scoring](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#46-scoring-scorer) at the round's revision.
  Keep all outputs for the [independent recompute](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#47-cost-log-and-recompute).
  Someone who saw the figures can recheck them but cannot recompute blind.
- The 12-hour median and fifth-versus-first comparison were **Phase A**
  gates. See the [actual scores and limits](../DECISIONS.md#december-27-catalogue-scope)
  and the [original gaps](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-bring-up-guide.md#gaps).

## Symptom index

These are observations from the two rounds. Try the check under your
conditions before drawing a conclusion. Route fixes below apply during
development on the exact machine. Preserve frozen comparisons.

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
| `--state` refused with `--route` | Not supported | Develop as scripts from states, then add waits | [TESTING](../TESTING.md#state-files) |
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
| Base and exact appear identical | Wrong binary, profile or invocation | Check [effective timing](../TESTING.md#guest-timing) and the [research receipt](../../tools/bench/README.md#run-and-replay-a-cartridge-from-the-research-cli) | Round one used a different launch path |
| `native-trial` exits 2 | No verdict, for example an occupied work directory | Use a fresh directory and check [prerequisites](../../tools/bench/README.md#run-the-public-native-trial) | [Trial runner](../../crates/pinch64-program/src/trial.rs) |
| Checkpoint equality cannot be rechecked later | The trial deletes the bus log | Pass `--keep-log` | [#1895](https://github.com/boburning/pinch64/issues/1895) |
| Key check fails on many absent starts | Swept starts | Build with `--no-sweep` | [#1891](https://github.com/boburning/pinch64/issues/1891) |
| Starts in the middle of functions, all absent | `call_elsewhere` starts of an older builder | Rebuild with [`map-build`](../../tools/bench/README.md#build-a-code-map-from-retire-records) | [#2034](https://github.com/boburning/pinch64/pull/2034) |
| Share low with many `excluded` where overlays share addresses | Older reader excluded by address alone | Recheck with [`map-share`](../../tools/bench/README.md#measure-the-share-of-a-run-inside-a-code-map) | [#2033](https://github.com/boburning/pinch64/pull/2033) |
| Every start in loaded modules counts absent | Key lists fixed-address code only | Use a version 2 key with modules | [#2035](https://github.com/boburning/pinch64/pull/2035) |
| `map-key` exits 3 (`by_address_only` above zero) | Key function without words matches any map section | Keep diagnostic counts; clause not shown, do not gate | [#2036](https://github.com/boburning/pinch64/issues/2036) |
| "No wrong library name" passes trivially | The maps carry no library names | Say so beside the verdict | [#1895](https://github.com/boburning/pinch64/issues/1895) |
| Exploration ends with a `pinch64 run ended with status 1`, no manifest | Guest halt under random input: stick held over a controller reset | Stop before the failing round and record the halt | [#2030](https://github.com/boburning/pinch64/issues/2030) |
| Low `share_with_idle` on a route record | Old record version places no idle lap | Read `share`. Record with a current build | Round one |
| Recipe rebuild has other digests | Hand-over corrupted, or another commit or tool version | Do not score it. Ask again | Round one |
| Long replay lost | The container restarted | Keep commands to hand and rerun from the start | Round one |
| A summary says a clause holds "on every reading" and it does not | Not every way of counting was computed | Compute each. Recompute independently | [#1895](https://github.com/boburning/pinch64/issues/1895) |
| Cost totals miss reruns | Work was timed by estimate afterwards | Log start and stop by clock | Round one |
| Cargo fails: cannot read `config.mk` | The renderer submodule is missing | Follow [renderer setup](../DEVELOPMENT.md#parallel-rdp-fixtures) | Round two |
| Exploration stops at a restart | The container restarted | Repeat the identical command with `--resume`, and run it detached with a status file | Round two, [#2273](https://github.com/boburning/pinch64/pull/2273) |
| Exploration adds no functions in play | Random input cannot survive or cannot pass a step | Add scripted survival records and menu walks | Round two |
| A later-started exploration adds nothing | The same limit holds from there | Start in another area, and check what scripted play adds | Round two |
| A mode adds few functions but runs much code outside the map | Function count does not measure reach | Score a short record of each mode | Round two |
| A contact sheet shows no sign of a screen that ran | Sampling skips short screens | Take pictures closer together before saying "not reached" | Round two |
| Holdout `map-share` call with several records fails | It takes one record | Sum the counts across single-record calls | Round two |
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
