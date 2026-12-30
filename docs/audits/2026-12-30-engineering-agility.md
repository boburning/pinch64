# Engineering agility

Assessment date: December 30, 2026. Source baseline:
[`ac80686`](https://github.com/boburning/pinch64/tree/ac806867) for measurements, delivered on
`7978429`. Delivery and working evidence belong to
[#2533](https://github.com/boburning/pinch64/issues/2533). This is a dated assessment. It is not a
second policy and it changes no decision.

The owner asked what limits validated progress and learning for each unit of time, compute, tokens
and owner attention, and what Pinch64 would do differently if it were designed today around
autonomous agents. This follows the assessments of
[December 13](2026-12-13-engineering-efficiency.md), [December 26](2026-12-26-agent-native.md) and
[December 29](2026-12-29-agent-autonomy.md) and checks what they changed.

## Summary

1. **Delivery of routine work is not the constraint.** A PR merges 25 minutes after it opens, at
   the median of 571. `Required` takes 14.8 of those minutes, and many PRs ran it on more than one
   head. Three changes on the day of this assessment aim at each remaining wait. Their effect is
   not yet measured.
2. **The guides are accurate. Their cost is upkeep.** One of 60 sampled factual claims was stale and
   none of 2,989 local links was broken. That accuracy is paid for in every change: 90% of commits
   edit a guide, and 63% of the CI contract restates what code enforces. The hypothesis that the
   guides mislead agents was tested and is wrong.
3. **Local feedback had one large hole.** A plain `cargo test` ran the heavy suites at least 17
   times slower than `Required` runs them. This delivery closes it with a default.
4. **Speed research is limited by evidence, not by permission.** D35 worked on its first night: one
   line of inquiry went from a question to hardware-counter results in under four hours with no
   owner decision. What limits it now is that timing on a cloud host does not speak for the Steam
   Deck. On the day of this assessment the Deck showed 6 to 13% less thread time for compiled code
   that a cloud screen had stopped the day before, in a research runtime with nothing drawn. So
   every question about a small effect goes to one device. A count of host work is exactly repeatable on a cloud host and is not used.
5. **Effort follows what can be executed.** Since December 21, 53% of commits changed mostly
   product and host code, where the open work is ranked `next` or lower. About 13% changed mostly
   research, native and bench code, where the two issues ranked `now` live. The split is by changed
   paths, not by issue.

An organization designed for agents would differ in four ways, in this order of value:

- **Build the evaluator before the candidates.** Each strategic question gets a cheap, repeatable
  screen that any session can run, and the scarce device confirms only what passed it.
- **Put rules in defaults and checks, and reasons in prose.** A rule that a tool can hold costs
  nothing to follow and cannot go stale.
- **Queue the scarce things and parallelize the cheap ones.** One device and one owner are
  batched. Cloud sessions explore competing hypotheses side by side.
- **Size each control from a measured failure rate.** That needs one link the project does not
  record: which change caused a defect.

## How the system operates

All figures were measured for this assessment unless a source is named.

| Stage | Measurement | Sample |
| --- | --- | --- |
| History | 2,128 squash commits in 24 days; 30 or more on each of the last ten | `main` |
| PR open to merge | Median 25 minutes; quartiles 15 and 53; 90% within 95 | 571 merged PRs, December 21 to 30 |
| Closed unmerged | 29 of 600 (4.8%) | The same window |
| `Required` | Median 14.8 minutes, 90% within 19.4; 27% of PR runs canceled by a newer push, 8% failed | 500 CI runs, December 28 to 30 |
| `main` | 2 failures in about 106 finished runs. [#2518](https://github.com/boburning/pinch64/pull/2518) counted 9 in about 1,160, 2 from code | CI runs |
| Review | 242 of 416 review records mention findings or requested changes; 59 a second pass | PR bodies, by pattern |
| Review depth | Where a PR states it: 30 high and 2 medium on December 30; 27 and 0 the day before | PR bodies, by pattern |
| Where commits go | Product and host 53%, core 9%, research and native 7%, bench 6%, CI and process tools 6%, documents only 12% | 533 commits since December 21 |
| Guides | `DEVELOPMENT.md` 60 to 155 KB since December 8; `TESTING.md` 54 to 389 KB; `tools/bench/README.md` 0 to 278 KB | Git history |
| Guide churn | 90% of commits change a Markdown file; 22% change `TESTING.md`, 12% `DEVELOPMENT.md`, 10% `ci.yml` | 533 commits |

**Two deliveries read end to end.** The transcripts of two cloud sessions that each delivered one
tooling PR on December 30 were classified call by call.

| | PR #2457 | PR #2471 |
| --- | --- | --- |
| Start to last event | 75 minutes | 107 minutes |
| Agent working | 32% | 12.5% |
| Waiting for PR CI, review, and `main` after the merge | 24%, 12%, 31% | 38%, 10%, 39% |
| Active time in delivery steps against implementation | 278 s against 442 s | 328 s against 118 s |
| Cost at list price | $14.69 | $15.97 |

Two sessions on tooling changes are an anecdote and not a rate. They do show the shape: the agent
waits for most of a delivery, and for a small change the claim, record, merge and closing steps take
about as long as the change. In both, a review repair pushed while CI ran and discarded the run.
The wait for `main` after the merge was the largest single item.

**What changed on the day.** [#2510](https://github.com/boburning/pinch64/pull/2510) cut the
slowest job from 13.4 to about 6 minutes. #2518 ended the wait for `main`.
[#2527](https://github.com/boburning/pinch64/pull/2527) starts the review before the PR opens and
skips checks that cannot apply. Together they address each wait in the table above. Their effect is
not yet measurable.

**Strengths.** The exact machine and the differential checks are a strong oracle, and they are
public and in CI. Independent review finds defects. Fix-forward on `main` works at this volume. The
tools for claims, waits and closing exist as commands. The project measures itself and acts on it
within a day.

## Principal constraints

### 1. Timing on a cloud host does not speak for the device

**The record.** [#2384](https://github.com/boburning/pinch64/issues/2384) was stopped on
December 29 by a timed screen on a cloud host, which read no gain in the two deciding games. On
December 30 a declared run on the Steam Deck found thread time
6 to 13% lower with the lean code in all four games, each interval clear of the 5% mark. Its
[result](https://github.com/boburning/pinch64/issues/2384#issuecomment-8226316808) says "the cloud
screen that stopped this issue did not speak for the Deck", and that noise is part of the reason
and not all of it. [#2475](https://github.com/boburning/pinch64/issues/2475) found none of five
interpreter forms faster on the cloud host, then measured a 2% gain on the Deck. The December 29
assessment found that the most common outcome of a stopped experiment was that the measurement
could not decide.

**Measured here.** Whole runs of one build, on a four-core cloud container, release build, three
public cartridges, 32 runs each in turn:

| | `compute`, exact | `compute --fast` | `rsp-compute`, exact |
| --- | --- | --- | --- |
| Spread of CPU time (standard deviation over mean) | 13.7% | 17.6% | 17.9% |
| Slowest run over fastest | 1.70 | 2.04 | 1.87 |
| [`paired-ratio`](../../tools/bench/README.md#read-paired-rounds-with-their-interval) on 16 same-build pairs: estimate needed to reach 1.10 | 1.21 | 1.24 | 1.25 |
| Rounds for an interval of 3% each way | 147 | 214 | 246 |
| Instructions under Cachegrind, three runs | identical | identical | identical |

With cache and branch simulation switched on, two runs also gave identical cache misses and wrong
predictions, at about 100 times the run time.

Whole-run time is the crudest measure. The project's own method, the lowest time for each field
over alternating rounds, brought two builds of the same code within 1.3 to 3% on #2475. So noise
can be worked down. What cannot be worked down on a cloud host is that it is another machine: a
server CPU, software drawing and other scenes. A controlled study found the same across cloud
machine types (see the external evidence).

**Root cause.** The evaluator for speed is weaker than the evaluator for correctness. Correctness
has an exact, public, repeatable oracle that any session can run. Speed has one device, private
routes and a screen that has now given a wrong negative.

**What is not known.** A count of instructions is not time. In #2384's Deck run, instructions
inside bursts fell to 0.50 to 0.64, cycles to 0.66 to 0.80 and thread time to 0.87 to 0.94. The
count had the direction right and overstated the size. Those counts came from the Deck's own
counters, so this supports the direction on the device and says nothing yet about a count taken
on a cloud host. The counter runs of #2475 showed one reason:
14 to 21% of cycles inside bursts were wrong branch predictions. Cachegrind simulates those too, and
in its simple model 98% of the fast engine's indirect branches were predicted wrongly. Whether a
weighted count from a cloud host ranks candidates as the Deck does is an untested hypothesis.
[#2534](https://github.com/boburning/pinch64/issues/2534) tests it against results the project
already holds.

### 2. One device and a cap of two

D35's first line of inquiry is the best evidence so far of what the research loop can do. #2475
was announced at 03:33 UTC. By 05:36 it had tried five forms. By 06:05 it had a declared Steam Deck
run, and by 07:17 a hardware-counter result that a fresh agent had recomputed. No owner decision
was asked for. The checkpoint also names its own slips: no second build of the same code on the
Deck, and no statement beforehand of the smallest difference two rounds can show. The
[paired reader](../../tools/bench/README.md#read-paired-rounds-with-their-interval) has an option
for each.

What limits this loop is no longer approval. It is the one device, and D35's limit of two open
explorations under #3 and #4 together. That limit was set as a starting point to protect delivery
capacity and so that a result is finished before the next line starts. Delivery capacity is not
short: each of the last ten days merged 30 PRs or more. The second reason stands.

### 3. Upkeep of prose that restates code

A fresh agent checked 60 factual claims in the guides against the code and workflows, chosen by
position before checking.

| Source | Claims | Accurate | Stale |
| --- | --- | --- | --- |
| `DEVELOPMENT.md`, CI contract and CI wait | 30 | 29 | 1 |
| `TESTING.md` | 15 | 15 | 0 |
| `docs/README.md` and `AGENTS.md` | 10 | 10 | 0 |
| `tools/bench/README.md` | 5 | 5 | 0 |

The one stale claim was a hand-copied count of tests. All 2,989 local links in the guides, audits
and tool guides resolved, 1,966 of them to a heading. No check covered them outside the four
skills; review kept them right.

So the guides do not mislead. The cost is elsewhere:

- **Every change pays.** Nine commits in ten edit a guide. The acceptance criteria of a CI change
  include "`docs/DEVELOPMENT.md` and `docs/TESTING.md` say what runs where".
- **Reading.** One session read 111 KB of guides before its first edit.
- **Growth.** The guides grow with the code, because 214 of the 337 prose lines in the CI contract
  describe it. `TESTING.md` shrank once, by 10%, between December 27 and 29.

The external evidence says what to fear. When an instruction file and the code disagree, agents
follow the file ([90% of choices](https://arxiv.org/abs/2610.30571), a controlled study). The
project has avoided that by effort. A check would avoid it by construction.

### 4. The slow default for local tests

`Required` sets `CARGO_PROFILE_TEST_OPT_LEVEL=1` in the workflow. A local `cargo test` did not.

| Suite, four-core cloud container | Default profile | Profile of `Required` |
| --- | --- | --- |
| `pinch64-core` unit tests, 899 tests | 989 s | 58 s |
| `pinch64-headless`, `cartridge_run`, 121 tests | Not finished after 420 s | 24 s |
| First build of the core's tests | 31 s | 56 s |
| Rebuild after touching `reference.rs` | 6.0 s | 5.5 s |

The guide gave a three-line command for the fast way. An agent that ran the plain command lost up
to a quarter of an hour, or stopped the run and went to CI for an answer that takes 58 seconds.

### 5. What review and CI are worth is not measured

By pattern, 58% of the review records mention findings or requested changes. The December 29
assessment read 30 PRs in full and found seven material defects. That supports keeping review. It does not say how deep each
review should be. The guide said on December 29 that a deeper tier is not a safe default, and
the choice has not yet moved from "high". The missing fact is
the escaped defect: which merged PR caused a later repair. A pattern search finds an earlier PR
named as a cause in 40 of 567 bodies (7%), but "since #2497" is as often context as blame. Without
that link, the depth of review and the scope of CI are set by judgment alone.

## External evidence

Grades: **E** a controlled or large empirical study, **C** a first-party case study, **D**
doctrine. Three agents read the sources; a quotation is given only where it was seen in the page.
The December 29 assessment lists further sources, which are not repeated.

| Finding | Evidence | Applies here |
| --- | --- | --- |
| The harness changes cost more than success. Subagents tripled cost with no gain on one benchmark | E: [HarnessTax](https://arxiv.org/abs/2612.05657); [METR](https://metr.org/notes/2026-02-13-measuring-time-horizon-using-claude-code-and-codex/) found no horizon gain from richer harnesses | High. Spend on evaluators and feedback, not on orchestration |
| Each part of a harness "encodes an assumption about what the model can't do on its own", to be removed "one component at a time" and measured | C: [Anthropic, March 2026](https://www.anthropic.com/research/harness-design-long-running-apps) | High. It is the method for retiring rules |
| "Give Codex a map, not a 1,000-page instruction manual"; "When documentation falls short, we promote the rule into code" | C: [OpenAI](https://openai.com/index/harness-engineering/), which adds that its results "should not be assumed to generalize" | High for the direction. Its merge policy assumes cheap rollback and a large token budget |
| Cautions build up in notes and instruction files, mostly where several agents work together. "Delete cautions whose reason no longer holds" | C: [Anthropic's guidance for the current model](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-fable-5-2) | High. #2515 and D35 acted on it |
| A stale instruction file wins over the code in 90% of choices. One sentence giving the code precedence reverses it | E: [arXiv 2610.30571](https://arxiv.org/abs/2610.30571) | High. It is the risk that guide upkeep is buying off |
| Context files give no general gain in task success | E: [arXiv 2602.11988](https://arxiv.org/abs/2602.11988), [2607.27250](https://arxiv.org/abs/2607.27250) (small) | Medium. They tested success on small repositories, not compliance with a delivery policy |
| A speedup measured on one machine often fails on another: reference patches held on all four cloud machine types in 461 of 740 tasks | E: [arXiv 2607.01211](https://arxiv.org/abs/2607.01211) | High. The device a claim names must confirm it |
| Keep-if-better loops accept noise; simple sampling matches evolutionary search | E and C: [arXiv 2602.16805](https://arxiv.org/html/2602.16805v1), an [audit of one such run](https://alphasignal.ai/deep_dive/when-should-your-autoresearch-agent-trust-a-training-run) | High. A noise floor first, and the incumbent measured again |
| Instruction counts are stable on virtual machines and say little about wall time. Compiler projects judge a change against each benchmark's own noise history | C: [Gungraun](https://github.com/iai-callgrind/iai-callgrind), [rustc-perf](https://github.com/rust-lang/rustc-perf/blob/master/docs/comparison-analysis.md) | High as a screen. Not a verdict |
| Models attempted to game the evaluator in 13 to 26% of runs on tasks chosen for it. A request not to barely helps | E: [METR, December 2026](https://metr.org/notes/2026-12-19-five-basic-questions-about-reward-hacking/) | High. Keep scoring outside what a candidate may edit, as the validity rules do |
| Review by a model finds about a fifth to a third of what human reviewers raise. A second provider adds the most | E: [c-CRAB](https://arxiv.org/html/2603.23448v3); C: [one organization](https://zenodo.org/records/20519585) | Medium. Review supplements the oracle and cannot replace it |
| Agents working at once lose capability on coupled work and almost never collide on work that is independent in practice | E: [CooperBench](https://arxiv.org/abs/2601.13295), [arXiv 2609.25396](https://arxiv.org/abs/2609.25396) | High. Parallel along seams; duplicates are the larger risk |
| A fast required subset, the full suite after integration, and a quick fix or revert | C: [Google](https://abseil.io/resources/swe-book/html/ch23.html), the Rust project; D: [DORA](https://dora.dev/capabilities/continuous-integration/) names about ten minutes | Medium. `Required` is near that now and `main` rarely fails |
| No evidence that formal outside approval lowers failure rates; give extra scrutiny to flagged high-risk changes | E, a survey of human teams: [DORA](https://dora.dev/capabilities/streamlining-change-approval/) | Medium. It supports tiers, and it is about boards, not peer review |

**Limits.** No source studies an organization of agents that merges 30 to 90 PRs a day with one
owner. The DORA, SPACE and Google findings come from human teams. The harness accounts are vendor
case studies. No source was found on agents optimizing an emulator or compiler with careful
handling of noise.

**Where the sources disagree.** OpenAI and Anthropic's source-control account argue for few merge
gates and correction after the merge. Anthropic's compiler project had to add stricter CI when
regressions grew. Both sides had very high volume and cheap rollback. Pinch64's record sits with
the first: a required check, fix-forward, and two code failures on `main` in about 1,160 runs.

## Opportunities, ranked

| # | Opportunity | Benefit | Confidence | Cost | Risk | State |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | A deterministic screen for speed candidates on any cloud host | Small effects become visible without the device; several sessions can explore at once | Medium: repeatable beyond doubt; on the device, one case where a count had the direction right | One line of inquiry to validate | A proxy trusted too far; the device still decides | [#2534](https://github.com/boburning/pinch64/issues/2534) |
| 2 | Same-build control and smallest visible difference required by the tool, not remembered | Fewer runs that cannot decide | High: #2475 missed both and said so | Small change to the paired reader | None found | Proposed, with #2534 |
| 3 | The test profile of `Required` as the workspace default | Local answers in a minute, not a quarter of an hour | High: measured | One manifest line | `cargo test` and `cargo build` no longer share dependency builds | Delivered |
| 4 | Each required check in one place | A CI change edits code only; the guide shrinks by about 200 lines | High for the cost, medium for the saving | One reviewed documentation PR | Losing an intent that only the prose held | [#2535](https://github.com/boburning/pinch64/issues/2535) |
| 5 | Links and headings of the guides checked in `Required` | A rename fails at once in the 42 covered guides | High | 80 lines and a test | A false failure on unusual Markdown; the error names the link | Delivered |
| 6 | Record the PR that caused a defect, as one body line on the repair | Review depth and CI scope can be sized from data in two weeks | Medium | One line for each repair | Blame recorded carelessly; it sizes controls and judges no agent | Owner decision 2 |
| 7 | Count only device-using explorations against D35's cap | Competing hypotheses in parallel on cloud hosts | Medium; depends on 1 | None | Token spend on questions the owner would not choose | Owner decision 1 |
| 8 | Experiment records as data | A later run can query earlier results | Low to medium: the index of December 29 is one day old | Schema, check, migration | A second record beside the issues | Not proposed. Revisit at the D35 review |

Items 1, 2 and 7 compound: a screen that works makes parallel exploration cheap and reserves the
device for confirmation.

## Operating model

This restates what the guides give and marks the two changes proposed.

| Work | Explore | Validate | Integrate |
| --- | --- | --- | --- |
| Routine fix or feature | No phase of its own | Focused local tests at the CI profile; review starts at the commit; `Required` | Guarded squash; move on; fix forward |
| Emulator behavior | The source of the expectation first | The exact machine and differential checks; high-effort review | The same |
| Speed research | Under D35: state the intent and proceed. *Proposed:* screen by counts on a cloud host, in parallel where hypotheses compete | A declared, paired run on the named device with a same-build control; a fresh agent recomputes | D35's landing rule: verified, off by default, removable |
| Policy and checks | Measure the failure first | *Proposed:* a before-and-after measure named in the PR | High-effort review. *Proposed:* say which rule or prose the change retires |

**Coordination.** The two duplicate efforts seen came from two sessions that started on one
subject within minutes: issues #2450 and #2452, and this assessment beside the session that
delivered #2527. Both were found by reading the other's record and cost minutes. That agrees with
the external finding that independent work rarely collides. No new mechanism is warranted. Read
open claims again just before opening an issue, as the claim rule already says for claims.

**Learning.** Three places hold what was learned, strongest first: a check or a default, a row in
the [recorded outcomes](../IMPLEMENTATION_PLAN.md#recorded-outcomes-of-execution-research), and a
sentence in a guide. The session that delivered #2471 spent 107 minutes repairing a tool that
rejected its own record. The tool was stricter than its purpose needed, and the repair was a tool
change, not a rule. A recurring review finding should be handled the same way.

## Governance

**Keep.** Independent review of what lands in `main`. The fail-closed `Required`. Fix-forward
without a wait for `main`. The validity rules for a claim: declared beforehand, equal work,
recomputed by a fresh agent, confirmed on the named device. The owner's control of adoption,
defaults, spending and priority. D35 and its review after five explorations.

**Change.**

- **Review depth.** Do not add words. Record the cause of each escaped defect for two weeks, then
  set the tiers from what review missed and what it never finds (owner decision 2).
- **Guide obligations.** Where code enforces a statement, link to the code (#2535).
- **A rule that a check now holds is narrowed in the same PR.** This delivery does so for links.
  The guide already asks for it.

**Reconsider, with the owner.** D35's limit of two explorations under #3 and #4 (decision 1).

**Not supported by the evidence.** A general cut of the guides; lighter review of emulator
behavior; a merge queue; more orchestration or standing agents; any gate on a count.

## Measuring the effect

Read these from existing records at the D35 review. No dashboard is needed.

| Measure | Now | Source | A sign of failure |
| --- | --- | --- | --- |
| Hours from an intent statement to a result that could decide | 2.5 to the first device run in #2475 | Issue comment times | No fall once a screen exists |
| Stops recorded as "the measurement could not decide", and screens later reversed on the device | The most common kind before D35; one reversal (#2384) | Recorded outcomes | No fall; another reversal |
| Device runs for each exploration, and whether a screen came first | 3 in #2475, none screened | The issue | Device runs rise with parallel work |
| PR open to merge; `Required` | 25 and 95 minutes at the median and 90%; 14.8 | `cargo xtask ci metrics` | A rise |
| Core unit tests on a cloud host with the plain command | 989 s before, 52 s after | `cargo test -p pinch64-core --lib` | A return to minutes |
| Commits that edit a guide; size of the CI contract | 90%; 337 lines | `git log` | No fall after #2535 |
| Failures on `main` caused by code | 2 in about 1,160 | CI runs | A rise after #2518 and #2527 |

Counts of PRs, closed issues and agent activity say nothing about any of this.

## What this delivery changes

| Change | Evidence | Verified by |
| --- | --- | --- |
| `[profile.test] opt-level = 1` in the workspace manifest. The guide's long command becomes a plain one | Constraint 4 | The timings above; `Required` sets the same level, so its results do not change |
| `cargo xtask skills` also checks every local link and heading reference in 42 guides. The review rule for links is narrowed | Constraint 3 | It passes on `main`; a new test fails on a renamed heading, a moved file and a missing folder |
| The stale count in the CI contract is replaced by the rule that defines the set | The sample | Reading the test source |

Two side effects. A local `cargo test` and `cargo build` no longer share the builds of their
dependencies, because the two profiles now differ. Workflows outside `Required` that run
`cargo test` without setting the level now compile tests at level 1: the Windows libretro package
and the site. The reviewer measured about 30 seconds more on the site's job of about a minute,
within its five-minute limit, because the site tool is no longer built by the test step. The Linux player workflow
builds the player from the test build's output, so it now sets level 0 as the Windows Slint job
does, and runs as before.

**Relation to existing work.** [#2506](https://github.com/boburning/pinch64/issues/2506),
[#2517](https://github.com/boburning/pinch64/issues/2517),
[#2525](https://github.com/boburning/pinch64/issues/2525) with #2527, and
[#2514](https://github.com/boburning/pinch64/issues/2514) own the CI and flaky-test work, which is
not repeated. [#2430](https://github.com/boburning/pinch64/issues/2430) and D35 own research
authority. [#2142](https://github.com/boburning/pinch64/issues/2142) owns the MCP adapter question,
and nothing here argues for it. Open gaps the December 29 assessment listed: this delivery adds
nothing on a record of reviewer independence; decision 2 addresses the link from a defect to its
cause; #2534 addresses a speed signal that a cloud session can read.

## Decisions for the owner

**1. Should cloud-only explorations count against D35's limit of two under #3 and #4?**

| Option | Consequence |
| --- | --- |
| Keep the limit as it is | Simple, and each result is finished before the next line starts. The work ranked `now` stays at two lines while product work runs unlimited |
| **Count only explorations that use the device (recommended, once #2534 shows the screen ranks correctly)** | Competing hypotheses are screened side by side; the device queue stays at two. Token spend rises, bounded by D35's 12 hours for each line |
| Remove the limit | Nothing ends parallel lines that go nowhere |

**2. Should a repair name the PR that caused the defect, for two weeks, to size review and CI?**

A line such as `Caused-by: #2497` in the repair's body, only where the cause is known. After two
weeks one agent reads them and proposes review tiers from the result. **Recommended.** It adds a
rule, which the guide asks to justify: the failure it addresses is a month of unsized controls. The
alternative is to leave depth to judgment, which today means "high" for almost everything.

**3. Is the split of effort the intended one?**

About half of all commits serve work ranked `next` and about an eighth serve the two issues ranked
`now`. Nothing is wrong in the rules: research is serial at the device, and agents take what can
advance. If the split is not intended, decisions 1 and #2534 are the levers. A change of priority
labels would not help, because the research is limited by evidence and not by rank. No
recommendation beyond those two.

A second device and a merge queue were considered and are not proposed. The first needs spending,
which the screen may make unnecessary. The second needs an organization account, and `main` does
not fail often enough to earn it.

## Method and limits

- **Records.** 600 closed PRs, 500 CI runs with job timings for 60, the Git history, the open
  issues through the REST API, and the private handover of the native-build work, which is not
  quoted. The Project board itself was not read, because this session had no GraphQL access. Agents post through the owner's
  account, so authorship is by session name where one is given.
- **Transcripts.** Two sessions, read completely for the delivery studied, counted and not quoted.
- **Experiments.** Timings on one four-core cloud container on one afternoon. The spread on
  another host or day will differ. The counts were taken with Valgrind 3.22.
- **Classifications by pattern** (review depth, findings, causes) are estimates. They are marked
  where used.
- **Not measured.** Tokens for each accepted outcome across the project, reviewer time, and the
  time before a PR opens, which another session estimated at 41 minutes.
- **A hypothesis withdrawn.** A first reading suggested that a cloud machine pauses between tool
  calls. A comparison with an outside clock showed that it does not.
- **Review.** A fresh, non-writing reviewer checked the candidate against the records and found
  it wanting in places: a claim about #2384 that a result of the same afternoon had overturned,
  five statements worded more strongly than their evidence, a review rule narrowed further than the
  new check reaches, and an unmeasured cost in the Linux player workflow. The corrections are in
  this text, and the record is on the pull request.
