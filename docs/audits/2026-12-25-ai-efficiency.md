# AI usage and development efficiency audit, December 25, 2026

This is a dated investigation. It changes no policy, tool or schedule.
Repository findings refer to `f6aa5dd7` unless stated otherwise.
Recommendations below need the ordinary issue, review and owner decision.

Labels used throughout: **measured** (read from native usage records, GitHub or
a run made for this audit), **derived** (arithmetic on measured values),
**estimated** (needs an assumption we have not tested) and **vendor** or **paper**
(someone else's claim).

This repository is public, so usage appears as shares, ratios and context sizes.
Absolute totals and per-session records stay with the maintainer.

## 1. Executive assessment

**There is a meaningful efficiency problem, and it is mostly in how long agent
sessions run and what wakes them. The usual suspects are minor here.** Shared
instructions, repository discovery, skills and written updates account for
little of the measured usage. Verification is working and should not be cut.

1. **Large contexts are re-read on every step.** Cached reads are 42% of measured
   usage and cache writes another 35%. Output, reasoning included, is 23%.
   Median lead context was 207–325K tokens in six sampled sessions. Three of
   35 sessions used half of everything measured.
2. **Many automatic wakes change nothing.** In a small sample, 55 of 105
   notification turns took no action or only read and waited. Sessions differed widely.
3. **Almost all work runs on the two most expensive model tiers**, including
   lookups that a much cheaper tier answered correctly in our test.
4. **Delivery policy is growing quickly.** `DEVELOPMENT.md` doubled in 13 days.
   Its direct cost is modest. The larger concern is rules that agents must
   reconcile on every delivery.
5. **A few small tool defects cause avoidable work** in Claude cloud sessions.

The best next steps are smaller lead contexts, one wake source per delivery,
deliberate tier selection and three small fixes. None needs a new service,
dashboard, token budget or orchestrator. The ceilings in section 3 overlap, so
they cannot be added up. This audit does not claim a total saving.

## 2. Current-state baseline

### Coverage

| Runner | Usage visible | What this audit can say |
| --- | --- | --- |
| Claude cloud | Yes, native per-session totals | Measured. Most of the 35 sessions. |
| Claude local | Only sessions connected to the account's remote session list | Partly measured |
| Codex local | No | GitHub outcomes only. Usage unknown. |
| Codex cloud | No | GitHub outcomes only. Usage unknown. |

The 35 sessions ran December 7–25. Their usage is weighted by published
list prices, which fit every session total exactly. These weights compare kinds
of tokens. They are not a subscription bill, and a plan's allowance may weigh
them differently. The two earlier efficiency audits had no attributable usage.
Finding this record is new.

### Where usage goes (measured, 35 sessions)

| Component | Share | Main source |
| --- | ---: | --- |
| Cached input reads | 42% | Every request re-reads its whole context |
| Output, including reasoning | 23% | About 39% of output tokens were reasoning |
| Cache writes, 5-minute lifetime | 19% | Delegated agents |
| Cache writes, 1-hour lifetime | 16% | Lead sessions, including restarts after idle time |
| Uncached input | under 1% | |

Cached tokens are cheaper, not free. By count they are about 97% of all input.

- **Concentration.** One session used 23%, the top three 50% and the top five 62%.
- **Delivery.** Twenty of these sessions produced 254 of the 497 PRs merged
  December 18–25. Among sessions with at least five merged PRs, usage per PR
  varied sixfold. Their work differed, so this is not a productivity ranking.
- **Tiers.** More than 99% of usage was on the two frontier tiers. The dearer
  one had 29%.
- **Growth within a session.** The largest sampled context reached 784K tokens.
  Four re-entries after 1.2–6.9 idle hours each rewrote 263–323K tokens.

### Delivery and quality (measured, December 18–25)

- Median PR lead time was 22 minutes and P90 was 84 minutes.
- Main CI had 306 successes, one failure and 157 runs superseded by newer pushes.
  We found no revert commits.
- PR CI had 841 successes, 298 cancellations and 34 failures. Of the failures,
  11 were Rust formatting, 5 workflow lint and 4 workspace lint: 20 of 34 were
  checkable before pushing.
- A median PR had two commits, five files and 260 added lines.
- Merged PRs carried about 1.1 comments each, plus a 3.7K-character body. Counting
  every issue and PR comment in the repository gives 4.4 comments and 11.6K characters
  per merged PR, roughly 3K output tokens.

### Fixed context (measured)

| Item | Tokens |
| --- | ---: |
| First request of this cloud session | 93.4K |
| Headless client in an empty directory | 29.3K |
| The same client in this repository | 31.3K |
| The same, without user-level settings and plugins | 23.3K |
| The same, without built-in tools | 5.4K |
| `AGENTS.md` | about 1.1K |

So this repository adds about 2K tokens at startup. In the headless client, built-in
tools supply most of the rest and user-level additions about 8K. We infer that
the cloud session's larger start comes from its extra tools and connected services,
whose definitions are long. We did not decompose it by test.

## 3. Prioritized findings

### F1. Lead sessions carry too much history

**Priority: highest. Confidence: high on the problem, medium on the remedy.**

- **Evidence.** Reads, including those of delegated agents, are 42% of usage. Median
  lead contexts in six sampled windows were 207, 218, 225, 261, 281 and 325K tokens.
  Those windows hold under 5% of measured usage. Compaction ran 0–3 times in each window.
  An associational study of agent runs found that the number of turns explained far
  more cost variation than the size of each observation
  ([TurnCost](https://arxiv.org/abs/2610.15093), paper).
- **Gap.** [Context and effort](../DEVELOPMENT.md#context-and-effort) already says
  to compact, or start fresh when a task would mainly inherit unrelated history.
  It is being applied late.
- **Proposal.** Make a delivery boundary the normal stopping point. After the
  handoff is on the issue, start the next unrelated slice in a new session.
  Otherwise compact, especially before a wait likely to exceed an hour. We also
  suggested automatic compaction near 200K tokens. **The maintainer declined that on
  December 25, so the automatic setting stays as it is.**
- **Benefit.** Compacting 300K tokens to about 80K should repay itself after roughly
  20 requests on the cheaper frontier tier and 35–40 on the dearer one (estimated from
  list weights, with a 4–8K-token summary, not tested). Halving every context
  would save about 21% of usage in reads alone, and more after idle periods. It would
  also add compaction and rereading. Treat that as scale, not as a forecast.
- **Quality.** Less stale context and better handoffs. The risk is losing an
  unrecorded decision, so the checkpoint comes first.
- **Cost.** One or two sentences of policy. No upkeep.
- **Runners.** All four. Starting fresh or compacting by hand needs no setting.
- **Validate.** On about ten comparable deliveries, compare usage per merged PR,
  repeated file reads, review findings and rework. Revert if rework rises.

### F2. Several wake sources serve one delivery

**Priority: high. Confidence: medium. The sample is small and uneven.**

| Outcome of 105 sampled notification turns | Turns | Share of their usage |
| --- | ---: | ---: |
| Acted | 50 | 77% |
| Read or waited only | 21 | 9% |
| No tool call at all | 34 | 14% |

- **Evidence.** Subscribed PR activity caused 62 of the wakes and messages from
  other sessions 21. The share that acted ranged from 1 of 9 to 12 of 12 by session.
  Wakes without action were 11% of usage in the sampled windows. Those windows
  hold under 5% of measured usage, including 0.6% and 1.8% of the two largest sessions.
  One session supplied 44 of the 105 wakes.
- **Gap.** [Wait for CI](../DEVELOPMENT.md#wait-for-ci) already requires one wait per
  head. It does not say that a PR subscription counts as one. The Claude cloud client asks
  agents to subscribe after opening a PR.
- **Proposal.** Clarify that rule: choose one wake source per PR head. Use the waiter
  while a session is active. Use a subscription for later comments and reviews. Rely
  on it for CI only after confirming that it wakes on success as well as failure. Send another
  session a message only when it must act, and put status on the issue.
- **Benefit.** Unknown beyond the sample, where 11% was the most available. Some empty wakes are
  the price of learning that nothing failed. F1 makes every remaining wake cheaper.
- **Quality.** Failures must still wake the owner. Keep the existing rule that a
  watch reports both success and failure.
- **Cost.** Two sentences. **Runners.** The subscription is specific to Claude
  cloud. The one-watch rule applies to all four.
- **Validate.** Recount the outcomes in a later sample. No missed failure is allowed.

### F3. Tier selection is mostly inherited

**Priority: high, owner decision. Confidence: high for lookups, low for lead work.**

- **Evidence.** Of 39 observed delegations, 38 named no model, so nearly all used the
  lead's. Eighteen set high effort, all for review. In our test, every tier answered three
  repository questions correctly on the main points
  ([section 5](#5-experimental-results)). The dearer frontier tier led only 5 of
  35 sessions, and one long session made 77% of its usage. Repricing that tier's
  tokens at the other's rates lowers all measured usage by 11% (derived ceiling:
  it assumes the same tokens and the same result).
- **Proposal.** Name a cheaper tier when delegating a bounded lookup, log summary or
  mechanical collection whose answer can be checked. Use the dearer frontier tier
  as a deliberate choice for hard investigations, and return to the other tier when
  the work turns to delivery (agreed by the maintainer on December 25). It is already
  the exception. The gap is staying on it after the hard part ends. Keep frontier models and
  high effort for guest behavior, architecture, difficult debugging and review.
- **Quality.** Do not delegate a lookup small enough to run directly. TurnCost
  found that handing work to a cheaper model raised cost in half its settings.
- **Cost.** A setting per delegation. **Runners.** Both clients support per-agent
  models ([Claude](https://code.claude.com/docs/en/sub-agents),
  [Codex](https://learn.chatgpt.com/docs/agent-configuration/subagents)). Codex
  subagents inherit too, and its pricing guidance also treats model choice as a
  main lever (vendor). Cloud controls differ and need checking.
- **Validate.** Spot-check cheap-tier answers against source. Drop the route for
  any task type with a material miss.

### F4. Review agents start heavy and sometimes wait too long

**Priority: medium. Confidence: high on startup size, low on waiting.**

- **Startup.** Review was 44 of 56 sampled agents and 82% of their cache writes.
  They began at a median 63K tokens and peaked at 146K.
- **Waiting.** Their cache lasts five minutes. In the sample, 17 later requests rewrote
  more than 50K tokens each, 33% of the agents' cache writes. Fourteen followed a gap
  over five minutes, seven of those during Cargo or CI work. This looks concentrated,
  not general: 13 of 17 sessions showed none, one session had 64% of the rewritten
  tokens, and the share without it was 18%. The sample holds 7% of such writes.
- **Proposal.** Define one read-only reviewer with only read, search and shell
  tools and high effort. Give it check results from the owner. Reviewers run
  focused reproductions, not full suites or CI waits, as
  [coordination policy](../DEVELOPMENT.md#wait-for-ci) already intends.
- **Benefit.** A restricted definition started at 7.4K tokens against 22.6K for the
  general type (measured, one-word task). That is about 12% of a median review's
  input usage (estimated).
- **Quality.** Review depth is unchanged. Without edit tools the reviewer is less
  able to write by accident, although a shell still can. Confirm that the definition
  loads `AGENTS.md`.
- **Cost.** One small file per client, checked by the existing skill mirror tests
  or by hand. **Runners.** Claude agent files work locally and in cloud checkouts.
  Codex has its own agent configuration. Neither was qualified natively here.
- **Validate.** Compare findings on about five paired reviews before replacing the
  current route. Any missed material finding stops it.

### F5. The daily health check reopens one growing session

**Priority: low to medium. Confidence: high on cost, medium on value.**

- **Evidence.** The check resumes one long session, usually after its cache has
  expired. Each wake rewrote about 112–344K tokens. That is about 1% of measured usage.
  Fifteen reports opened by saying nothing needed the maintainer. The check still
  earned something: on December 21 it flagged a dependency PR's license failure,
  which led to [#1784](https://github.com/boburning/pinch64/pull/1784), and the next
  day it refreshed a stale dashboard baseline.
- **Proposal.** Keep the useful part and drop the history. Run it in a fresh session,
  less often if the maintainer agrees, from selected reads. Report only exceptions.
  Dependency failures already belong to
  [triage](../DEPENDENCIES.md#triage-and-ownership), so retire the check if that covers them. The maintainer approved a fresh session
  for each run on December 25.
- **Benefit.** A fresh session does not grow from day to day. From a 93K-token start, the
  estimated cost is roughly half of a recent run and a third of one before the last
  compaction. A first test began at 39K tokens but had no repository access, so it
  completed only the upstream check. The switch waits for the repository to be attached.
- **Quality.** A fresh session cannot read the project thread's private files, so it reports
  a stale dashboard instead of refreshing it and does not merge or close anything. **Cost.** One schedule change.
- **Runners.** A Claude cloud schedule only.
- **Validate.** Over a month, no failure or stale claim found late because of the change.

### F6. Small tool and pre-push gaps

**Priority: medium, quick. Confidence: high.**

| Gap | Evidence | Fix |
| --- | --- | --- |
| [`ci_metrics.py`](../../tools/ci/ci_metrics.py) cannot run in Claude cloud | It calls `gh pr list`, which needs GraphQL. That access is refused there. | Use the REST search and PR reads. A prototype completed a two-hour window with 10 merges and 81 reads. One test fixture still needs the new response shape. |
| [`project_work.py context`](../../tools/ci/project_work.py) returns the whole parent issue | For #1893, 30.4K of 64.3K bytes were the parent record, including its 16.5K body | Select the five fields already used for related issues. Output fell to 32.3K bytes with its tests passing. |
| The same command stops on issues with over 20 comment links | It stopped for #11, #41 and #1264, as documented | Trim old links from those issue bodies, or start successor issues. Keep the guard. |
| Formatting and lint reach CI | 20 of 34 failed PR runs | Run `cargo fmt --all -- --check` before every Rust push, and the affected lint for the files changed |

- **Benefit.** Less reconstruction and fewer failed runs. Each avoided failure also
  avoids a wake, a push and a CI run. The size of the saving was not measured.
- **Quality.** The parent link remains, so a reader can still open it when its contract
  matters. The metrics fix must keep the current refusal on incomplete results.
- **Cost and runners.** Small deterministic changes with no upkeep beyond their tests.
  They help every runner with the GitHub CLI.
- **Validate.** Existing tests plus one real run in Claude cloud. Formatting failures
  in PR CI should nearly disappear.

Both prototypes were discarded. The optional hook in
[#1388](https://github.com/boburning/pinch64/issues/1388) already warns about
formatting on local Linux. Cloud sessions need the plain command.

### F7. Delivery policy is accumulating detail

**Priority: medium. Confidence: high on growth, low on savings.**

- **Evidence.** `DEVELOPMENT.md` grew from 59.0K bytes on December 12 to 118.6K on
  December 25, with 37 edits since December 18. The 16 sections a delivery can need
  total about 16K tokens. A study found that repository context files raised cost by
  about 20% without a general gain in success, and recommended minimal ones
  ([AGENTS.md evaluation](https://arxiv.org/abs/2602.11988), paper). OpenAI also
  advises a small `AGENTS.md` ([vendor](https://developers.openai.com/blog/skills-agents-sdk)).
  Ours already is. The growth is one level down.
- **Proposal.** Move waiter, `finish` and metrics mechanics beside their tools or into
  `--help`. Keep in `DEVELOPMENT.md` the rules an agent must decide on. When adding
  a rule, remove or merge what it replaces.
- **Benefit.** Small per session. The value is fewer rules to reconcile and fewer
  conflicting edits.
- **Quality.** A move can lose a safeguard. It needs a rule-by-rule comparison
  and high-effort review. **Cost.** One focused change. **Runners.** All four.
- **Validate.** Every current safeguard maps to one destination and links pass.

## 4. Best-practice gap analysis

| Practice | Pinch64 today | Gap |
| --- | --- | --- |
| Short root instructions, detail on demand | 4.4K-byte router and task index | None. Codex's [32 KiB default cap](https://learn.chatgpt.com/docs/agent-configuration/agents-md) is not a concern. |
| Few, well-named skills | Four | Codex may list names without descriptions ([vendor](https://learn.chatgpt.com/docs/build-skills)). Native selection stays with #641. |
| Compaction and fresh context | Stated in policy | Applied late (F1) |
| Stable prompt prefixes and caching | Automatic in Claude sessions | Avoid model or tool changes mid-session. Idle time defeats the cache. |
| Concise, projected tool output | `--jq` advice, waiter, `context` | Two tool gaps (F6). Selected fields help greatly (section 5). |
| Subagents for noisy or independent work | Mostly independent review | Sensible use. Model and startup need choosing (F3, F4). |
| Fewer agents when work is sequential | One owner per slice | None shown. [Multi-agent systems](https://www.anthropic.com/engineering/multi-agent-research-system) used about 15 times chat tokens (vendor). |
| Deterministic checks before model judgment | Strong in CI and project tools | Formatting before push (F6) |
| Small batches and stable main | 22-minute median, one main failure | None. Review and `Required` are earning their cost. |

## 5. Experimental results

These are small tests, with their unsuccessful and inconclusive results included.
Usage is relative within each table.

**Bounded lookup by tier.** Three questions, two runs each, read and search tools
only, answers checked against source.

| Setting | Main points correct | Relative usage |
| --- | ---: | ---: |
| Frontier, high effort | 6 of 6 | 100 |
| Frontier, low effort | 6 of 6 | 72 |
| Middle tier, medium effort | 6 of 6 | 36 |
| Small tier | 6 of 6, two left a detail untraced | 2 |

All 24 finished in 7–22 seconds. The index and search were enough. This says
nothing about implementation or review quality.

**Selected fields.** Bytes returned by common GitHub reads, before and after selecting
only the needed fields.

| Read | Full | Selected |
| --- | ---: | ---: |
| One PR | 21,624 | 249 |
| Its check runs | 35,174 | 391 |
| Open issue list | 943,548 | 4,357 |
| Recent main runs | 151,298 | 540 |

**Startup size by agent type.** General 22.6K tokens, planning 20.6K, exploring
20.4K, restricted reviewer 7.4K. Two runs each with a one-word task on the small tier.

**Startup size by configuration.** One run each on the small tier, from 31.3K tokens.
Dropping connected servers saved 0.3K, disabling skills 3.9K, leaving out user-level
settings and plugins 8.0K, and removing built-in tools 25.9K. Removing repository
instructions and skills saved 2.1K. Shortening `AGENTS.md` is therefore not
worth a project.

**Health snapshot.** A read-only script gathered most of the daily check's facts in
3.8 seconds and 5K bytes. It is not equivalent: it read only the first 100 comments,
skipped judgment and the dashboard, and two models flagged different issues from
the same data. We do not recommend adopting it as written.

**Ideas the evidence did not support**

- **Suppress CI on research branches.** Only 87 of 2,352 PR workflow runs were on
  branches without a merged PR.
- **Shorten PR and issue prose.** Writing costs about 3K output tokens per PR.
  Rereading long threads likely costs more, and selected reads address that.
- **Add a language server or code index.** Lookups already succeeded. A study found
  effects from 26% fewer to 118% more tokens by model
  ([paper](https://arxiv.org/abs/2608.13568)).
- **Split large source files for agents.** One study found 7–8% fewer tokens with
  cleaner code and the same pass rate ([paper](https://arxiv.org/abs/2605.20049),
  with a vendor interest). That does not justify a refactor by itself.

## 6. Recommended target architecture

Keep the current ownership model. Change how sessions move through it.

1. **GitHub and the repository hold durable state.** An issue checkpoint must be
   enough to resume in any of the four runners. Provider memory is optional.
2. **A lead session owns one delivery or one tightly related series**, then stops
   or compacts. Strategy work spanning days lives in its issue or proposal and is
   resumed fresh.
3. **Scripts observe, models decide.** One waiter, one context command and selected
   fields. A model wakes for a failure, a completed gate or a real question.
4. **Tier follows consequence.** Cheap for checkable lookup, frontier for judgment.
   Independent review stays separate, read-only and high effort where required.
5. **Policy states decisions, and tools explain mechanics.**

## 7. Prioritized implementation plan

| When | Action | Owner and route | Done when |
| --- | --- | --- | --- |
| Now | Move long sessions off the dearer frontier tier once their hard question is settled | Maintainer and session leads | New delivery sessions start on the other tier |
| Now | Fix the two helper gaps (F6) | One tooling PR, medium review | Tests pass and both commands work in Claude cloud |
| Now | Attach the repository to the new health check schedule, test it, then stop the old one | Maintainer | One complete run from a fresh session |
| Next | Add one wake source per PR head, delivery-boundary handoff, cheap-tier lookup and formatting before push | One small `DEVELOPMENT.md` change, high review | A few sentences replace or sharpen existing ones |
| Next | Trial the restricted reviewer on five paired reviews | #641 | Equal material findings, or removed |
| Later | Move tool mechanics out of `DEVELOPMENT.md` | Ordinary documentation work, high review | Every safeguard mapped |
| Later | Repeat the measurement once, after about 100 more merged PRs | Whoever revisits this audit | Section 8 comparison recorded here or in a successor |

## 8. Measurement and regression strategy

Use existing records once, on demand. Add no dashboard, database or sampling duty.

- **Main measure:** list-weighted usage per merged PR, from native session totals
  and the session link that 262 of 497 PR bodies already carried. Report it
  beside PR kind and size. A cheaper mix of PRs is not an improvement.
- **Supporting measures:** median lead context, share of wakes that acted, share of
  agent cache writes after a gap, and avoidable CI failures.
- **Guardrails:** main failures, reverts, material review findings, reopened issues
  and repairs after merge. A saving with a worse guardrail is a regression.
- **Codex:** compare only within its own reported usage. Never convert it to Claude's
  weights. Until it is visible, report it as unknown.
- **Stop:** one follow-up is planned. Repeat it only if a decision depends on it.

A tokens-only target would reward skipped tests, so none is proposed.

## 9. Policy recommendations

| Decision | Policy |
| --- | --- |
| **Retain** | Independent review and its risk levels, `Required`, exact-head merge, the CI waiter, claims and checkpoints, the small `AGENTS.md`, original evidence, no usage quota |
| **Simplify** | Delivery sections of `DEVELOPMENT.md` that describe tool mechanics (F7). Issue bodies with more than 20 comment links. |
| **Replace with automation** | Whole-parent reads and GraphQL-only metrics (F6). Formatting discovered by CI. |
| **Reconsider** | A daily check that resumes one long session, inherited model for every delegation, PR subscription plus waiter, sessions kept open across unrelated deliveries |
| **Remove** | Nothing outright. The evidence does not support removing any rule. |

No safeguard is weakened. We do not recommend token budgets, concurrency limits,
universal low effort, sampled review or skipping tests.

## 10. Roadmap reconciliation

- **[December 13 audit](2026-12-13-engineering-efficiency.md) and #993 (closed).** Its CI
  selection stands. This audit adds usage evidence and reopens nothing.
- **[December 18 audit](2026-12-18-runner-efficiency.md) and #1328 (closed).** Its
  rejection of dashboards, transcript stores, blanket effort cuts and new orchestrators
  is supported here. F2 extends the one-watch rule to subscriptions.
- **[Source-of-truth audit](2026-12-24-source-of-truth.md) and #1966 (closed).** F7
  follows its approach: correct the owning document and add no registry.
- **[#641](https://github.com/boburning/pinch64/issues/641) (open).** Owns the reviewer trial
  and Codex name-only skill discovery. No new skill is proposed.
- **[#1388](https://github.com/boburning/pinch64/issues/1388) (open).** Owns local
  formatting hooks. F6 adds only the plain command for cloud sessions.
- **#2028 (merged).** Ended routine sampling. F5 applies the same reasoning.

No new milestone, umbrella issue or workstream is needed. The tooling fix may need
one ordinary issue if it is not delivered directly.

## Independent challenge

| Question | Answer |
| --- | --- |
| More complexity than it removes? | The net is a few sentences and one trial file. F5 and F7 reduce what exists. Drop anything that needs upkeep. |
| Shifting usage between agents? | Possible in F3 and F4. The measure therefore counts lead, delegated and review usage together. |
| Confusing cached with eliminated tokens? | No. Cached reads are counted at their list weight and are the largest cost. |
| Less visible output, more hidden work? | Reasoning is included in output. Repeated reads and rework are guardrails for F1. |
| Sacrificing independent review? | No. Reviewer count, depth and independence stay. The restricted reviewer must match findings first. |
| Outdated model limits? | The advice is about cost and focus, not capacity. Revisit it if weights or caching change. |
| Still valuable as models improve? | Smaller state, fewer wakes and good handoffs should be. Tier advice will age first. |
| Simpler deterministic answer? | Used in F2 and F6. F5 may reduce to existing triage. |
| Is measuring dearer than the waste? | A dashboard would be. One later comparison uses existing records. |
| Another administrative initiative? | Only if it gets its own tracker. It should not. |

## Limits

- Codex usage is unseen, so shares describe Claude work only. Codex advice rests on
  vendor documentation and policy that all runners share.
- Session totals are complete. Context and wake findings come from recent windows of
  six sessions holding under 5% of measured usage. Agent findings cover 17 sessions
  and 7% of their cache writes. None is a random sample.
- Three sessions began before December 18, so usage per PR slightly mixes periods.
- Agent purpose was inferred from its short task description.
- Usage per PR includes research and unmerged work. It does not measure value.
- Section 5's tests are small. Session length, wake and reviewer proposals have not been
  tested on real deliveries.
- Low main failures and no reverts show stability, not absence of defects.
