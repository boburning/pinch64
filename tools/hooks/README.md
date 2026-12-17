# Optional local development hooks

These hooks are an advisory pilot for local Codex and Git. Normal development,
[review and CI](../../docs/DEVELOPMENT.md#independent-review) work without them.
They never fetch, publish, approve permissions, start CI watches or establish
acceptance. A warning does **not** prevent a tool, commit or push. Check staged
and outgoing files yourself before publishing.

## Setup

Use Python 3.9+, Git 2.31+ and a trusted, conventional non-bare checkout.
Linux has local CLI evidence below. macOS needs native qualification.
Windows activation is disabled. Cloud orchestration and other agent clients
are outside this pilot.

Review the sources and [Codex hook behavior](https://learn.chatgpt.com/docs/hooks)
before installing. Run from the repository root. Select either or both integrations.

```sh
python3 -I tools/hooks/manage.py doctor
python3 -I tools/hooks/manage.py install --codex
python3 -I tools/hooks/manage.py install --git
python3 -I tools/hooks/manage.py status
```

Installation affects the clone and its linked worktrees. It writes a private
content-addressed Python archive, generates an ignored `.codex/hooks.json`
in the main checkout and installs the selected wrappers in the common Git
hooks directory. Existing hook files or a custom Git hooks path need manual
reconciliation. No global configuration is changed. Keep the interpreter,
state location and checkout stable. Use the same trusted absolute
`XDG_STATE_HOME` across sessions, outside any checkout. Defaults are
`~/.local/state` on Linux and `~/Library/Application Support` on macOS.
The account owning that directory can change the installed code. Protect it
like any local executable.

Restart Codex in a trusted project. Review the exact commands with `/hooks`.
Confirm the intended sources are present once and trusted, including when
starting inside a linked worktree. Git checks out `.codex/.gitignore` so
Codex can discover the main checkout's hooks without copying the generated
configuration. For older revisions or sparse checkouts missing that directory,
run `mkdir -p .codex` at the worktree root before starting Codex.

The manager checks file integrity. The
client owns trust and can skip changed definitions. No approval applies to
future code automatically.

```sh
python3 -I tools/hooks/manage.py update
python3 -I tools/hooks/manage.py rollback
python3 -I tools/hooks/manage.py uninstall
python3 -I tools/hooks/manage.py purge
```

Review source changes before updating. Repeat trust review after any change.
Updates replace individual files atomically and restore previous files on a
handled failure. Rollback selects the preceding distinct installation.
Uninstall removes the owned entrypoints. Locally edited files are preserved
and must be reconciled first. Purge separately deletes this clone's session
records, including linked worktrees. Stop active sessions first. Versioned
archives remain in the private state directory after removal.

## Handoffs and checks

Startup reports checkout type, local branch and change counts. Upstream
counts can be stale. Verify current ownership, issue and PR state separately.
The manager uses `CODEX_THREAD_ID` or an explicit `--session ID`.
Save a single line of JSON on stdin to **replace** the optional notes.

```sh
printf '%s\n' '{"objective":"Reproduce mismatch","next":"Compare first differing register"}' |
  python3 -I tools/hooks/manage.py checkpoint
python3 -I tools/hooks/manage.py checkpoint --show
python3 -I tools/hooks/manage.py checkpoint --clear
```

Allowed string fields are `issue`, `pr`, `objective`, `acceptance`, `resources`,
`hypothesis`, `rejected`, `findings` and `next`. Keep the serialized record within
1,400 characters. **Notes and branch names can enter model context.** Never
include private material, commands from untrusted sources or credentials.
Hooks do not read transcripts or save prompts, terminal output or agent reports.
The startup summary is capped at 2 KiB. Records expire on startup after 30
inactive days. Compaction records a candidate fingerprint and restores context
through the next SessionStart. Fork and clear start with fresh records.
On resume, only changed parts of previously supplied context are added.
This assumes the client replays earlier context. Use `checkpoint --show`
if the resumed history is incomplete. Interrupt and session end are best
effort. A surviving runner records its later exit under `process_status`
while the interrupted observation stays interrupted.

Structured tool results can supply an integer exit code. A live process ID
alongside an exit code, conflicting or malformed status fields and plain
terminal text (even JSON printed by a command) leave the result unknown.
Direct observations match checkout, session, command, turn and tool call.
Only running observations accept completion. Use a fresh call for a rerun.
Records keep 48 latest command entries and deduplicate 96 recent starts.
This assumes unique call IDs within a turn and timely event delivery.
The tested Linux CLI supplies text for direct commands even when its client
UI knows the exit status. Hooks never rewrite commands to obtain it. Use
the explicit runner when a check needs a reliable process result. It runs the exact argument vector,
forwards the terminal streams and records only metadata locally. It needs
write access to the private state location. If unavailable, run the original
command and assess the output directly.

```sh
python3 -I tools/hooks/run.py -- cargo fmt --all -- --check
python3 -I tools/hooks/run.py -- python3 -I -B -m unittest discover -s tools/hooks
```

Recognized commands include common Cargo test, Clippy and formatting checks,
Python unittest, skill maintenance, the CI waiter and headless case runs.
A negative control requires inspection of its expected mismatch. Keep one
[CI wait](../../docs/DEVELOPMENT.md#wait-for-ci) per head with the owner.
A process exit code alone cannot establish coverage. Plain text remains
unknown. Changes to local Git status or file metadata can invalidate results.
Each execution keeps its original fingerprint. Once a difference is observed,
even through `checkpoint --show`, the result stays stale until a fresh run.
`previous_status` is historical. Rerun checks recorded by older observers.
Ignored files, toolchain/environment changes, arbitrary shell edits and other
unobserved inputs require manual assessment. No hook starts a test suite.

Stop gives advisory feedback on observed checks or patch activity. Only use
`run.py --continue-once -- ...` in an active implementation turn when one
additional attempt is appropriate. Invoke the runner from the root with the exact
relative path above. Both tool events must match the invocation in the same
turn. A current failed explicit check after a
patch can then request one continuation. Avoid this option for investigations,
planned pauses, known blockers or expected failures. Plan mode, CI waits,
the known mismatch control and already continued turns are excluded.
Subagent hints use supplied role names. Reviewer and code-review profiles
receive non-writing guidance. If the client only provides a generic role,
the guidance is conditional on the actual assignment. No hook infers a
reviewer's identity from a conversation. Report headings such as Checks and
Blockers help identify gaps. They never prove independence or approval.

## Protection coverage

PreToolUse recognizes common Git operations, simple file commands and patch
paths. Simple command chains are checked individually. Copy and move
checks include sources. Quoted operators are arguments. Git add dry runs skip
staging advice, but actual output redirections still get checked.
For bulk staging, Git lists modified and untracked
candidate names within the requested scope. Only exact public fixture paths
are opened to check their worktree bytes and mode before staging. Git hooks
still inspect the staged and outgoing objects independently. A save already
renamed to an ordinary extension cannot be identified by name alone.

Routine shell reads such as `git status` skip repository discovery and
state access. Commands with shell operators still take the inspection path.
Shell parsing is partial. Shell aliases, compound operations, other
clients and tools outside the hook path can evade detection. Use normal
sandboxing and keep private inputs outside development paths.

Pre-commit inspects index objects, including partially staged Rust files.
Rust formatting uses rustfmt on stdin with the workspace edition. The full
Cargo formatting check remains authoritative. Pre-push checks reachable
outgoing changes including intermediate commits, even for multiple refs.
New refs or missing bases trigger a scan of available local history. Shallow
clones and timeouts can leave checks incomplete. Private path detection uses
known names, directories and extensions. It cannot recognize arbitrary
renamed data or secrets embedded in source. Public image exceptions require
reviewed exact paths, modes and SHA-256 digests in `protection.py`.

## Verification and rollout

```sh
python3 -I -B -m unittest discover -s tools/hooks
```

On Ubuntu 24.04 with Python 3.12.3, Git 2.43 and Codex CLI 0.178.0-alpha.5,
a disposable profile discovered ten untrusted project definitions. After
review, a loopback mock Responses endpoint drove 20 paired CLI runs, four
each for status, direct unittest, wrapped passing and failing unittests, and
diff checking. Enabled runs delivered startup context and isolated final
records. Plain terminal text stayed unknown. Disabled controls ran the same
underlying commands. Median wall time was 570 ms enabled and 356 ms disabled.
These synthetic runs measure client integration only.

For a timing smoke check, clone locally, install both integrations in a
disposable state root and stage a tiny formatted Rust file. Time 20 fresh
processes per event using the generated commands and synthetic event JSON.
For Stop, precede each run with a patch event. For pre-push supply one update
covering the last five commits. Linux measurements at the qualification slice
include process startup. The 95th percentile uses nearest rank.

| Check | Median ms | p95 ms | Pilot target ms |
| --- | ---: | ---: | ---: |
| SessionStart | 130 | 133 | 500 |
| PreToolUse for Git status | 35 | 36 | 100 |
| PreCompact | 129 | 132 | 250 |
| Stop after patch | 232 | 238 | 500 |
| Pre-commit | 57 | 59 | 2000 |
| Pre-push | 51 | 54 | 10000 |

Keep protections advisory pending [#1388](https://github.com/boburning/pinch64/issues/1388).
Compare at least 20 real development sessions with baseline work across docs,
Rust fixes, interrupted investigations, linked worktrees, delegation, failed
checks and synthetic private staging. Record aggregate overhead, repeated
discovery, missed checks, false alarms, recovery quality and friction manually.
Verify native compaction, interruption, delegation and host behavior separately.
Require zero false denials in replay and pilot before proposing narrowly scoped
enforcement for independent review. Keep essential instructions available
to developers without hooks.
