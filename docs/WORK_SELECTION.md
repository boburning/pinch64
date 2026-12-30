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
release gates or adoption authority. They authorize no research, except that
[D35](DECISIONS.md#d35-delivery-boundaries)'s standing authority to explore
holds only under an issue whose effective priority is `now` or `next` and that
is not paused.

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
cargo xtask project next --limit 5
```

The [Rust helper](../crates/pinch64-project/src/next.rs) uses GitHub CLI
access. For public REST reads without an account, use
`cargo xtask project --public next --limit 5` with curl. See
[task context](DEVELOPMENT.md#task-context-and-updates)
for the available read and update commands.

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

1. The authorized next action, observable completion, and checkpoint, stop or escalation condition.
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
cargo xtask project next --skip 123:required-device-unavailable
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

Ready research names the consequential question, the decision it informs, a
credible baseline/comparison, observable outcomes, a scope, a resource budget
and a checkpoint or stop condition. Choose the smallest test that can change
that decision. The approval that authorized the work, or
[D35](DECISIONS.md#d35-delivery-boundaries), sets its scope and budget. D33 and
D34 govern product adoption.

This applies to work whose outcome is genuinely uncertain. An ordinary fix needs
no research phase. Within an approved scope and budget, the working agent owns
the research question. It may refine follow-up questions, and change the
implementation, the order of experiments and exploratory methods, without
another approval when the change can be undone, and records changes that affect
how a result is read. It picks the next test for the uncertainty it resolves and
considers competing explanations. Parallel investigations share one budget with
one owner accounting for it. Anything that lands in `main` still follows
[Specify the change](DEVELOPMENT.md#specify-the-change) and independent review.
Return to the owner to change the approved objective, scope, budget or an
explicit boundary, or for a step that cannot be undone. A new question under
D35 is not such a change; D35's own conditions bound it.

Keep three kinds of work apart, and say which one a result comes from:

| Work | Purpose | What it needs |
| --- | --- | --- |
| Exploration | Find causes, options and the next useful test | Freedom to change course. Its provisional findings may decide the next test and inform an investment checkpoint. Don't present them as confirmed or as qualifying adoption. |
| Verification | Support a claim that a decision rests on | Comparison, inputs and measures fixed before the run, a frozen candidate, matched conditions, [independent expectations](TESTING.md#evidence-and-independent-expectations) and independent review that also questions the measuring method and the scope of positive and negative conclusions. |
| Production adoption | Change what `main`'s runtime or a player uses | Qualification and the authority that already applies: the owner where a decision such as D33 or D34 reserves it, otherwise ordinary independent review. A research result alone does not grant it. A recommendation to adopt names a realistic consumer and the integration and maintenance costs. |

Give every limit that can fail or stop work a stated reason: what goes wrong for
a player, a contributor or a claim beyond that value. Report a measure without
such a reason as a number, and weigh it in the recommendation. Don't use it to
fail or stop work. A proxy, such as processor time for battery use, gives way to
the thing it stands for when that can be measured. The owner's approved budget
and scope are not such limits. A limit that an accepted decision already set
stays until that decision changes; raise a missing reason there.

Preserve earlier results and the rules they were run under. When rules change,
add the change and its reason beside them, and don't reinterpret a finished run
under the new rules without saying so.

Scope a negative conclusion to what was tested: the implementation, workload,
device and conditions. Distinguish an invalid measurement, a failed
implementation, and evidence against an approach under stated conditions; none
alone changes the strategic objective. A negative result can complete an
investigation. Link earlier findings and name new evidence or changed
constraints before revisiting a stopped approach. When parking work, keep useful
partial results and the condition for revisiting it in the issue.

When work stops or is parked, record which of those three the evidence shows,
and no more. A result whose interval contains the target, or whose host or
workload does not suit the question, could not decide: record it as that, not
as a failed implementation. Its result under the declared rule stands as it
fell. Only evidence against the approach argues against a direction, and only
for the conditions tested. A screen on another host or workload can rank what to
verify. It does not answer a question that names a device. Record what was not
tried and a condition for revisiting that an agent can check. This says what
the evidence shows. Adopt, narrow, defer or reject is still the decision taken
on it, and an issue's close reason follows
[the claimed outcome](DEVELOPMENT.md#finish-the-claimed-outcome), not the fate
of the approach. The
[recorded outcomes](IMPLEMENTATION_PLAN.md#recorded-outcomes-of-execution-research)
list earlier stops of execution research. Add a row when such work stops or
parks.

A missed target or a used-up budget is a checkpoint. Report what was learned,
the remaining discrepancy and its cause where known, the measured benefit, the
likely cost of resolving what is open, and whether further investment is
worthwhile. Explicit limits and stop rules imposed by the owner or an accepted
decision remain binding until their governing authority or procedure changes
them. Within delegated scope and budget, the working agent may prospectively
revise exploratory methods and self-imposed checkpoints, including after a miss,
when the evidence supports another useful test. Record the new test, its reason
and the original result. Changing a method or checkpoint cannot retroactively
turn a failed confirmation into a pass; apply
[validation integrity](TESTING.md#validation-integrity). A used-up budget ends spending until its
governing procedure or the owner allows more; it does not show that the approach
fails.

Exploration is a loop: change something, confirm that guest results are
unchanged where the change is meant to preserve them, measure, keep or
discard, and go on. Don't declare each try or wait between tries. Keep a short
log on the owning issue of what was kept, what was discarded and why, so that
the next session does not repeat it. A quiet proxy, such as host instructions
for each guest instruction, can steer the loop; it settles nothing. Freeze and
declare only the run that supports a claim, and take that run on inputs the
search did not use.

When declaring an experiment, keep three things apart. What makes a run count:
the comparison, inputs and measures, fixed before a run that supports a claim.
What would be worthwhile: targets, each with where its number comes from. When
to report: the budget and checkpoints. A target is not a stop rule. Declare a
stop rule where a decision asks for one, as
[D34's amendment](DECISIONS.md#d34-delivery-boundaries) does for work on the
accurate machine, or where going on could do harm that cannot be undone, and
say which. For a timed comparison, report the paired interval beside the
declared measure and state beforehand the rounds planned and the smallest
difference they can show. The
[paired reader](../tools/bench/README.md#read-paired-rounds-with-their-interval)
computes the interval and, from the spread of earlier rounds, the rounds a
given difference needs.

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
