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
   Typical lead-session context was 207–325K tokens. Three of 35 sessions used
   half of everything measured.
2. **Half of automatic wakes changed nothing.** In the sampled windows, 55 of 105
   notification turns took no action or only read and waited.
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
- About 4.4 comments and 11.6K characters of comments and body text accompany
  each PR. That is roughly 3K output tokens.

### Fixed context (measured)

| Item | Tokens |
| --- | ---: |
| First request of this cloud session | 93.4K |
| Headless client in an empty directory | 29.3K |
| The same client in this repository | 31.3K |
| `AGENTS.md` | about 1.1K |

So this repository adds about 2K tokens at startup. Client tools and connected
services supply almost all the rest.

## 3. Prioritized findings

### F1. Lead sessions carry too much history

**Priority: highest. Confidence: high on the problem, medium on the remedy.**

- **Evidence.** Reads are 42% of usage. Median sampled lead contexts were 207,
  219, 225, 261, 281 and 325K tokens. Compaction ran 0–3 times in each window.
  An associational study of agent runs found that the number of turns explained far
  more cost variation than the size of each observation
  ([TurnCost](https://arxiv.org/abs/2610.15093), paper).
- **Gap.** [Context and effort](../DEVELOPMENT.md#context-and-effort) already says
  to compact, or start fresh when a task would mainly inherit unrelated history.
  It is being applied late.
- **Proposal.** Make a delivery boundary the normal stopping point. After the
  handoff is on the issue, start the next unrelated slice in a new session.
  Otherwise compact, especially before a wait likely to exceed an hour. Trial an
  automatic compaction threshold near 200K tokens for lead sessions.
- **Benefit.** At 300K tokens, compacting to about 80K should repay itself after
  roughly 20 requests (estimated from list weights, not tested). Halving average
  context cannot save more than 21% of usage (derived ceiling), before the cost
  of rereading.
- **Quality.** Less stale context and better handoffs. The risk is losing an
  unrecorded decision, so the checkpoint comes first.
- **Cost.** One or two sentences of policy and one client setting. No upkeep.
- **Runners.** Claude documents
  [`CLAUDE_CODE_AUTO_COMPACT_WINDOW`](https://code.claude.com/docs/en/env-vars);
  local and cloud both accept environment variables, but we did not test it.
  Codex documents [`model_auto_compact_token_limit`](https://developers.openai.com/codex/config-reference)
  for local use. Its cloud support is unverified.
- **Validate.** On about ten comparable deliveries, compare usage per merged PR,
  repeated file reads, review findings and rework. Revert if rework rises.

### F2. Several wake sources serve one delivery

**Priority: high. Confidence: high on the count, medium on what can be avoided.**

| Outcome of 105 sampled notification turns | Turns | Share of their usage |
| --- | ---: | ---: |
| Acted | 50 | 77% |
| Read or waited only | 21 | 9% |
| No tool call at all | 34 | 14% |

- **Evidence.** Subscribed PR activity caused 62 of the wakes and messages from
  other sessions 21. The share that acted ranged from 1 of 9 to 12 of 12 by session.
  Wakes without action were 11% of usage in the sampled windows.
- **Gap.** [Wait for CI](../DEVELOPMENT.md#wait-for-ci) forbids a second watch.
  It does not say that a PR subscription is one. The Claude cloud client asks
  agents to subscribe after opening a PR.
- **Proposal.** Choose one wake source per PR head. Use the waiter while a session
  is active. Use a subscription when the session will otherwise stop. Send another
  session a message only when it must act, and put status on the issue.
- **Benefit.** At most the 11% above, and realistically less: some empty wakes are
  the price of learning that nothing failed. F1 makes every remaining wake cheaper.
- **Quality.** Failures must still wake the owner. Keep the existing rule that a
  watch reports both success and failure.
- **Cost.** Two sentences. **Runners.** The subscription is specific to Claude
  cloud. The one-watch rule applies to all four.
- **Validate.** Recount the outcomes in a later sample. No missed failure is allowed.

### F3. Tier selection is mostly inherited

**Priority: high, owner decision. Confidence: high for lookups, low for lead work.**

- **Evidence.** Of 39 observed delegations, 38 inherited the lead's model. Eighteen
  set high effort, all for review. In our test, every tier answered three
  repository questions correctly on the main points
  ([section 5](#5-experimental-results)). Repricing the dearer frontier tier's
  tokens at the other's rates lowers all measured usage by 11% (derived ceiling:
  it assumes the same tokens and the same result).
- **Proposal.** Name a cheaper tier when delegating a bounded lookup, log summary or
  mechanical collection whose answer can be checked. Use the dearer frontier tier
  as a deliberate choice for hard investigations. Keep frontier models and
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

**Priority: medium. Confidence: high on startup size, medium on waiting.**

- **Evidence.** Review was 44 of 56 sampled agents and 82% of their cache writes.
  They began at a median 63K tokens and peaked at 146K. Their cache lasts
  five minutes. In the sample, 17 later requests rewrote more than 50K tokens each,
  33% of the agents' cache writes. Fourteen followed a gap over five minutes, seven
  of those during Cargo or CI work. The effect was 66% in one session and absent
  in two, and the sample holds 8% of all agent cache writes.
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

**Priority: medium. Confidence: high.**

- **Evidence.** Thirteen of thirteen reports opened with nothing needing the
  maintainer. Each wake found an expired cache and rewrote 142–367K tokens.
  It is only about 1% of measured usage, but it grows until compaction.
- **Proposal.** Retire it. GitHub already reports failed main runs, and
  [no routine sampling is required](../DEVELOPMENT.md#project-state-safeguards).
  If the maintainer values it, run a fresh session weekly from one deterministic
  snapshot and report only exceptions.
- **Benefit.** Nearly all of that 1% if retired. A fresh cloud session still pays a
  cold start of about 93K tokens, so a daily one saves much less than the prototype's
  small digest suggests.
- **Quality.** Its dashboard refresh and acceptance judgment would stop. Check
  whether anyone uses them.
- **Cost.** None to retire. **Runners.** A Claude cloud schedule only.
- **Validate.** No unnoticed main failure or stale claim over the next month.

### F6. Small tool and pre-push gaps

**Priority: medium, quick. Confidence: high.**

| Gap | Evidence | Fix |
| --- | --- | --- |
| [`ci_metrics.py`](../../tools/ci/ci_metrics.py) cannot run in Claude cloud | It calls `gh pr list`, which needs GraphQL. That access is refused there. | Use the REST search and PR reads. A prototype completed a two-hour window with 10 merges and 81 reads. One test fixture still needs the new response shape. |
| [`project_work.py context`](../../tools/ci/project_work.py) returns the whole parent issue | For #1893, 30.4K of 64.3K bytes were the parent body | Select the five fields already used for related issues. Output fell to 32.3K bytes with its tests passing. |
| The same command stops on issues with over 20 comment links | It stopped for #11, #41 and #1264, as documented | Trim old links from those issue bodies, or start successor issues. Keep the guard. |
| Formatting and lint reach CI | 20 of 34 failed PR runs | Run `cargo fmt --all -- --check` before every Rust push, and the affected lint for the files changed |

The first two fixes are deterministic, need no upkeep beyond their tests and help
all runners with the GitHub CLI. Both prototypes were discarded. The optional hook in
[#1388](https://github.com/boburning/pinch64/issues/1388) already warns about
formatting on local Linux. Cloud sessions need the plain command.

### F7. Delivery policy is accumulating detail

**Priority: medium. Confidence: high on growth, low on savings.**

- **Evidence.** `DEVELOPMENT.md` grew from 59.0K bytes on December 12 to 118.6K on
  December 25, with 28 edits since December 18. The 16 sections a delivery can need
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
| Concise, projected tool output | `--jq` advice, waiter, `context` | Two tool gaps (F6). Selecting fields cut four common reads by 87–280 times. |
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

**Startup size by agent type.** General 22.6K tokens, planning 20.6K, exploring
20.4K, restricted reviewer 7.4K. Two runs each with a one-word task.

**Startup size by configuration.** One run each. Dropping connected servers
saved 0.3K tokens and disabling skills 3.9K, from 31.3K. Removing repository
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
  Rereading long threads costs more, and selected reads address that.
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
| Now | Retire the daily check, or make it a fresh weekly session | Maintainer | Schedule changed or a reason kept |
| Now | Choose the default lead tier and trial automatic compaction near 200K tokens | Maintainer, client settings | Setting recorded for each runner that supports it |
| Now | Fix the two helper gaps (F6) | One tooling PR, medium review | Tests pass and both commands work in Claude cloud |
| Next | Add one wake source per PR head, delivery-boundary handoff, cheap-tier lookup and formatting before push | One small `DEVELOPMENT.md` change, high review | A few sentences replace or sharpen existing ones |
| Next | Trial the restricted reviewer on five paired reviews | #641 | Equal material findings, or removed |
| Later | Move tool mechanics out of `DEVELOPMENT.md` | Ordinary documentation work, high review | Every safeguard mapped |
| Later | Repeat the measurement once, after about 100 more merged PRs | Whoever revisits this audit | Section 8 comparison recorded here or in a successor |

Do the settings before the policy text. If the settings solve F1, less text is needed.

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
- **Stop:** if two measurements show no useful change, stop measuring.

A tokens-only target would reward skipped tests, so none is proposed.

## 9. Policy recommendations

| Decision | Policy |
| --- | --- |
| **Retain** | Independent review and its risk levels, `Required`, exact-head merge, the CI waiter, claims and checkpoints, the small `AGENTS.md`, original evidence, no usage quota |
| **Simplify** | Delivery sections of `DEVELOPMENT.md` that describe tool mechanics (F7). Issue bodies with more than 20 comment links. |
| **Replace with automation** | Whole-parent reads and GraphQL-only metrics (F6). Formatting discovered by CI. |
| **Reconsider** | Inherited model for every delegation, PR subscription plus waiter, sessions kept open across unrelated deliveries |
| **Remove** | The daily health check in its present form |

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
| More complexity than it removes? | The net is two settings, a few sentences and one trial file. F5 and F7 remove things. Drop anything that needs upkeep. |
| Shifting usage between agents? | Possible in F3 and F4. The measure therefore counts lead, delegated and review usage together. |
| Confusing cached with eliminated tokens? | No. Cached reads are counted at their list weight and are the largest cost. |
| Less visible output, more hidden work? | Reasoning is included in output. Repeated reads and rework are guardrails for F1. |
| Sacrificing independent review? | No. Reviewer count, depth and independence stay. The restricted reviewer must match findings first. |
| Outdated model limits? | The 200K trial is about cost and focus, not capacity. It should be dropped if weights or caching change. |
| Still valuable as models improve? | Smaller state, fewer wakes and good handoffs should be. Tier advice will age first. |
| Simpler deterministic answer? | Used in F2 and F6. For F5 the simplest answer is to stop. |
| Is measuring dearer than the waste? | A dashboard would be. One later comparison uses existing records. |
| Another administrative initiative? | Only if it gets its own tracker. It should not. |

## Limits

- Codex usage is unseen, so shares describe Claude work only. Codex advice rests on
  vendor documentation and policy that all runners share.
- Session totals are complete. The turn, wake and delegation findings come from
  recent windows of six sessions, and more widely for agents, not a random sample.
- Three sessions began before December 18, so usage per PR slightly mixes periods.
- Agent purpose was inferred from its short task description.
- Usage per PR includes research and unmerged work. It does not measure value.
- Section 5's tests are small. Compaction, wake and reviewer proposals have not been
  tested on real deliveries.
- Low main failures and no reverts show stability, not absence of defects.
