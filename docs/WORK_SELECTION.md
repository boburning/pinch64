# Priorities and next-task selection

The [investment direction](PRODUCT_ROADMAP.md#current-investment-priority) and
[accepted decisions](DECISIONS.md#register) explain the goal and authorization.
Live issue labels own operational ordering. Edit them in
[Project #3's Priority controls view](https://github.com/users/boburning/projects/3/views/4)'s **Labels** column or
on the issue; these are the same GitHub values. Routine changes need no
documentation PR, snapshot refresh, runner restart or additional workflow.
Milestones describe scope; `optional` describes release obligations. Neither
orders execution.

## Owner controls

| Control | Meaning |
| --- | --- |
| `priority:now` | First investment priority among work that can usefully advance. |
| `priority:next` | Supporting or subsequent work after higher-priority eligible work. |
| `priority:later` | Lower-priority work, retaining its existing readiness and authorization. |
| `work:paused` | Stop new slices in this issue and its native descendants; retain evidence, priority and delivery status. |
| `work:urgent` | A specific confirmed incident needs prompt containment or repair before ordinary work. Record why; keep sensitive security details in the private reporting route. |

Use at most one `priority:*` label per issue. An unlabeled child inherits the
closest native parent's priority. An explicit child label overrides that default;
leave children unlabeled unless a real exception is intended. An unlabeled root
is unranked and needs triage before autonomous selection. Parent pause applies even
when a child has its own priority or urgency. Urgency belongs to the labeled issue,
not every descendant of an initiative. These controls do not change acceptance,
release gates or research/adoption authority.

| Desired change | Action in Project #3 |
| --- | --- |
| Promote or demote one issue | Replace its `priority:*` label. |
| Accelerate or defer an initiative | Replace the parent's `priority:*` label; descendants without overrides follow. |
| Restore a child's inherited ordering | Remove its explicit `priority:*` label. |
| Pause an initiative | Add `work:paused` to its parent. Existing workers checkpoint; new slices wait. |
| Resume it | Remove the pause after confirming scope remains authorized. Other ancestor pauses and readiness still apply. |
| Preserve a future idea | Keep it in Backlog under its actual parent. Pause scope that must not restart. |
| Expedite a confirmed incident | Add `work:urgent` to its bounded issue and record the reason. Release qualification alone is not urgency. |

Use GitHub's native parent/sub-issue relation for inheritance. Text saying
“Parent: #4” is a link, not that relationship. Choose one parent and cross-link
other consumers. Project label filters show explicit controls; the command below
also resolves inheritance. Keep priorities in these labels, without a second
custom field or copies on every child. Roadmap-maintenance agents may recommend
changes, but must not silently overwrite owner overrides, remove pauses or promote
work merely to occupy a runner. Record a material change's reason in its issue.

## Select the next bounded action

At startup, after completing or handing off a slice, and before another costly
experimental stage, read the shared ordering:

```sh
python3 -I tools/ci/project_work.py next --limit 5
```

The read-only query uses live issue metadata, native parents and blockers. It
ranks by urgency and effective ordinal priority, identifies unblocking work, and
uses issue number for otherwise equal ties. It does not divide importance by
effort or probability of success. An explicit blocker priority remains the owner's
override; inherited or unranked blockers can be brought forward by the outcome
they unblock. Pauses remain stronger. Missing relationships and failed reads stay
unknown. Closing a prerequisite as duplicate or not planned does not establish
the required behavior.

An `unconfirmed` result with `complete: false` is not a complete ranking. Reconcile
its unknown inputs before selecting work; displayed candidates are observations
for inspection, not permission to proceed.

The result is a candidate list, not a reservation or proof of readiness. For the
leading candidate, use [task context](DEVELOPMENT.md#task-context-and-updates) and
read the current acceptance and relevant parent decision. Establish:

1. The authorized next action, observable completion, and stop/escalation condition.
2. Current claims, PRs, dependencies and any overlapping files or interfaces.
3. Actual host, hardware, inputs, permissions and tools for that action, including
   the independent review and verification it needs.

A dated Project observation or status-request label cannot establish ownership.
A broad parent directs work to a concrete slice; its importance does not authorize
all its subsections. Research can be Ready with a good question and experiment,
even when the implementation approach is unknown. Backlog, blocked, owner-decision,
review and verification work keep their distinct next actions in the existing
issue and claim, under the [delivery-status contract](DEVELOPMENT.md#work-tracking-and-integration).

If a candidate cannot advance, state why and continue without changing its
priority. For example, after confirming that its remaining action needs an
unavailable device:

```sh
python3 -I tools/ci/project_work.py next --skip 123:required-device-unavailable
```

Repeat `--skip ISSUE:REASON` for current capability, ownership or scope exclusions.
These apply to this selection only; reconsider them when conditions change.
Use the same live labels, native relationships and scoped reads through a
supported connector when the CLI is unavailable. Report access gaps. Specialists
use this shared ordering: a qualified general runner can take specialized work,
and an idle specialist can advance compatible work elsewhere.

## Claim, coordinate and recover

Use the existing [claim protocol](DEVELOPMENT.md#claim-and-hand-off-a-slice), then
reread before implementing. Task context does not refresh priority or pause labels;
recheck those with a live issue read or the next-task query before and after claiming.
Four runners may receive the same first candidate.
For simultaneous new claims on the same previously unclaimed scope, the earliest
valid public claim takes it; later claimants release or agree a disjoint slice.
Comment IDs break ties. Existing ownership and accepted handoffs take precedence.
This is cooperative conflict resolution, not an atomic lock or automatic takeover.
An overdue next check requires reconciliation and preservation of recoverable work.
Check scope across issues and respect shared hardware, independent review and
integration capacity. Do not impose a permanent global runner limit.

If no valuable action is executable, consider specification, review, verification
or decision preparation that unblocks the highest-priority outcome. If none is
authorized and feasible, retain a short handoff naming the missing condition and
wait. Do not invent maintenance or revive a parked experiment to produce activity.

## Reprioritize at safe boundaries

A routine rank change governs the next selection. Finish a nearly complete bounded
slice when that is economical, then reselect. A pause prevents new slices and calls
for a safe checkpoint of work underway, preserving candidate, evidence and remaining
action. An explicit owner stop or confirmed urgent safety/data-integrity incident
can require prompt interruption after preserving recoverable state.

Long experiments recheck at batch boundaries and before another costly stage;
delivery owners recheck before integration. These are boundary-triggered reads,
not a polling service. Record adoption latency when evaluating the workflow;
there is no immediate-notification guarantee for a runner that has not checked.

## Research and effectiveness

Use this guidance for uncertain architecture, performance, compatibility and
platform questions. Routine fixes and implementation need no research phase.
Ready research names the consequential question, intended user benefit, decision
it informs, protected behavior, credible comparison, observable outcomes, and
approved scope, resource budget and checkpoint. Delegate the question with those
boundaries rather than freezing an implementation plan.

Within that authorization, the research owner chooses the smallest test that can
change the decision and may revise reversible methods, prototypes and experimental
order without repeated approval. Consider competing explanations and prior results
before committing to one approach. Parallel agents can investigate distinct
hypotheses or challenge assumptions when useful; one owner coordinates shared
measurement resources and accounts for their combined effort. Do not impose a
default candidate count or exhaustive search. Explicit task limits, priorities,
pauses, existing claims and D33/D34 approvals still apply.

Keep exploration, verification of consequential claims, and product adoption
distinct; these are evidence needs, not additional approval stages. Provisional
behavior is permitted only within the experiment's authorized contract. Report
modelled estimates separately from measurements and compare equivalent useful work
under the stated conditions. Record changes to the question, metric or comparison
before relying on the revised result, retaining earlier outcomes and discrepancies.
Apply [validation integrity](TESTING.md#validation-integrity): an exploratory
revision cannot retrospectively turn a failed confirmation into a pass.

At a consequential investment or adoption decision, use the existing
[independent review](DEVELOPMENT.md#independent-review) to challenge the evaluator,
baseline, relevant underlying measurements and scope of both positive and negative
conclusions. Use [independent expectations](TESTING.md#evidence-and-independent-expectations);
agreement between agents inheriting the same assumptions is insufficient.
Seek a fresh measurement, independent method or previously unused workload when
needed to resolve selection bias or substantiate transfer. A workload used to
revise the candidate becomes development evidence. This adds no review gate for
every throwaway variant or universal benchmark matrix.

At a checkpoint, identify what was learned, what distinct uncertainty the next
experiment would resolve, and whether that learning or useful capability justifies
its cost against remaining resources and current priorities. Distinguish an invalid
measurement, a failed implementation, evidence against an approach under stated
conditions, and a pause for exhausted budget or higher-value work. None alone
changes the strategic objective. Pause further experiments when the approved budget
is exhausted unless the owner extends it; a pivot does not reset the budget. Pause
earlier when no identified next test justifies further investment. Repeated cosmetic
variants without new information do not justify continuation.

Preserve useful partial results, limitations and negative findings in the owning
issue and linked evidence. For promising work, identify the smallest realistic
consumer and its integration and maintenance costs before recommending adoption.
State what new evidence or changed constraint would justify revisiting parked work;
any revisit must fit current authorization. Keep the current question, alternatives,
evidence, next decision and resource use in existing checkpoints, proportionate to
the task. A supported negative result can complete the investigation. A recommendation
to continue or adopt is not authorization; apply the existing
[decision authority](DEVELOPMENT.md#resolving-tradeoffs).

Use selection counters and existing issue/PR evidence for a bounded evaluation:
selection time/reads, agreement on identical inputs, reprioritization adoption,
conflicting claims, blocked/review age, important uncertainties resolved, useful
capability and transfer, and avoidable rework. Add no recurring dashboard or
administrative issues. PR/closure/test counts and AI usage describe activity or
cost, not strategic progress. Fixture or capability simulations do not establish
actual local/cloud Claude/Codex execution.

The design draws on [OpenAI's harness case study](https://openai.com/index/harness-engineering/),
[Anthropic's long-running harness guidance](https://www.anthropic.com/research/effective-harnesses-for-long-running-agents),
GitHub's [single-source guidance](https://docs.github.com/en/issues/planning-and-tracking-with-projects/learning-about-projects/best-practices-for-projects),
and Google's [decision-led engineering measurement](https://abseil.io/resources/swe-book/html/ch07.html).
These are rules to test here, not a claim that vendor case studies or human-team
flow research establish one optimal autonomous staffing model.
