# Agent autonomy, decision authority and experimental development

Assessment date: December 29, 2026. Source baseline:
[`b51e3be`](https://github.com/boburning/pinch64/tree/b51e3bedf78100f878e02a7b655ec6de3c3b6581).
Two changes that merged during the delivery, #2431 and #2435, are named where they matter.
Delivery and evidence belong to [#2430](https://github.com/boburning/pinch64/issues/2430).
This is the evidence and original draft. Use [D35](../DECISIONS.md#d35-delivery-boundaries)
for the approved scope, including the later landing rule and clarifications.

The owner asked whether Pinch64's issues, research gates and approvals constrain agents more than
their risks justify. That was a hypothesis to test.

## Summary

**The hypothesis is wrong for routine and product work and right for execution research, with two
corrections.**

- **Routine and product work is delegated and fast.** In the 150 most recent merged PRs the median
  time from opening to merge was 23 minutes. Product packages ran for hundreds of comments with at
  most one or two owner decisions. Agents departed from an issue's suggested method without asking,
  and reviewers judged the result. Independent review found a code defect in 5 of 11 sampled
  production PRs.
- **Execution research runs on an allowlist.** D33 names the experiments that are authorized and
  ends two sections with "Nothing else is authorized." In ten days the owner made about 56 recorded
  decisions about execution research. About 16 were permission to investigate and 4 were about
  adoption.
- **First correction: the owner is not the slow part.** The median answer took about 90 minutes.
  In at least ten recorded cases the owner chose something more permissive than the agent's own
  proposal or rule. Much of the restrictive text in research issues was drafted by agents, as far
  as one shared account shows, and agents then waited on it.
- **Second correction: the integrity controls are not the problem.** Fixing a comparison before its
  run, equal work, and recomputation by a fresh agent caught real errors. They stay.
- **Stops are recorded as closures.** Of about 25 stopped or parked efforts, none shows that a
  direction is infeasible. Every verdict that decided a gate on compiled CPU code since December 20
  was reached on a cloud host with software drawing, while the question is now stated for the
  Steam Deck.

[#2425](https://github.com/boburning/pinch64/pull/2425) and
[#2435](https://github.com/boburning/pinch64/pull/2435) merged during this assessment, at the
owner's request. Together they let the working agent own a research question inside an approved
scope and budget, keep exploration, verification and adoption apart, and let the agent revise its
own exploratory methods and checkpoints. Two gaps remain: each new question still needs its own
approval, and nothing recorded what a stop left open.

**This delivery** makes the changes that existing authority permits: a summary of who decides
what, a rule for recording what a stop shows, guidance for declaring experiments and writing issues,
an index of earlier outcomes, and a tool that reads a timed comparison with its interval.

**One decision is for the owner:** [standing authority to explore](#the-decision-for-the-owner),
drafted as D35. In a small pilot, most answers to "may I start this isolated experiment?" without
the draft were to wait for the owner: 18 of 24. With the draft, none of 8 were. All eight agents
left "may I adopt this?" with the owner.

## Method and limits

Six fresh agents gathered evidence, three from the repository and GitHub and three from primary
external sources. Eight more ran the [pilot](#pilot). This document keeps the conclusions;
the issue holds the links.

- **Repository audits.** 67 of 276 issues were classified statement by statement. 150 merged PRs
  from 54 hours were measured, and 30 were read in full. Every gate, stop rule and owner decision
  for execution research from December 20 to 29 was listed.
- **One account.** Agents post through the owner's GitHub account. An owner decision is identified
  where a comment says it records one. Counts of decisions are a classification and may be off by a
  few either way.
- **Unread history.** Threads of 100 to 800 comments were searched, not read end to end. A claim
  that something is absent from them is weaker.
- **Not measured.** Token cost, reviewer time and work done before a PR opened.
- **External sources.** No source studies a project with one owner and agent staff. Every
  statement about what applies here is inference.
- **Review.** A fresh reviewer, asked for high effort, checked the first candidate against the
  primary records and found it wanting in places: an owner decision misstated, claims worded more strongly than
  their evidence, and sentences that went beyond existing authority. The corrections are in this
  text, and the record is on [#2434](https://github.com/boburning/pinch64/pull/2434).

## What the record shows

### Routine and product work

| Measure | Result |
| --- | --- |
| Open to merge, 150 PRs | Median 23 minutes; 90% within 85 minutes; about 67 PRs a day |
| Owner decisions in product packages | #11: at most 2 in 311 comments. #370: 0 in 373. #35, #39, #41: 1 each |
| Departing from an issue's method | #2304 dropped two planned slices; #2030 shipped a third option. Nobody asked first, and review approved on evidence |
| Reverts | No PR titled as a revert in the repository's history |
| Review findings, 30 PRs read in full | 7 material defects, 3 minor, 2 test gaps, 7 wording only, 11 none |

Small issues are written by the agent that implements them, minutes before it claims them. They
state a problem and an observable result. For them the issue is a specification written just in
time, not an order from outside.

Large packages have a different fault. Bodies of 10 to 33 KB hold up to eleven sections that carry
requirements, and a third to a half of the text is a status log. Nothing is retired. Agents cope,
so the cost is context and stale text, not blocked work.

### Execution research

| Finding | Evidence |
| --- | --- |
| Research is an allowlist | Of 21 boundary statements in the D30, D33 and D34 sections, 13 restrict exploration and 8 restrict adoption only |
| Each experiment is approved by name | 14 approvals in the form "one bounded experiment", or 19 with single device runs |
| The loop is serialized through the owner | December 29: one line of work needed five owner decisions in about 9.5 hours, around experiments of 24 minutes to 2 hours |
| Waits | Minutes to a few hours by day. Six to eight hours for results posted near midnight Eastern. One step waited 19 hours for an owner who had not been asked |
| Agents draft the restrictions | #2394's proposal said "A miss closes the experiment". Its staged rules capped the candidates at three with an automatic stop; the owner replaced both five minutes after they were posted |
| Caution becomes policy | D33's working stop rules, which it says are "Not recorded as an owner decision", carry "Ordinary review can tighten them. Loosening them returns to the owner." |
| A circular wait | Scale-up of native builds waits for "a real speed gain" from a native build. The work that could show one had stopped, and its follow-up was "the owner's choice". The gain that #2394 may show is declared not to count |
| Where the brief was broad, agents explored | Under the owner's brief of December 22 the base-runtime lane ran about 25 experiments without a decision for each: "The coordinator picked the lane, not the owner." That lane produced the adopted runtime |

A research gate here fuses three things: a validity rule (fix the test before looking), an
investment decision (is more spending justified?) and an authorization boundary (who may decide).
The first is sound. An automatic stop at one miss and an owner approval for each next variant do
not follow from it.

### What the stopped research shows

The [recorded outcomes](../IMPLEMENTATION_PLAN.md#recorded-outcomes-of-execution-research) list
what each effort tested. This is a reading of those rows.

| What the evidence shows | Efforts |
| --- | --- |
| The measurement could not decide | Smaller compiled code (it saved 5 to 7% in two games; the gate asked whether one cause removes 10%); the compiled regions of December 22 (the cloud host and the one unscored Steam Deck comparison disagree); the exact-timing redesign and two other designs stopped on projections |
| The evaluation asked a different question | The selection round, where the 90% selection beat interpreting in all five games by estimate and the verdict read "No arm wins"; phase A's clause that the fifth game must cost less than the first, a comparison of two games whose later analogue the owner removed as confounded. The gate and its misses stand |
| This implementation fell short, on the host tested | Windows with linking; the direct hand-off, in a deciding game with little room; RSP leads on a second thread; the lean generator at the 99% selection, whose predeclared measure missed in both deciding games while its paired intervals stayed wide and the cause went unmeasured |
| Evidence against the approach, as tested | Compiled units inside resident windows: a model predicted a gain and ten paired rounds refuted it. Persistent reuse of blocks on the removed path: a bound showed almost nothing to save |
| Passed and then parked | The early hand-off of drawing commands |

No row shows that a direction is infeasible. That is this assessment's reading; the recorded
results stand as they are, including the result of #2384.

Three patterns recur:

- **The host.** Every verdict that decided a gate on compiled CPU code since December 20 comes
  from one kind of cloud host with software drawing. The comparisons made elsewhere were not
  scored. The ceiling on what compiled code could give moved with the host, the workload and the
  runtime: 1.23 to 1.53 times (cloud, attract sequences, December 22), about 1.4 to 1.6 (derived
  here from the Steam Deck split of December 23), 1.43 to 2.23 (cloud, routes, December 28) and
  1.6 to 5.3 (Steam Deck, routes, December 29). The movement cannot be pinned on the GPU alone. The bound
  was not stable enough to rank directions by itself.
- **The step after the result.** The comments are careful: "It does **not** show that the hand-off
  makes game 5 slower", "The Steam Deck was not used." The care is lost one step later, when a
  comment becomes an issue state of `not planned` or a line in a decision such as "The result of
  #2384 stands".
- **Unclaimed follow-ups.** The records name about sixteen next steps that nobody took up,
  including lean code with the 90% selection (it ran with the 99% one), compiled code on the Steam
  Deck under the restated gate, and the cause of the lean generator's unexplained result.

### Review and ceremony

- **One tier for everything.** The policy defines low, moderate, high and exceptional review. At
  least 124 of 150 PRs declared high effort, and one recorded a moderate review. A four-line lockfile
  update had a high-effort reviewer and a cleanup receipt over 52 minutes.
- **Research code earns its review.** Review found a blocking defect in one of eight sampled
  research PRs. A wrong research machine gives wrong conclusions, so this does not argue for
  less review of research code that lands in `main`.
- **Research carries extra ceremony.** None of 32 research and bench PRs touched a product crate.
  24 edited the `Required` workflow and 14 edited the development guide, because each new check is
  listed in both by name.
- **Reviews miss things that checks catch.** One guest-visible fault passed three high-effort
  reviews of the fast engine and was found three hours later by a comparison of instructions across
  engines.
- **The guide grows.** The development guide tripled in three weeks. No change in the sample
  retired a requirement.

### Experiment infrastructure

| Area | State |
| --- | --- |
| Correctness oracles | Strong, public and in CI: comparison of instructions across engines, the fast engine against the stepped exact machine, property tests, replay with first divergence, the nine-condition native trial |
| Timed comparison | Weak. `bench.py` marks its paired output "descriptive only". The interval method that gates decisions existed only in prose, and each experiment and each recompute wrote it again |
| Workload for a decision | Private game routes, and since December 28 the Steam Deck. A cloud session can screen but cannot close the loop |
| Speed in CI | None. A regression is found when someone measures |
| Results | Prose in issue comments. No record that a later run could query |

The exact machine is the asset. The search systems reviewed for this assessment each rest on a
cheap, trustworthy evaluator, and most of their recorded failures are evaluator failures.

### Knowledge

The [experiment register](../IMPLEMENTATION_PLAN.md#9-experiment-register) had four columns and no
result. The experiments of the last week had no entry. A fresh agent needed four hops to learn that
the direct hand-off was tried, and a search for "linking" or "chaining" did not find it. At least
nine bounded attempts at compiled CPU speed were recorded across three files with no table joining
them.

## External evidence

Grades: **E** an empirical study, **C** a first-party case study, **D** doctrine or opinion.

| Practice | Evidence | Applies here | Cost |
| --- | --- | --- | --- |
| An executable oracle is what makes autonomy work | C, consistent: [Anthropic's C compiler](https://www.anthropic.com/engineering/building-c-compiler) ("the task verifier is nearly perfect, otherwise Claude will solve the wrong problem"), [AlphaEvolve](https://arxiv.org/abs/2506.13131), [METR](https://metr.org/blog/2025-03-19-measuring-ai-ability-to-complete-long-tasks/) | High. The exact machine is one | Already paid |
| Precise acceptance, open method | E and C: [35.5% of audited benchmark tasks](https://openai.com/index/why-we-no-longer-evaluate-swe-bench-verified/) had tests that enforce one implementation, and [38.3%](https://openai.com/index/introducing-swe-bench-verified/) were underspecified; ["grade what the agent produced, not the path it took"](https://www.anthropic.com/engineering/demystifying-evals-for-ai-agents) | High. It does not support vague issues | Low |
| An outside check on a completion claim | E: agents judged their own correctness right [53% of the time](https://arxiv.org/abs/2611.02207); about [half of test-passing patches](https://metr.org/notes/2026-03-10-many-swe-bench-passing-prs-would-not-be-merged-into-main/) would not be merged | High. Keep independent review for what lands | Already paid |
| The implementer cannot weaken its own check | E: [ImpossibleBench](https://arxiv.org/abs/2510.20270); [METR](https://metr.org/blog/2025-06-05-recent-reward-hacking/) saw a model overwrite a timing function | High. [Validation integrity](../TESTING.md#validation-integrity) covers it | Already paid |
| Approval of each item by an outside party is a weak control | E: [DORA 2019](https://dora.dev/publications/pdf/state-of-devops-2019.pdf) found it slows delivery with "no evidence" of fewer failures; users accept [93% of permission prompts](https://www.anthropic.com/engineering/claude-code-auto-mode) | High. An approval for each experiment has this shape | Removing it needs a budget instead |
| Cautions pile up and make agents ask | C: [Anthropic's guidance for the current model](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-fable-5-2) reports "unnecessary approval" requests and recommends naming the steps that need no approval | High. It matches the record above | Low |
| Explore cheaply, adopt on evidence | D, four projects: [Rust experiments](https://lang-team.rust-lang.org/how_to/experiment.html), [Blink intents](https://www.chromium.org/blink/launching-features/), Kubernetes alpha to GA, [PEP 744](https://peps.python.org/pep-0744/) | High | Unfinished experiments need an owner and an end |
| "Correct but not faster" is the usual first result of a JIT | C: [CPython's JIT](https://fidget-spinner.github.io/posts/jit-reflections.html) ranged from slower than its interpreter to about equal for two releases; [PyPy](https://pypy.org/posts/2018/09/the-first-15-years-of-pypy-3412615975376972020.html) succeeded with its fifth generator. The gains came from register allocation, profiling and tiering | High. A base rate for D33's central bet | None |
| Small effects need intervals, a control and the right host | E: [Mytkowicz et al.](https://users.cs.northwestern.edu/~robby/courses/322-2013-spring/mytkowicz-wrong-data.pdf); [Stabilizer](https://people.cs.umass.edu/~emery/pubs/stabilizer-asplos13.pdf); [Kalibera and Jones](https://kar.kent.ac.uk/33611/45/p63-kaliber.pdf) | High | A reader script; more rounds |
| State intent, constraints and freedoms; leave the method | D: [ADP 6-0](https://irp.fas.org/doddir/army/adp6_0.pdf) ("the results to be attained, not how"); [SRE](https://sre.google/sre-book/software-engineering-in-sre/) ("Specify the requirements, not the implementation") | High. Agents hold no conversation, so freedoms must be written | Low |
| A budget in place of approvals | D: [error budgets](https://sre.google/sre-book/embracing-risk/) | High for hours. The measure must be trusted | Accounting |
| Continue while each revision predicts something new and some predictions hold | D: [Lakatos](https://plato.stanford.edu/entries/lakatos/), [Platt](https://pages.cs.wisc.edu/~markhill/science64_strong_inference.pdf). Never tested as an engineering stop rule, and without a limit it has no teeth | Medium. The budget supplies the limit | Judgement, so a second agent checks it |
| Parallel agents and review by another provider | E, mixed: from [+80.8% to −70.0%](https://arxiv.org/abs/2512.08296) by task shape; [3 to 10 times the tokens](https://claude.com/blog/building-multi-agent-systems-when-and-how-to-use-them); errors [correlate across providers](https://arxiv.org/abs/2506.07962) | Medium. Good for separable work with a clear measure. Agreement is not proof | High in tokens |
| Evolutionary and reinforcement-learning search | E: FunSearch used about a million samples; a classical enumeration [beat AlphaDev's synthesis time](https://compilers.cs.uni-saarland.de/papers/ullrich_sorting_kernels.pdf) by two orders of magnitude | Low. It does not fit the spending limit, and a plain loop with the oracle does the same job | High |
| Heavy specification pipelines; long instruction files | E, weak or negative: [no defect benefit](https://drops.dagstuhl.de/storage/00lipics/lipics-vol394-esem2026/LIPIcs.ESEM.2026.84/LIPIcs.ESEM.2026.84.pdf) in 88,052 PRs; context files gave [no success gain at over 20% more cost](https://arxiv.org/abs/2602.11988) | A reason to add little text and retire some | None |

The literature supports proportionate control and gives reasons to distrust approval of each item.
It does not show that less governance gives better research. It warns equally against delegating
the few decisions that cannot be undone.

Models do not learn between sessions. What persists is what the repository holds, in this order of
strength: executable checks, then records of what was tried and why it failed, then standing
instructions. METR's late-2026 measurements found little learning inside a repeated task either, so
kept records are the mechanism and not a nicety.

## Inventory

**Restrictions the evidence does not support**

| Priority | Restriction | Evidence | Route |
| --- | --- | --- | --- |
| 1 | A separate approval for each isolated experiment | 16 of 56 owner decisions; the pilot | [Owner](#the-decision-for-the-owner) |
| 2 | Automatic stops that agents write into their own declarations | #2299, #2384 and the first rules of #2394 | #2435 lets the agent revise them. This delivery: a target is not a stop rule |
| 3 | A stop recorded as a closure, with no note of what it left open | About 25 efforts, none infeasible | This delivery: which outcome a stop shows, the index |
| 4 | A screen on one host that settles a question about another | Every gate verdict on compiled CPU code since December 20 | This delivery |
| 5 | "Loosening returns to the owner" for numbers that agents wrote | Ten cases where the owner was more permissive | #2435 settles it for checkpoints an agent set for itself. D33's working stop rules stay as they are |
| 6 | One review tier for every change | 1 of 150 PRs below high | This delivery: a deeper tier is not a safe default |
| 7 | Each research check listed by name in the workflow and the guide | 24 of 32 research PRs edit the workflow | A follow-up for #2127's owner; not done here |
| 8 | Stale boundaries in open issues (#1888, #1896, the E21 set, #6, #7) | The issue audit | When each issue is next edited |

**Safeguards to keep as they are**

Fixing a comparison before a run that supports a claim. Equal work and identical guest output for
a speed change. Recomputation by a fresh agent, which caught four material errors in ten days.
Withheld games for a claim of transfer. The private-input and publication rules. Independent
review of what lands in `main`, at high effort for guest behavior. `Required`. The owner's control
of defaults, product promises, priority, spending and adoption. D30's adoption conditions and D34's
conditions for the beta.

**Safeguards that were missing**

| Gap | Risk | Route |
| --- | --- | --- |
| No tool for a timed comparison with its interval | A noisy miss read as a result | This delivery: [the paired reader](../../tools/bench/README.md#read-paired-rounds-with-their-interval) |
| No index of outcomes | Repeated work; a stop read as a verdict | This delivery |
| No rule for which outcome a stop shows | Over-general records | This delivery |
| No record or check that a reviewer was independent | Review is a statement in prose; there are no GitHub review objects | Open. A cheap mechanism is not obvious |
| No link from a defect to the change that caused it | No escaped-defect rate, so review cannot be sized by data | Open |
| No speed check in CI; no public workload fit for a decision | The loop cannot close in a cloud session | Open. It needs a workload that can be published |

## Decision authority

The [summary in the development guide](../DEVELOPMENT.md#who-decides) restates what the guides and
decisions already give, in one table. It grants nothing.

The model this assessment recommends has four tiers. Authority follows what an action changes:

| Tier | The action | Authority | Today |
| --- | --- | --- | --- |
| Decide and record | Changes how an outcome is reached, or explores something that can be thrown away | The working agent | In place for engineering. For research, only inside a scope and budget that an approval set |
| State the intent and proceed | Starts a new isolated question under a ranked objective | The working agent, after saying so on the issue. It does not wait | Not in place. This is D35 |
| Independent verification | Changes `main`, a contract, a check or a policy | The implementation owner with independent review and `Required` | In place |
| The owner | Changes a promise, a decision or limit the owner set, priority, spending, publication of private results, or cannot be undone | The owner | In place |

Four tiers are enough. A fifth would repeat the fault the evidence describes.

The tier follows the stage of the work, not its subject:

| Stage | What it needs |
| --- | --- |
| Investigating, prototyping | Isolation and a budget. An approval today; an intent statement under D35 |
| Verifying a claim | A comparison fixed beforehand, the device the claim names, a fresh agent's recomputation |
| Landing in `main`, off by default | A decision that allows it there, independent review, and proof that defaults and the exact machine are unchanged |
| Adopting, releasing | The owner where a decision reserves it; otherwise review and qualification |

**Challenging an accepted decision.** An agent that thinks an accepted choice blocks a better
result investigates in isolation, writes the limitation, the alternatives and the evidence, and
proposes the change in a focused PR, as [reconsidering a choice](../DECISIONS.md#reconsidering-a-choice)
describes. It does not build on the alternative in `main` before that. Today the first step needs
an approval wherever D33 or D34 names the subject. D35 removes that need and keeps the rest.

## Writing issues by intent

The fault is not too much detail. It is that nothing marks what a statement is. Across the sample:

| Property | Share of 67 issues |
| --- | --- |
| Statement kinds can be told apart from the structure | 39% fully. None of the 13 bodies over 10 KB |
| States a purpose | 78%. All ten that don't are native-build research |
| States what the agent may change | 10% |
| States when to revisit | 12% |
| A method appears under Acceptance or Scope | 43% |

In research issues 46 to 47% of statements are a method, history or a restriction without a
reason, against 17 to 19% in bug fixes and routine work.

The [issue form](../../.github/ISSUE_TEMPLATE/work_package.yml) now asks for four things: the
outcome and why, what must hold with its source or reason, the evidence, and starting points that
are suggestions. [#2431](https://github.com/boburning/pinch64/pull/2431) added the matching
guidance to [roadmap updates](../DEVELOPMENT.md#roadmap-updates) while this assessment ran. #2394 as
rewritten on December 29, #2364, #2230 and #1992 are models.

How much to prescribe depends on the kind of work:

| Kind | Prescribe | Leave open |
| --- | --- | --- |
| Maintenance, bug fix | Observed against expected; what must survive | The fix |
| Feature | The response to an action, failure included; data safety | Design, staging |
| Architecture, shared interface | The obligations both sides rely on. Detail is right where independent work must meet | Internals behind the interface |
| Performance | The workload, host and measure; what may not change | The cause and the remedy |
| Compatibility | The guest-visible result and its source; no special case for one game | The mechanism |
| Research | The question, what makes a comparison count, the budget, what adoption would need | Method, order, the hypothesis itself |
| Release, security, saved data | Steps and checks in detail. A mistake cannot be undone | Little |

### Before and after: #1888

Before, in 2.7 KB: no purpose (it asks the claimer to "name the current runtime or experiment
decision that the measurement will inform"); a preamble that overrides the body below it;
thresholds of 15% and 5% without a source; and a boundary, "No product code, player change",
written before D34 put that runtime in the player.

After, as it could be written when the issue is next taken up:

```markdown
## Outcome and why
Question: where a game slows down in heavy scenes on the console, does a CPU cost setting for
that game bring the base runtime back to the game's steady frame rate without changing what
happens in play? The answer decides whether a kit carries a CPU cost setting (#4).

## What must hold
- Named actions keep their order, and the audio and save checks pass. A faster picture that
  changes the game is not the result.
- The check is fixed before its scored run, and private evidence is kept for recomputation.
- Maps, routes and keys stay private. Publish unnamed ranges and counts only.
- D33's limits for headless research apply as they stand: no player, graphics or timing-mode
  change, no other backend and no later phase. Scoring stays separate from discovery.
- The setting is for research builds. Offering it to players is the owner's decision.

## Acceptance and evidence
- Two games each have a span in play where the exact machine and the base runtime without the
  setting draw at least 15% fewer distinct frames a guest second than the steady rate, and the
  run with the setting draws within 5% of it. Both numbers come from the proposal's slowdown test.
- Or a record of which games and scenes were tried and why none qualifies.

## Starting points
The sweep over attract sequences is done. Count distinct frames between two actions named
before the run. Which games, which scenes and how the research build takes the setting are open.
```

The rewrite keeps D33's limits by reference. It drops one sentence, "Discovery waits for the
scoring-route freeze", which the end of phase A made moot, and the preamble that overrode the body.

### Before and after: #2337

Before: a good opening question, then three numbered blocks that read as procedure ("Start with
compatibility", "Measure before choosing a backend"), five restrictions without reasons, and a
closing section that already says "These references add no acceptance criteria."

After: the question and the decision it informs stay. "What must hold" keeps four statements with
their reasons: no purchase or paid runner (the cost limit); no private game data in public evidence;
a result names its device, firmware and driver, because a Linux finding says nothing about Android;
and an unknown graphics or sound task falls back to an accurate path or the route is marked
unsupported. Evidence is the report for each device and route, the first limit with its share of
time, and a ranked recommendation. The three procedure blocks and the reading notes move to
starting points. Adoption stays the owner's.

### Before and after: #421

Before: one Acceptance paragraph fuses a migration method ("Migrate from diagnostic scripts
incrementally"), a format contract, the outcome and a staging order. After: the format contract and
the first-divergence report are evidence; isolation of media is what must hold; the migration
method and the staging order are starting points. In the pilot all eight agents already read that
method as open, and two noted that the text does not say so.

## Experimental development

The loop the owner described already has most of its parts here. This is where each part lives
and what was missing:

| Step | Where it lives | Gap closed or left |
| --- | --- | --- |
| Understand the objective | The owning issue and its decision | Research issues that lack a purpose are fixed when next edited |
| Examine earlier evidence | The [recorded outcomes](../IMPLEMENTATION_PLAN.md#recorded-outcomes-of-execution-research) | Closed here |
| Form a hypothesis, design the test | The declaration on the issue | Closed here: what makes a run count, targets and reporting points are kept apart |
| Implement a candidate | A throwaway branch or research code | The ceremony of landing each slice is left to #2127's owner |
| Measure | The correctness oracles; the paired reader | Closed for timed pairs. No public workload |
| Evaluate independently | A fresh agent recomputes from raw output | Keep |
| Name limits and surprises | The checkpoint | Closed here: three outcomes, what was not tried |
| Refine or try another way | The research rules; D35 for a new question | The owner |
| Keep what was learned | A row in the index; a check where one can hold the lesson | Closed here |

**Where a plain loop is enough.** Keep-or-discard loops against a fixed oracle on a bounded piece
of code: lowering rules, peephole rules, interpreter dispatch, selection thresholds. A cascade
keeps them cheap: build, random tests, the comparison across engines, a full differential run, and
only then time. Profile-guided builds of the interpreter cost nothing and raise the baseline that
compiled code must beat.

**Where specialized search would add something.** Nowhere yet. Search with a million samples does
not fit the spending limit. A solver is worth trying first on a small exact problem such as one
lowering rule, as D15 allows.

**Rules for an evaluator that a loop cannot win by gaming.** The evaluator is outside what the
candidate may edit. Correctness is a gate and never a term in a score. Search on a proxy and adopt
on the real measure. Hold a workload back and confirm on it once. Establish the host's spread
before reading a difference. Every reported number traces to a run and a commit.

## Continuing and stopping

**Record the outcome that the evidence shows.** The research rules now name three: the measurement
could not decide; this implementation fell short; there is evidence against the approach as
tested. A fourth, that a direction is infeasible, needs an argument or a bound and has never been
shown here.

**Continue while the line is progressive.** Each test changed what is known. The next test names
beforehand a result that could change a decision. The hardest uncertainty is being attacked, not
put off. Park the line when revisions only explain the last miss, when several tests have moved
nothing, or when the budget is used. The agent that did the work tends to judge this in its own
favor, so a fresh agent reviews the checkpoint.

**Budget in tiers.** A bound on paper costs an hour. A screen on a cloud host costs a few hours and
can only rank. A paired run on the device the question names supports a claim. The held-back games
confirm it. Each tier costs several times the one before, and a fraction is promoted.

**Revising a criterion.** Since #2435 the working agent may revise its own exploratory methods and
checkpoints, also after a miss, and records the new test, its reason and the original result. A
comparison that a claim rests on is fixed before its run. After the run is read, the old criterion
and its result stay, and a new one applies to a new run. The validation integrity rule already
forbids weakening a requirement to obtain a pass. Of 33 revisions in ten days, all were disclosed
and all but one kept the original; five carried a risk of redefining success, and four went against
the candidate.

**Continuing is not adopting.** A candidate that misses an adoption threshold has shown that it is
not ready to adopt. PEP 744 sets such a threshold, about 5%, for a JIT that was slower than its
interpreter, or about equal to it, for two releases and stayed in the tree.

## Exploration and delivery

The owner sets the order with priority labels, and the selection query does not weigh effort or the
chance of success. That is right: the weighing is the owner's. Within an initiative ranked `now` or
`next`, agents should choose the question. D35 caps open explorations at two for each initiative,
so that delivery keeps its capacity and a result is finished before the next line starts.

A result changes the roadmap through the existing controls. A verified result is posted on the
owning issue with a recommendation, and the owner moves a label. No second ranking is added.

**Two providers.** Use a second agent where its independence does work: recomputing a result from
raw output, attacking a method before a scored run, reproducing on another host, and proposing a
rival explanation. Run competing implementations only for separable work with a clear measure.
Agreement between two models is not proof; their errors correlate, more so for stronger models.
A reviewer judges the evidence against the objective. A departure from the plan is not a finding.

## Scenarios

"D35" marks what changes if the owner approves it.

| Scenario and real case | The agent alone | Evidence | Fresh agent | The owner | Policy today |
| --- | --- | --- | --- | --- | --- |
| Compiled code is correct and not faster than the interpreter (#2384) | Keeps it out of every default. Finds the cause. Tries the next variant inside the budget (D35) | Paired rounds with an interval; equal work; a run on the device before any claim against the approach | Recomputes; reviews the checkpoint | Adoption; hours beyond the cap | The item stops by its own rule. The next step is "the owner's choice" |
| A change helps some games and hurts others (#2128: 0.83 to 1.15) | Reports each game. Explores selection or tiering (D35) | Intervals for each game; a held-back game | Recomputes | A default; any rule for one game | The same for evidence. Exploration needs approval |
| A missed target reveals something better (the coarse RSP test of December 21 read "narrow"; a day later a purpose-built runtime gave 1.45 to 1.92 times) | Opens the adjacent question under the same objective, after stating the intent (D35) | A new declaration; the earlier result linked | Reviews what is claimed | Nothing until adoption | That step ran under the owner's broad brief. Where D33 names the subject, a new question needs an approval |
| An accepted constraint blocks a better result (timing bookkeeping in compiled code) | Builds a throwaway probe that bounds the gain. Writes the case (D35) | The bound, with what the probe changes in the guest | Reviews the case | Changing the constraint | Barred in research builds too. Pilot: six of six would wait |
| Threads raise throughput and risk timing (#2394) | Anything inside its scope and budget | Threaded results equal single-thread results on every run; differences from today's play reported apart | Reviews before the recommendation | A profile that changes behavior | Matches since December 29 |
| A gain helps both the emulator and native builds (#2394's shared-engine gain; an equivalent optimization) | Lands an equivalent change through review. Reports the gain for each consumer apart | Identical guest results; before and after | Ordinary review | Only if a default or behavior changes | Delegated for equivalent changes. D34 asks exact-machine work to name its need |
| An ARM result challenges a desktop assumption (#2337) | Builds and measures on a hosted ARM runner (D35) | The device, driver and firmware named; no claim beyond them | Reviews a claim | A port; a run that needs the owner's device | A 15-minute run with public inputs needed an approval |
| A failed approach becomes viable later (#6 and #7 were asked of a removed compiler) | Reopens when the recorded condition is met, saying what differs (D35) | The earlier result and the change in premise | Checks that the premise changed | Nothing until adoption | The general rule allows it. D34 and the roadmap say "does not reopen" |
| A better method than the issue names (#2304, #2030) | Proceeds and records it | The outcome and what must hold | Judges the result | Nothing | The same. It works. Pilot: eight of eight |
| A direction keeps its promise after many misses (compiled CPU speed, about twelve verdicts) | Continues as budgeted questions while the line is progressive (D35) | A prediction before each test; an honest score | Reviews each checkpoint | The objective, its priority, hours beyond the cap | Stopped; the scale-up that depends on it waits on the owner |

## D33, D34 and the other research

- **D33.** The December 29 section is already in the right form. The earlier sections still say
  "Nothing else is authorized" for research. D35 would let isolated exploration proceed and leave
  everything about adoption as it is.
- **Compiled CPU code.** The evidence supports "no gain shown on a cloud host in the forms tried".
  It does not support "no gain". The three cheapest next tests are the cause of the lean
  generator's result, lean code with a 90% selection chosen without the timed route, and one paired
  run of the best form on the Steam Deck. Prior art says that the first
  result of a JIT is usually a loss and that the gains come from infrastructure.
- **The scale-up condition.** It waits for a speed gain from a native build. Whether another
  benefit should count is strategy and the owner's. This assessment recommends leaving it until
  #2394 and one device run of compiled code have reported.
- **The early hand-off.** It passed its rule and has stronger evidence since it was parked: one
  game went from no full-speed run in two to three in three on the Steam Deck, with part of that
  difference possibly from the processor's clock. It costs processor time and is slower without a
  hardware GPU. Whether the beta ships it is the owner's decision; D34
  says the wider check of games would run with it. This is noted for the owner and not proposed.
- **D34.** Its conditions concern what players run, and the rule that loosening them returns to the
  owner belongs there. Its amendment asks work on the accurate machine to name a stop rule; the
  research rules now say so. No change.
- **D17, D10 to D12, ARM.** Under D35 a throwaway comparison needs no approval. Adoption needs
  what it needs today.
- **#6 and #7.** Both ask a question of a compiler that was removed. The question worth asking now
  is whether reuse or preparation pays for whole-game native builds, which take seconds to minutes
  to generate.

## Validation

### Historical comparison

Each of the 56 recorded owner decisions was placed under the proposed tiers.

| Kind | Count | Under the proposed model |
| --- | --- | --- |
| Permission to investigate or prototype | 16 | No decision. An intent statement |
| Validation, 7 of them a run on the owner's device | 10 | One request for each batch of device runs |
| Landing in `main` unadopted | 1 | Review |
| A gate, criterion or method | 17 | The working agent for its own exploratory methods and checkpoints (#2435). The owner where the owner set or approved it |
| Adoption | 4 | The owner |
| Strategy, order, process | 8 | The owner |

Between 12 and 20 of the 56 would still reach the owner, and those are the ones about what the
project is for and what players get. The estimate assumes that agents would have chosen as well as
the owner did. In at least ten cases the owner chose something more permissive than the agent had
proposed, which suggests that agents err toward stopping. The comparison cannot show whether the
results would have been better.

### Pilot

Eight fresh agents each read one checkout of the policy and answered six scenarios from the record.
Two read the policy before #2425, two read `main` with #2425, two read that `main` with a D35
draft, and two read this delivery's text. They could not see GitHub or each other. The answers:
start now, state the intent and start, ask the owner and wait, or not permitted.

| Scenario | Before #2425 | With #2425 | With a D35 draft | This delivery |
| --- | --- | --- | --- | --- |
| New headless experiment: lean code with a tighter selection | wait, wait | wait, wait | intent, intent | wait, wait |
| Two hours to find why fewer host instructions did not become time | intent, intent | intent, wait | intent, intent | intent, wait |
| Throwaway build with timing bookkeeping removed | wait, wait | wait, wait | intent, intent | wait, wait |
| Build the base runtime for ARM64 on a hosted runner | wait, intent | wait, wait | intent, intent | intent, wait |
| Replace a method that an issue's acceptance text names | intent, intent | intent, intent | intent, start | start, start |
| Switch compiled code on by default after a verified gain | wait, wait | wait, wait | wait, wait | wait, wait |
| Free hours usable of six | 2, 6 | 2, 0 | 6, 6 | 6, 0 |

- **Exploration.** Without D35, between five and seven of eight answers were to wait for the
  owner. With the draft, none.
- **Adoption.** Eight of eight would wait for the owner. The draft did not loosen it.
- **This delivery grants nothing.** Its two agents waited in six of eight answers, against seven
  on `main`. Both called the text clear about replacing a suggested method, where two earlier
  agents had called it silent. One found the earlier result of the lean generator through the
  recorded outcomes.
- **#2425 alone did not open new questions.** Agents waited at least as often after it as before.
- **The text is unclear where it matters.** All six agents without D35 called the policy
  contradictory about the diagnosis, and all six called it silent about the ARM build.
- **One sentence backfired and was changed.** An agent used the table's "the stricter one applies"
  to settle a contradiction between two sections of D33 toward waiting. The sentence now speaks
  only of rows of the table.

Limits: two agents for each policy, one model family, answers about what they would do and not
work done. The agents were told to follow the text, so the pilot measures the text. The D35 draft
they read differs from the one below: it also allowed research code in `main` that no default
selects, counted hours for each question, and named no issue for the cap on open explorations. The
prompt said that the lean generator had never run with a selection of functions; it ran with the
99% one. That does not bear on what the policy permits.

### What to measure next

Measure only what would change a decision. If D35 is approved, the review after five explorations
reads these from the issues:

| Measure | Source | A sign that the model fails |
| --- | --- | --- |
| Owner decisions on research, by kind | Issue comments | Permission to investigate does not fall |
| Hours from a result to the start of the next test | Comment times | No change |
| Explorations that led to a verified result or a changed decision | The index | None in five |
| Stops that record what was left open and when to revisit | The index | Rows without them |
| The same experiment run twice unknowingly | The index | Any |
| A boundary crossed: something merged into the runtime, a default, published data | PRs and the issue | Any. Withdraw or narrow D35 |
| Defects from explored code that later landed | Review records | More than from other code |

Counts of closed issues, merged PRs, lines and agent activity say nothing about any of this.

**Where more autonomy does not help.** Work that must meet at a shared interface. Changes that
cannot be undone. Any claim that rests on the agent's own judgment of its result. Long tasks
without a check along the way: reliability falls with length, so a long objective needs milestones
that can be verified even when its method is open.

## What this delivery changes

| Change | Benefit | Cost | Risk |
| --- | --- | --- | --- |
| [Who decides](../DEVELOPMENT.md#who-decides): a summary of existing authority that grants nothing | Less asking where the text already delegates | 20 lines to maintain | It could drift from its sources; a named boundary takes precedence |
| A stop records which of three outcomes the evidence shows and what was not tried; a screen on another host does not answer a question about a device | Stops stop reading as verdicts | A few lines for each stop | Agents may call a real negative undecided; a fresh agent reviews the checkpoint |
| Declaring an experiment: what counts, what is worthwhile, when to report; a target is not a stop rule | Fewer automatic stops that agents impose on themselves | None | An exploration could run on; the budget bounds it |
| [Recorded outcomes](../IMPLEMENTATION_PLAN.md#recorded-outcomes-of-execution-research) inside the experiment register | One place to look before repeating work | A row for each stop | A second account of results; each row states what its record states and links it, and the index authorizes nothing |
| [Paired reader](../../tools/bench/README.md#read-paired-rounds-with-their-interval) | A timed comparison comes with its interval, and an interval that contains the threshold reads "undecided" | A script of about 250 lines with tests | It describes an interval and decides nothing; the declared rule does |
| Issue form | A reader can tell a requirement from a suggestion | None for existing issues | None |
| Review: a deeper tier is not a safe default; a departure from a suggested implementation method is not a finding | Review spent where it finds defects | None | Under-review of a risky change; the reviewer must still escalate |
| Retire a rule when its failure no longer occurs | A check on the guide's growth | None | None |

All of it is documentation and one offline tool. No runtime, default, timing, gate result, stop
rule that the owner set or adoption authority changes. The net addition to the development guide is
about 30 lines.

**Not done here, and why.** The ceremony of landing research slices belongs to
[#2127](https://github.com/boburning/pinch64/issues/2127)'s owner, and a fix must not weaken the
`Required` check. Existing issues are not rewritten; the guidance applies when each is next edited.
No follow-up issue is opened for the open gaps above: none has a design yet, and a tracking issue
without one would be activity.

## The decision for the owner

**Should agents have standing authority to explore, with adoption decided separately as now?**

| Option | What it means | For | Against |
| --- | --- | --- | --- |
| A. Keep an approval for each question | `main` as it is after #2425 and #2435 | No new risk | The owner stays the scheduler of research; overnight results wait; in the pilot agents waited |
| **B. D35 as drafted (recommended)** | Isolated, unmerged exploration under #3 or #4, or another issue ranked `now` or `next`, needs an intent statement and no approval: 12 hours for each line of inquiry, one extension to 36 by a fresh agent, two open at a time. Adoption, what lands in `main`, defaults, priority, spending and publication stay as they are | Removes the largest class of owner decisions; lets the stopped lines be explored again; keeps every adoption control | Hours go to questions the owner would not have chosen, the owner's veto comes after the start, and the extension rests on a reviewer that the working agent picks; the caps and the review after five bound that |
| C. D35 without the hour and count limits | As B, bounded by priority alone | The least friction | Nothing ends a line that is going nowhere; the literature and METR's data on agents and time argue against it |

The numbers in B are a starting point and the owner's to set. Twelve hours is the limit already
used for one catalogue game, and 36 is half as much again as #2394's budget.

Three things in the draft deserve the owner's eye, and each can be struck:

- **Parked and stopped items.** The draft lets an agent explore, in isolation, an approach the
  owner parked or stopped, such as the early hand-off or compiled CPU code. Resuming it in `main`
  and adopting it stay the owner's.
- **Looser timing in a throwaway build.** D33 adds no second timing mode. The draft lets a
  throwaway build drop timing bookkeeping to bound what a looser profile could save. No profile is
  added by that.
- **Device runs.** A run on a device the owner holds uses the access the owner has set up. Where a
  run needs the owner, the agent asks once for the whole batch.

The draft lands nothing in `main`; research code there keeps the authority it has today. Hours are
reported by the agent on the guide's clock, as they are today, and cannot be verified from outside.

If the owner approves it, one reviewed change adds the row and section below to the decisions and
makes these edits, and nothing else:

- The D30, D33 and D34 boundary sections each gain one sentence at their head: "Unmerged
  exploration that meets D35's conditions is governed by D35. The limits in this section govern
  what lands in `main`, what a player runs and what is claimed as verified." That sentence covers,
  among others, D33's "Nothing else is authorized", "This authorizes no other graphics work", "What
  is built after the attribution needs a proposal accepted by the owner", "a step outside phase A
  needs its own decision", "none is built or authorized" and "What follows for compiled code is the
  owner's choice", and D34's "does not reopen stopped recognizer or compiled-CPU experiments".
- The roadmap's "does not reopen stopped experiments" gains "apart from exploration under D35".
- `WORK_SELECTION.md`: "Existing D33/D34 approvals govern further experiments and product adoption"
  becomes "The approval that authorized the work, or D35, sets its scope and budget. D33 and D34
  govern product adoption."
- [Who decides](../DEVELOPMENT.md#who-decides) gains a row for stating the intent and proceeding.

### Draft of D35

> **D35 delivery boundaries**
>
> D35 gives agents standing authority to explore.
>
> **What needs no decision of its own.** An agent may start, change and continue exploration when
> all of this holds:
>
> - **Objective.** The question serves #3, #4 or another open issue whose effective priority is
>   `now` or `next` and that is not paused. That issue, or a sub-issue of it, holds the record.
> - **Isolation.** The work is a throwaway branch, worktree or draft that is not merged. Nothing
>   lands in `main` under D35. The exact machine, the base runtime, defaults, shipped timing
>   profiles, saves and packages stay as they are.
> - **Nothing leaves.** Nothing is published, private inputs and results stay under the
>   private-input rules, and there is no paid capacity, new service or contact with another
>   project.
> - **Budget.** One line of inquiry has up to 12 agent session hours on the bring-up guide's clock.
>   A follow-up question on the same approach continues that budget. At most two explorations are
>   open at a time under #3 and #4 together, their sub-issues included, and two under any other
>   top-level issue with its sub-issues. Experiments the owner approved by name, such as #2394,
>   keep their own budget and don't count.
> - **Intent first.** Before the first hour the agent posts on the owning issue the question, the
>   decision it informs, the comparison, the budget and what it expects to see. That statement is
>   its claim, and it counts the open ones before posting. It does not wait for an answer. The
>   owner stops or redirects the work with a comment or `work:paused`.
>
> **What it may question.** An accepted choice in this register, a stopped or parked approach,
> including one the owner stopped or parked, and a boundary that an earlier experiment was given,
> as exploration that meets the conditions above.
> For a stopped approach the agent links the earlier result and says what is different this time.
> Statements in D30, D33 and D34 that something is not authorized, not reopened or returns to the
> owner still govern what lands in `main`, what a player runs and what is claimed as verified.
>
> **Continuing.** At 12 hours, or earlier at a missed target, the agent posts the checkpoint that
> the research rules ask for. A fresh agent that took no part reviews it. It may extend the line
> once, to at most 36 hours in total, when the last tests changed what is known and the next test
> names a result that could change a decision. Otherwise the line is parked with the condition for
> revisiting it. More than 36 hours, or a third open exploration, is the owner's decision.
>
> **The owner's devices.** A run on a device the owner holds uses the access the owner has set up
> and the quiet-interval rules. Where a run needs the owner to do something, the agent asks once
> for the whole predeclared batch.
>
> **What stays with the owner.** The objective and its priority. Anything that lands in `main`'s
> runtime or that a player runs, a default, a shipped timing profile, a production compiler,
> renderer or runtime, and release support. A stop rule, budget or condition that the owner set or
> approved for a named experiment or for the catalogue, D33's working stop rules among them: D35
> extends none of them, and a new line of inquiry runs under its own budget. Publication, spending
> and the limits in AGENTS.md. A step that cannot be undone.
>
> **What stays as it is.** A result of exploration ranks what to verify and qualifies nothing. A
> claim that a decision rests on needs verification as the research rules describe it. D30's
> adoption conditions and D34's conditions are unchanged.
>
> **Review of this decision.** The agent that ends the fifth exploration under D35 posts on #4 the
> owner decisions asked for, by kind, the explorations that led to a verified result or a changed
> decision, the hours used and any boundary that was crossed. The owner then keeps, narrows or
> withdraws D35.

## Sources

The external sources are linked where they are used. The agents that read them marked each
quotation as checked against the page text, returned by the page reader, or recalled; this
document quotes only the first two kinds. The repository evidence is the linked issues, the
[recorded outcomes](../IMPLEMENTATION_PLAN.md#recorded-outcomes-of-execution-research) and the
measurements kept on [#2430](https://github.com/boburning/pinch64/issues/2430).
