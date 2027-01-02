# Priorities and next-task selection

The [investment direction](PRODUCT_ROADMAP.md#current-investment-priority) and
[accepted decisions](DECISIONS.md#register) explain the goal and authorization.
Live issue labels own operational ordering. Edit them in
[Project #3's Priority controls view](https://github.com/users/boburning/projects/3/views/4)'s **Labels** column or
on the issue; these are the same GitHub values. Routine changes need no
documentation PR, snapshot refresh, runner restart or additional workflow.
Milestones describe scope; `optional` describes release obligations. Neither
orders execution. Beta is a later release designation under the
[owner's investment decision](DECISIONS.md#january-1-2027-investment-priority-and-release-designation),
not an active development objective or a prerequisite for other work.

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

The query reads every page of open issues. It stops after 180 seconds by default
and then reports the ranking as incomplete. If the backlog needs longer, repeat
it with `--timeout SECONDS`.

The result is a candidate list, not a reservation or proof of readiness. For the
leading candidate, use [task context](DEVELOPMENT.md#task-context-and-updates) and
read the current acceptance and relevant parent decision. Establish:

1. The authorized next action, observable completion, and checkpoint, stop or escalation condition.
2. Current claims, PRs, dependencies and any overlapping files or interfaces.
3. Actual host, hardware, inputs, permissions and tools for that action, including
   the independent review and verification it needs.

Use the strategic parent's current checkpoint to identify what the action could
change: a useful capability, an important decision or uncertainty, reusable program
understanding, or the work needed to support another game. Exploration does not
need to prove its benefit before it starts. Supporting work should name the current
consumer or demonstrated failure it serves; packaging, UI, CI and cleanup do not
gain precedence merely because they were once described as necessary before beta.
These considerations guide selection within the live ordering, without a score,
fixed effort share or additional approval.

A dated Project observation or status-request label cannot establish ownership.
A broad parent directs work to a concrete slice; its importance does not authorize
all its subsections. Research can be Ready with a good question and experiment,
even when the implementation approach is unknown. Backlog, blocked, owner-decision,
review and verification work keep their distinct next actions in the existing
issue and claim, under the [delivery-status contract](DEVELOPMENT.md#work-tracking-and-integration).

Before treating a strategic issue as device-blocked, check whether a disjoint cloud
action can usefully advance the same question: investigate a cause, prepare a
candidate or matched workload, review a result, or remove a concrete dependency.
Name the observation that still needs the device; cloud evidence cannot replace it.
Respect existing claims and avoid speculative infrastructure without a consumer.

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

Follow the [claim protocol](DEVELOPMENT.md#claim-and-hand-off-a-slice).
Task context does not refresh priority or pause labels. Recheck them
before and after claiming using live issue reads or the next-task query.
Several runners can see the same first candidate.
For simultaneous new claims on the same previously unclaimed scope, the earliest
valid public claim takes it; later claimants release or agree a disjoint slice.
Comment IDs break ties. Existing ownership and accepted handoffs take precedence.
Check scope across issues and respect shared hardware, independent review and
integration capacity. Do not impose a permanent global runner limit.

Keep long-lived strategic parents useful through their existing current-work
editor: summarize the current result, the next consequential question, active
owners and available actions, linking the detailed evidence. Distinguish useful
cloud actions from device observations still needed. Retain prior results as
history instead of requiring each new runner to reconstruct the thread.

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

An ordinary fix needs no research phase. For genuine uncertainty, name the
question, decision, baseline, observable outcomes, scope, budget and a
checkpoint or stop condition on the owning issue. Use the existing claim.
A specific approval or [D35](DECISIONS.md#d35-delivery-boundaries) governs
scope, budget and any additional conditions. Parallel investigations share
one budget and one owner accounts for it.

Inside those bounds, the agent owns the research question and may refine it,
change the order of tests and choose reversible methods and implementations
without another approval.
Consider competing explanations and choose the smallest test that could
change the decision. Return to the owner for changes to the approved objective,
scope, budget or an explicit boundary and for irreversible steps. A new D35
question follows D35's own conditions.

### Exploration, verification and adoption

Say which kind of result you have.

- **Explore** by changing something, checking preserved guest results,
  measuring and keeping or discarding. A proxy such as host instructions
  per guest instruction can steer the next test. Findings are provisional.
  Record changes that affect interpretation. No declaration or wait per try.
- **Verify** a claim a decision rests on. Freeze the candidate and declare
  the comparison, inputs, correctness conditions and measures before the run.
  Match conditions, use inputs the search did not use and check
  [independent expectations](TESTING.md#evidence-and-independent-expectations).
  Independent review must challenge the method and the scope of positive
  and negative conclusions. For timing, state planned rounds and the
  smallest difference they can show beforehand. Report the
  [paired interval](../tools/bench/README.md#read-paired-rounds-with-their-interval)
  with the measure.
- **Recommend adoption** for a realistic consumer with integration and
  maintenance costs. Production use requires qualification and applicable
  authority, including owner decisions under D33 and D34. Research alone
  grants none. Changes to `main` still need a
  [specification](DEVELOPMENT.md#specify-the-change) and independent review.

### Limits and checkpoints

Give the basis for each target. Missing a target or exhausting the budget
triggers a checkpoint. A target alone does not stop work. Declare a stop
rule when a decision requires it (see [D34](DECISIONS.md#d34-delivery-boundaries)
for the accurate machine) or continuing risks irreversible harm. Say which.

For each new limit that could fail or stop work, explain what would go wrong
beyond it for a player, contributor or claim. Without a reason, report the
number and weigh it in the recommendation. Existing checks, test expectations,
CI limits, declared measures, owner and decision constraints still hold. Raise
an unexplained limit where it was set. Only its governing authority or
procedure can change it.

At a checkpoint summarize on the issue what was kept or ruled out and why,
measured benefit, remaining gap and known cause, likely cost to close it
and whether continuing is worthwhile. Use that same checkpoint to ask whether
the actual work is advancing the investment direction: what capability or
decision changed, what can be reused, and what repeated effort remains. Redirect
the next slice when supporting work or easy closures have displaced the important
question. Use existing issue evidence; add no reporting cadence or dashboard.
Inside the delegated budget an agent
may revise exploratory methods and its own checkpoints prospectively, even
after a miss. Record the original result, next test and why it could help.
Exhausting the budget stops spending until authorized. It says nothing
about technical viability. A change cannot retroactively pass a failed confirmation.
Apply [validation integrity](TESTING.md#validation-integrity).

### Stopping or parking research

Keep the result on its issue with the original rule, inputs, revision,
workload, device, method, limits, what was not tried and a checkable reason to revisit.
Keep [private inputs and evidence](../tools/bench/README.md#private-test-inputs)
private. Link earlier findings and say what changed before retrying. Preserve
the original verdict and explain any later rule change and reinterpretation.

Distinguish invalid measurement, failed implementation and evidence against
the approach under the tested conditions. Only the last argues against a
direction. When the interval spans the target or the host or workload
doesn't answer the question, record the finding as inconclusive. The
verdict under the declared rule still stands. A screen can rank what to
verify on the named device and workload. It cannot replace that run.
None changes the objective. Separate the decision to adopt, narrow,
defer or reject from the issue's
[close reason](DEVELOPMENT.md#finish-the-claimed-outcome).

For execution research, search [prior outcomes](IMPLEMENTATION_PLAN.md#recorded-outcomes-of-execution-research)
and follow relevant evidence. Update the table when a result changes how
another investigation should proceed or would be hard to find by topic.
Prefer a short finding and link in the existing row. Keep routine stops on
the issue. Preserve decision-specific records and checkpoints, including
[D35](DECISIONS.md#d35-delivery-boundaries).

### Evaluating work selection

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
