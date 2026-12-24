# Source-of-truth and information architecture audit — December 24, 2026

This is a dated investigation, not a new policy or maintained authority registry.
The [documentation index](../README.md) remains the live entry point. Findings
refer to `6fc505b290744d75ef6dfa9b2a3dafd95f914d56` unless stated otherwise.
[Issue #1966](https://github.com/boburning/pinch64/issues/1966) owns delivery and
links subsequent corrections. Recommendations below do not adopt an unresolved
product or architecture decision.

## Executive assessment

**The problem is moderate overall, with consequential drift in several active
planning and decision summaries. The existing information architecture is worth
keeping.** Its weakest point is propagation after a decision changes: the
accepted decision, current plan, product summary and long-lived issue do not
always change together. A runner can reach a wrong instruction through an
otherwise valid task link.

Three demonstrated examples are E20 still described as the next research
priority after D33 superseded it; an Auto default near the front of Architecture
despite D32's fixed-native first beta; and issue #10 retaining a stock-distribution
instruction after PGO promotion. These can cause unauthorized or redundant work,
conflicting defaults and avoidable investigation. None requires a new governance
system to resolve.

The agent entry points, generated skill mirrors, compatibility/site pipeline,
catalog checks, build provenance and release validation already have useful
ownership and consistency mechanisms. They provide counterexamples to a claim
that the whole project has competing authorities. Preserve independent test
expectations and useful summaries: different representations can answer different
questions without duplicating the same decision.

The recommended outcome is a small set of corrections, explicit resolution of
two remaining semantic/tracking gaps, and evidence of lower lookup and
synchronization cost. It is not a new master specification, universal schema,
second roadmap, requirements database or recurring synchronization service.

## Scope, method and limits

The audit inventoried 936 tracked paths and 88 Markdown files. A mechanical
relative-link scan covered 2,286 links and found no missing local paths or
anchors. Semantic review traced selected consequential facts across their
requirements, implementation, tests, evidence and presentation. Three separate
read-only investigations covered architecture/research, automation/data/releases,
and instructions/discovery; their findings were challenged against current source.

GitHub reads covered all 61 open issues and nine open PRs in the initial snapshot,
all 27 labels, all seven milestones, repository feature settings, targeted closed
deliveries and the generated Project snapshot. The Project read began at
`2026-12-24T20:05:08.343860+00:00` and contained 159 nonarchived public issue cards.
The live public site was also inspected. Wiki and Discussions were disabled.
PR #1951 was evaluated separately at
`59e4b081fa5ddfeb5f2522fc3bab04f9c7b3c3a7`; its proposed files were not on main.

This is not a proof that every sentence or emulator behavior is correct. It did
not reexecute native gameplay, read every historical issue comment, enumerate
private runner memory, or inspect every Project view/automation setting through
the UI. Project field observations use the repository's documented export,
including its freshness and null-value limits. Raw private game or session data
was not needed. The audit uses source sizes as retrieval-cost indicators, not
as measured token savings.

All eleven requested primary resources were read, including the NASA small-project
sections and additional Diátaxis/Cucumber guidance. Actual Rust, LLVM, Kubernetes,
Dolphin and PPSSPP source and workflows were inspected. Their relevant mechanisms
and limits are described below; no organizational process was imported wholesale.

## Evidence-backed findings

### F1. Superseded E20 instructions remain in active entry points

**Impact: high within this audit. Correction authority: unambiguous.**

[D33, lines 455–481](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/DECISIONS.md#L455-L481)
authorizes the factory test and parallel base-runtime gate, closes E20 checkpoints
as superseded rather than passed, stops further ordinary-machine recognizers and
compiled CPU units, and freezes the native CPU path with its coverage.
[The plan, lines 1008–1047](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/IMPLEMENTATION_PLAN.md#L1008-L1047),
Testing and Execution Strategy apply this distinction correctly.

However, [Product Roadmap, lines 55–124](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/PRODUCT_ROADMAP.md#L55-L124)
still presents the December 20 E20 sequence as the next research priority.
At [lines 278–302](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/PRODUCT_ROADMAP.md#L278-L302),
it describes E20 as demonstrating gameplay/transfer and directs contributors to
prioritize its proof immediately before stating D33's different priority.
[D30's introduction, lines 350–361](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/DECISIONS.md#L350-L361),
also retains present-tense E20 delivery wording.

The fresh delivery review found the same omission in the
[D29 deep link, lines 285–297](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/DECISIONS.md#L285-L297)
and [stage table, line 122](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/DECISIONS.md#L122).
Those entry points were added to the correction set. The register rows already
state D33 locally; their older sequence wording was also changed to past tense.

**Correction:** route active summaries to D33 and the existing current sequence;
identify retained E20 checkpoints as historical. Preserve D30's ownership,
continuation and adoption conditions. D33 changes the research sequence, not
those production-adoption obligations. No new runtime or later research phase
is authorized by this audit.

### F2. The advertised architecture tradeoff section gives the wrong beta default

**Impact: high for a runner selecting defaults. Correction authority: unambiguous.**

[Architecture, lines 38–53](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/ARCHITECTURE.md#L36-L57)
describes an ordinary Auto default and scale selection without a local stage
qualification. [D32, lines 429–442](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/DECISIONS.md#L427-L442)
requires fixed native 1× for the first PC beta, no Auto quality mode, no live or
launch-time scale choice and no learned hints. Architecture's much later
automatic-quality section already states that boundary correctly.

**Correction:** apply D32 at the prominent point of use and label D22/D23's
controller as later work owned by M6-27. Preserve automatic cartridge/hardware
configuration, which is a different capability. Removing the later controller's
contract would be an incorrect response to this stale summary.

### F3. A current issue instruction contradicts accepted packaging

**Impact: medium. Correction authority: unambiguous.**

Issue [#10](https://github.com/boburning/pinch64/issues/10), Current work → Windows
profile-guided optimization, still instructed stock distribution when read on
December 24. [PR #1777](https://github.com/boburning/pinch64/pull/1777), merged as
`21cf47ce9e540bc507cc964ecb1a3f0dd02f78e3`, promoted public-trained PGO to preview
player packaging on December 21. The candidate workflows invoke `--pgo`:
[Linux, lines 158–167](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/.github/workflows/player.yml#L158-L167)
and [Windows, lines 57–69](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/.github/workflows/windows-player.yml#L57-L69).
[Release assembly, lines 356–359](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/tools/package/release.py#L356-L359)
requires the profile record.

**Applied tracking correction:** the old instruction was changed to a historical
disposition with a link to #1777. The remaining body was preserved and the full
replacement was read back. Installed pace/audio qualification remains with
#1264/#15. A packaging promotion does not establish that gameplay gate.

### F4. Playable has an incomplete shared definition

**Impact: medium, before the first promotion. Resolution required: #1967.**

[Testing, lines 4065–4085](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/TESTING.md#L4065-L4085)
requires a representative session with usable video, sound, input and progress
handling. The [public label, lines 126–135](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/tools/site/build.py#L126-L135)
additionally promises full speed and saving/resuming. The generator verifies
linked interactive and save evidence, but does not explicitly establish the
speed condition. The general 1× target is not clearly incorporated into this
individual evidence-level definition.

No baseline observation is Playable, so this is a definition gap, not an observed
false current rating. [#1967](https://github.com/boburning/pinch64/issues/1967)
asks the existing compatibility owner to resolve the meaning. The preferred
option is to make the complete public promise explicit in Testing. Alternatively,
the owner can deliberately narrow the public promise. The audit does not silently
choose a new acceptance threshold or infer guest speed from presentation FPS.

### F5. The inventory validator permits unknown evidence-level spellings

**Impact: bounded preventive gap. Correction authority: unambiguous for levels.**

The five evidence levels are defined in Testing, but
[build.py, lines 457–469](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/tools/site/build.py#L457-L469)
accepts any nonempty level string. An in-memory copy of the real inventory with
`Playble` passed validation. A typo can enter public history or silently miss
classification without breaking CI.

**Correction:** extend the existing validator to accept the documented five
levels or null and reject other spellings with the observation ID. A regression
checks misspellings and invented labels. Existing unknown-level behavior remains.
Outcomes are not made a closed enum: the prose currently permits several
descriptions/aliases, so silently choosing a finite set would create a new contract.
No separate JSON Schema or vocabulary registry is introduced.

### F6. Some planning signals do not convey an actionable decision

**Impact: medium discovery gap; not proof of incorrect acceptance.**

The [generated snapshot](https://github.com/boburning/pinch64/blob/project-snapshot/project.json)
at the recorded time exported null Priority and Size for all 159 cards.
[Development, lines 355–380](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/DEVELOPMENT.md#L355-L380)
nevertheless directs priority changes to the Project. Null means unset or
unavailable; the snapshot alone cannot establish the reason. The absence of Size
is not itself a defect and does not justify mandatory estimation.

[Milestone 2 / M1](https://github.com/boburning/pinch64/milestone/2) was open with
zero open and five closed issues; [Milestone 3 / M2](https://github.com/boburning/pinch64/milestone/3)
was open with zero open and seven closed issues. Their descriptions link evidence
or exits but do not clearly state a remaining milestone-level disposition.
Closed children do not automatically prove a milestone exit. M4's description
also retains a general quality-controls summary that should point explicitly to
D32's fixed-beta boundary.

[#1968](https://github.com/boburning/pinch64/issues/1968) asks for an explicit
Priority-field decision and evidence-based milestone disposition. It does not
invent priority values or close milestones from counts. Every initial open issue
except the intentionally archived Renovate dashboard #43 appeared in the export;
status coverage itself was not the problem.

The M4 wording correction is resolved by D32, but this session's GitHub connector
does not expose milestone updates and the connected browser was unavailable.
#1968 includes the exact replacement for a runner with milestone editing access.

### F7. Proposed Gherkin adds a substantial manual synchronization obligation

**Impact: prospective maintenance cost; resolve within existing PR #1951.**

The inspected [PR #1951](https://github.com/boburning/pinch64/pull/1951) proposes
20 files, 3,251 lines, 359 scenarios/scenario outlines and 76 rules. Its
[README, lines 3–24](https://github.com/boburning/pinch64/blob/59e4b081fa5ddfeb5f2522fc3bab04f9c7b3c3a7/docs/spec/README.md#L3-L24)
already makes linked guides authoritative, distinguishes status tags and says
the scenarios are not executable test evidence. This is not an installed
competing specification.

The remaining risk is scale and copied detail. For example,
[controls.feature, lines 19–46](https://github.com/boburning/pinch64/blob/59e4b081fa5ddfeb5f2522fc3bab04f9c7b3c3a7/docs/spec/controls.feature#L19-L46)
copies control mappings from the player guide. Package details and future
availability also become separate maintained statements. The PR explicitly
relies on updating both guide and scenario manually.

**Recommendation for its existing owner:** compare three options before expanding
the collection: a small curated set of cross-boundary examples; the broad
subordinate summary with demonstrated lookup benefit and measured maintenance;
or no separate scenario collection where the existing guide/test suffices.
Prefer references for volatile tables and status. A structural linter cannot
prove semantic agreement. A Cucumber harness should be justified by useful
behavioral verification, not by the existence of already-written feature files.
Do not create another issue merely to duplicate that PR's decision.

### F8. The task index misses the newly accepted low-cost roadmap route

**Impact: low; straightforward correction.**

[AGENTS.md, lines 25–31](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/AGENTS.md#L25-L31)
and Development already implement #1963's issue-first routine roadmap workflow.
The [task table, lines 28–38](https://github.com/boburning/pinch64/blob/6fc505b290744d75ef6dfa9b2a3dafd95f914d56/docs/README.md#L28-L38)
does not route that task directly. Add one row to the existing index. This is a
navigation omission after a recent change, not a conflicting policy requiring
another planning document.

## Mechanisms that already work

The audit deliberately retained these distinctions and checks:

- `CLAUDE.md` is a five-line import of `AGENTS.md`. Four canonical `.agents`
  skills have byte-identical generated `.claude` mirrors. The existing checker
  and nine tests pass; ordinary files have a documented Windows compatibility
  reason. No provider-specific policy fork was found.
- `docs/README.md:3–10`, `DEVELOPMENT.md:547–562` and `:635–642` already assign
  ownership and separate accepted behavior, metadata and evidence. Expanding
  them into another normative matrix would duplicate a solved problem.
- `docs/compatibility.json` contains 345 content revisions and 449 observations;
  the site has 343 visible entries. These are different entities, not conflicting
  counts. The baseline observations comprise 345 Boots, 63 Gameplay demonstrated,
  34 Title/menu and seven null levels; outcomes are 415 passed and 34 failed.
- The site derives counts, labels, history and provenance from reviewed inputs.
  Its footer distinguishes a page refresh from a retest. The pinned No-Intro DAT,
  reviewed retail subset and runtime hardware defaults serve different purposes.
- The hardware catalog checker verifies correspondence between Rust tables and
  evidence for three memory requirements and six accessory records. Dependency
  documentation already advises against introducing structured sources without
  a demonstrated consumer or repeated drift.
- Cargo manifests, lockfiles, the toolchain file and generated package manifests
  have distinct roles. Release assembly independently checks source, renderer,
  toolkit and PGO provenance. Deriving all acceptance assertions from those same
  inputs would remove useful independent checks.
- Renovate's five-proposal limit, two-per-hour creation rate, three-day routine
  age and no-automerge policy agree with the examined dependency guide. The human
  coordination target of about two active deliveries is a different limit.
- Dated Qt assessments, E20 results and partially accepted native-build proposals
  generally carry explicit historical/proposal boundaries. Keep them. An old
  result is not wrong merely because a later decision differs.

The 88 Markdown files contain about 467,000 whitespace-delimited words.
Architecture has 69,222, Testing 57,477 and the Implementation Plan 26,435.
AGENTS has only 474 and the task index 1,308. This makes section-level navigation
valuable, but does not establish actual token waste or justify a mass split.

## Source-of-truth matrix

This matrix describes the audited architecture and proposed corrections. It is
an audit snapshot, not another maintained registry. “Canonical” is scoped to the
fact being represented; code does not override a requirement merely by behaving
differently, and a test result does not establish a new product promise.

| Information category | Current sources and conflict | Appropriate canonical authority | Permitted representations and synchronization |
| --- | --- | --- | --- |
| Product intent and accepted choice | Decisions, product/implementation guides; F1/F2 missed propagation | Accepted D-record and explicitly incorporated scope; owning guide for durable behavior | Brief linked summaries; reconcile affected active references in the decision delivery |
| Milestone scope and package IDs | Implementation Plan, issue bodies, milestone descriptions | Versioned plan for stable scope/IDs; issue for approved slice refinement within it | Milestone description links the scope; batch formal amendments under existing policy |
| Live status and priority | Project, labels, snapshot, prose; F6 priority uncertainty | Project Status; Priority if deliberately used | Status labels are requests, export is a dated observation; existing workflow/read-back |
| Milestone acceptance | Exit criteria, closed children, milestone open/closed state; F6 ambiguity | Explicit evidence-based milestone disposition against plan exits | Link issue acceptance; never derive acceptance from child counts alone |
| Ownership and dependencies | Assignees, claims, issue relationships | Issue/PR claim for distinct runner; native sub-issue/blocked-by links for relationships | Board views and links; recheck claims before shared edits |
| Slice acceptance | Plan, issue criteria, PR checklists, CI | Owning issue's criteria under accepted contracts, with criterion-scoped evidence/close reason | PR cross-references; merged or superseded is not automatically accepted |
| Machine/host/interface requirements | Architecture, narrower guides, source, tests | Relevant versioned contract for intended obligations | Source implements; independent expectations test; mismatch requires resolution |
| Implemented behavior | Source/configuration, adapter READMEs, root README | Exact source revision and effective configuration for actual behavior | User/tool guides describe it and change with it; summaries link details |
| Verification requirements | Testing, CI, issue criteria | Testing plus applicable contract/criterion | Workflow selects execution; exact run supplies observations, not new acceptance rules |
| Verified behavior | Test logs, PRs/issues, compatibility observations | Build/host/input-scoped evidence and acceptance disposition | Dated summaries preserve limits; new code or page refresh does not retest |
| Shared agent policy | AGENTS, CLAUDE, contributor guide | AGENTS entry point and linked owning policy | Thin provider adapter; no independent provider memory requirements |
| Specialist skills | `.agents`, `.claude`, SKILLS | `.agents` bodies for procedure; linked guides retain policy/commands | Existing generated mirrors and equality check |
| Gherkin examples, if adopted | Proposed #1951, guides, tests | Linked owning guide; examples remain subordinate | Curated examples or justified derived summaries; no automatic evidence claim |
| Research and historical decisions | Audits, experiment register, issue threads, proposals | Original scoped record; accepted D-record determines adoption/supersession | Keep outcomes and failed trials; link current disposition without rewriting history |
| Requested/resolved dependencies | Manifests, lockfiles, dependency prose | Manifests request; locks resolve; toolchain pins compiler | Generated metadata/notices; prose explains adoption/provenance, not another resolver |
| Dependency update policy/queue | DEPENDENCIES, Renovate, dashboard/PRs | Guide for policy; config for executable behavior; dashboard/PRs for queue | Reviewed policy/config changes together; no second queue |
| CI and merge | DEVELOPMENT, workflows, ruleset, run/review records | Accepted policy plus ruleset; workflow owns commands; runs/reviews own results | Existing Required/guarded merge path; candidate policy cannot exempt itself |
| Build features and constants | Cargo/source, build scripts, package assertions, prose | Source/config for implemented values; accepted contract for intended defaults | Generate reports where mechanical; retain independent boundary assertions |
| Hardware defaults and provenance | Rust tables, HARDWARE_RESEARCH, catalog check | Runtime tables for selections; research records for accepted evidence | Existing fingerprints/key checks; no universal game database |
| Catalog identity and browsing | DAT/manifest, retail JSON, aliases | Pinned DAT for identities; reviewed subset for browsing | Generated search/counts; fingerprint changes invalidate stale associations |
| Compatibility and public promises | Inventory, Testing, site; F4/F5 | Testing for qualification, inventory for cleared observations/advice | Generator derives labels; reject unknown levels; resolve Playable meaning before promotion |
| Candidate/release recipe | Workflows/tools, guide, issue #10; F3 stale instruction | Accepted recipe in workflow/tools, linked adoption PR | Generated manifests and source receipts; issue records historical disposition |
| Published availability and matching docs | GitHub Releases, site, release notes | Published assets/labels/notes for availability; version-matched source for guidance | Site consumes fresh release snapshot; publication is separate from qualification |
| Wiki/Discussions/community input | Disabled at audit; repository help routes | Reviewed repository guides for durable guidance; issues for accepted work | Conversations can supply evidence, not silently alter policy |
| Generated outputs and caches | Site, snapshots, headers, manifests | Declared input plus generator/revision for derivation | Mark generated, validate/rebuild, retain provenance; caches are not authority |

## Target information architecture

Keep the existing destinations. Make their boundaries dependable:

1. **Accepted intent:** the decision record, relevant subsystem guide and stable
   milestone scope state what is required and why. A proposal stays a proposal
   until accepted through the existing authority rule.
2. **Implementation:** source, configuration and build manifests establish what
   an exact revision actually does. A discrepancy is investigated rather than
   resolved by automatically rewriting either code or requirements.
3. **Verification:** independent expectations and an actual scoped run establish
   which requirements were demonstrated. Retain build, host, content, scenario,
   result and limitations. CI, feature acceptance and release qualification are
   separate claims.
4. **History:** original experiments and decision rationale remain tied to their
   inputs. Supersession changes their applicability, not what was observed.
5. **Work coordination and presentation:** Issues/Project record ownership,
   dependencies and live disposition. READMEs, skills, examples and the website
   route or render the appropriate owner. They do not independently redefine it.

There is no useful total order such as “code beats docs beats issues.” The
question determines the authority. An accepted decision can constrain a new
implementation; the implementation can expose an unmet requirement; independent
evidence can challenge the assumption behind that decision. A later proposal
does not win merely because it is newer.

For concurrent runners, retain the existing short claim/current-work model.
Reread before a whole-body issue edit, make the narrowest change, preserve other
criteria and evidence, and read back the result. Use native relationship fields
and status requests rather than prose copies. An issue API read/update is not a
transactional lock; coordinate a shared body editor when several deliveries
interact. Missing Project access leaves a disclosed observation gap, not license
to invent the field or duplicate it elsewhere.

## Research basis, applicability and cost

The principles below are established practitioner or project practices. The
specific Pinch64 choices and measurements are recommendations from this audit,
not claims that the sources prescribe this repository layout.

| Practice and primary source | Application here | Cost, tradeoff and limit |
| --- | --- | --- |
| [DRY: knowledge and intent](https://media.pragprog.com/titles/tpp20/dry.pdf) | Repair independently maintained instructions for the same decision; generate deterministic representations | Small references/checks first. Similar text or code can represent independent knowledge. Keep independent test oracles and useful caches/summaries. |
| [Google: documentation owners and canonical sources](https://abseil.io/resources/swe-book/html/ch10.html) | Retain existing owner guides and review changed guidance with code | Uses existing PR workflow. Historical designs need status, not permanent synchronization as current implementation. Do not copy Google's organizational machinery. |
| [GitHub Projects practices](https://docs.github.com/en/issues/planning-and-tracking-with-projects/learning-about-projects/best-practices-for-projects) | One owner per field, native relationships, views over the same data | Prefer existing automation. A closed-to-Done capability is not proof of feature acceptance; unused fields should not create busywork. |
| [Nygard ADRs](https://cognitect.com/blog/2011/11/15/documenting-architecture-decisions) | Retain rationale and explicit accepted/superseded status, including D30/D33 | Bounded entries and links suffice. A new ADR directory or file-per-decision migration has no demonstrated return here. |
| [Diátaxis](https://diataxis.fr/) and its [incremental workflow](https://diataxis.fr/how-to-use-diataxis/) | Improve the task/reference/explanation distinction where readers struggle | Fix local content first. The framework itself discourages imposing a complete top-down structure or empty four-part scaffold. |
| [Write the Docs: docs as code](https://www.writethedocs.org/guide/docs-as-code/) | Keep versioning, review, issue tracking and relevant checks | Most is already present. It does not require a new documentation stack or unrelated native tests for every prose edit. |
| [NASA SWE-051](https://swehb.nasa.gov/spaces/SWEHBVD/pages/102695426/SWE-051%2B-%2BSoftware%2BRequirements%2BAnalysis) | Check clarity, consistency, feasibility and verification at consequential requirement boundaries | Reuse current reviews and issue links. Its small-project guidance permits consolidation; NASA compliance, tools and staffing are not Pinch64 requirements. |
| [NASA SWE-194](https://swehb.nasa.gov/spaces/SWEHBVD/pages/102695529/SWE-194%2B-%2BDelivery%2BRequirements%2BVerification) | Relate delivery-specific requirements to verified or explicitly dispositioned outcomes | Existing acceptance records can do this. Future roadmap scope need not all be delivered; disposition requires authority and is not a test pass. |
| [AGENTS.md format](https://agents.md/) | Preserve a predictable shared agent entry and thin provider adapters | Current mirrors already address client/Windows differences. More nested instruction files add precedence boundaries; add them only for an actual local need. |
| [OpenGitOps principles](https://opengitops.dev/) | Distinguish declared inputs from observed state in generation/reconciliation | Useful analogy for current automation. Do not build a continuous controller for prose or treat a committed declaration as proof of deployed behavior. |
| [Cucumber BDD](https://cucumber.io/docs/bdd/) and [myths](https://cucumber.io/docs/bdd/myths/) | Use examples to resolve concrete behavior questions; automate useful boundaries | Scenario syntax/status tags do not establish BDD or verification. A broad retrospective summary must earn its manual maintenance cost; no harness solely to justify the summary. |

### Actual mature-project mechanisms inspected

| Project and pinned primary evidence | Observed mechanism | Adaptation and limit |
| --- | --- | --- |
| [Rust RFC process](https://github.com/rust-lang/rfcs/blob/master/README.md#the-rfc-life-cycle) and [rustc-dev-guide CI at 20b304cc](https://github.com/rust-lang/rustc-dev-guide/blob/20b304cc79992f6533bfd0342d5555c6b4294afb/.github/workflows/ci.yml#L69-L98) | Accepted RFCs have separate implementation tracking; acceptance implies neither priority nor implementation. Documentation source builds into a published site. | Preserve intent/implementation distinction and generated publication. No new RFC repository, committee or recurring reporting service is needed. |
| [LLVM docs workflow at 48bb2927](https://github.com/llvm/llvm-project/blob/48bb29276c3a7e05e229688869d22f93e810cd42/.github/workflows/docs.yml#L65-L110) and [release documentation](https://github.com/llvm/llvm-project/blob/48bb29276c3a7e05e229688869d22f93e810cd42/.github/workflows/release-documentation.yml#L110-L147) | Selects affected documentation subprojects and separately builds requested release documentation. | Keep validation tied to affected consumers and guides matched to released bytes. LLVM's build matrix and tooling scale are unnecessary here. |
| [Kubernetes KEP metadata at f14d7a29](https://github.com/kubernetes/enhancements/blob/f14d7a29aef265cbe175e3fc7108366015163004/keps/NNNN-kep-template/kep.yaml) and [metadata test](https://github.com/kubernetes/enhancements/blob/f14d7a29aef265cbe175e3fc7108366015163004/test/metadata_test.go) | Distinguishes proposal status, maturity and milestones; validates structured metadata. | Check actual required fields while separating acceptance states. Do not import the extensive KEP template, readiness bureaucracy or a parallel YAML requirements catalog. |
| [Dolphin version generation at 232654f2](https://github.com/dolphin-emu/dolphin/blob/232654f2b72d27f84bd72951233a5c822f126ee2/CMake/ScmRevGen.cmake#L4-L74) | Shared Git/version inputs generate C++, macOS and Flatpak representations with defined missing-Git behavior. | Supports Pinch64's existing provenance generation. Generation still needs explicit inputs, consumer wiring and archive fallback; it does not eliminate release decisions. |
| [PPSSPP compatibility loading at 6b88fce2](https://github.com/hrydgard/ppsspp/blob/6b88fce24877c1cbb3f2edca38ee6a41e4fc0ac5/Core/Compatibility.cpp#L43-L94) | Loads shipped configuration before an explicitly ordered user override and records loaded files. | Several layers can have clear authority. Runtime workarounds are not evidence of playability and should not replace Pinch64's observation inventory. |

## Prioritized remediation and prevention

| Priority | Action and owner | Risk / effort | Expected maintenance saving and verification |
| --- | --- | --- | --- |
| P1 | Reconcile E20/D33 and D32 summaries in existing guides; #1966 | Low implementation effort; consequential wording needs independent high review | Removes contradictory entry points. Check each affected old ID/direction and preserve historical/adoption conditions. |
| P1 | Repair #10's PGO disposition; #1966 | Low; narrow live-body edit | Removes repeated rediscovery of a resolved distribution decision. Fresh read, exact replacement, read-back completed. |
| P2 | Reject unknown compatibility levels; existing site validator | Low code scope; validation integrity requires review | Catches a demonstrated failure mechanically. Real inventory and existing site suite still pass; typo regression fails on old behavior. |
| P2 | Resolve Playable's complete promise; #1967 under #39 | Small implementation after a semantic decision | Prevents ambiguous first promotion. Test review with full-speed, sub-real-time and snapshot-only examples. |
| P2 | Resolve priority/milestone signals; #1968 | Small tracking task; owner/evidence decision needed | Eliminates inference from null fields and issue counts. Verify actual field configuration and milestone disposition. |
| P2 | Evaluate scenario collection's marginal value; existing #1951 | Potentially moderate scope; do not silently rewrite another owner's PR | Compare lookup errors/time and edits needed for representative requirement changes before expanding copied detail. |
| P3 | Add the issue-first route and focused propagation guidance; #1966 | Small, using current index/workflow | Routine roadmap work remains an issue/Project edit. Decision changes search active references without creating a registry. |
| Conditional | Split a large guide or add further generation only after repeated discovery/drift evidence | Potentially substantial migration and ongoing generator cost | Require demonstrated lookup/maintenance improvement, preserve stable links, and remove the obsolete independently maintained representation. |

The bounded prevention change is a short addition to the existing change workflow:
search the decision ID and old direction, reconcile affected active entry points,
and retain history as history. Use existing mirror, catalog, inventory and release
checks. No new CI workflow, dependency, service, periodic scan, policy file or
universal schema is needed for the observed defects.

Do not generate independent expected hardware behavior from the implementation
being tested. Do not enforce semantic freshness by modification date, because a
stable old contract may be correct and a recently edited summary may be wrong.
Do not require a document merely because a framework has a category for it.

## Independent challenge

The separate investigations rejected several tempting but unsupported findings:

- Matching generated skills are intentional derived copies, not provider drift.
- Different game/revision/observation counts represent different entities.
- Historical Qt and E20 records should not be rewritten to match today's choice.
- #1951 already disclaims authority and test evidence; the remaining question is
  usefulness versus synchronization cost, not an assumed takeover of requirements.
- All-null Size does not imply missing work, and all-closed children do not prove
  milestone acceptance. The export's Priority nulls require interpretation.
- A PR's older note about an “End anyway” label was not promoted to a finding:
  the audited source/guide already use the current End session wording.
- Large documents and long issue threads establish concentration, not measured
  token waste. Targeted navigation may solve more than splitting files.

The audit investigators contributed recommendations, so they do not substitute
for the fresh non-writing reviewer required for the resulting patch. The exact
candidate's review, repairs, Required CI and integration result belong in its PR
under the accepted target-branch policy.

## Success criteria and observed checks

For the bounded correction set:

1. Product roadmap, D30 deep link and architecture tradeoff entry points agree
   with D33/D32; no active instruction selects superseded E20 checkpoints.
2. Historical results and D30 adoption obligations remain intact.
3. The owning performance issue identifies the accepted PGO disposition without
   changing installed-player acceptance.
4. Every real compatibility record passes; unknown level spellings fail with a
   useful field/observation diagnostic; null still means no established level.
5. A routine roadmap task reaches the issue-first procedure directly from the
   existing index. No new authority document or synchronization service is added.

For follow-through, #1967 must resolve the complete Playable meaning before a
promotion. #1968 must make the audited planning signals explicit. #1951 should
record the selected scope and evidence for keeping any broad manual summary.
These remain separate outcomes rather than hidden requirements for every PR.

Use a small before/after sample on the next three consequential decision changes:
can another runner identify the governing section, current slice and evidence
without contradictory instructions; how many independently maintained summaries
need edits; and how many reads/words are needed to resolve the task? Target zero
unresolved contradictions in affected active entry points and no increase in
manually maintained policy surfaces. Record actual lookup effort before claiming
token or time savings. This is a bounded evaluation, not a new permanent metric
pipeline or review quota.

Observed local checks during the audit:

- Generated skills: four valid mirrors; nine regression tests passed.
- Relative Markdown links at baseline: 88 files, 2,286 links, zero missing local
  paths/anchors under the checker heuristic. External reachability and semantic
  agreement are separate checks.
- Site generator: 82 baseline tests passed; 83 passed with the typo regression
  and recognized-level validation.
- Catalog tools: 26 tests passed; live hardware-table/evidence consistency passed.
- Examined direct-dependency version table entries matched the committed lock;
  this was not a registry freshness audit.
- Live #10 correction was read back with all other body text preserved. A fresh
  Project export at `2026-12-24T20:17:42.964892+00:00` showed #1966 In progress and
  #1967/#1968 Backlog.

No emulator behavior, renderer, release publication or hardware qualification was
changed by these corrections. Subsequent delivery status remains in #1966 and
its PR, rather than being independently maintained in this dated report.
