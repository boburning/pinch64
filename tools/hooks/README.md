# Optional local development hooks

These optional hooks give advice in local Codex and Git. Normal development,
[review and CI](../../docs/DEVELOPMENT.md#independent-review) work without them.
They never fetch, publish, approve permissions, start CI watches or establish
acceptance. A warning does **not** prevent a tool, commit or push. Check staged
and outgoing files yourself before publishing.

## Setup

Use Python 3.9+, Git 2.31+ and a trusted, conventional non-bare checkout.
The hooks are ready for everyday advisory use on Linux. Native macOS
verification remains open in [#1388](https://github.com/boburning/pinch64/issues/1388).
Windows activation is disabled. This guide covers local Codex and Git only.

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
in the main checkout and installs the selected Git wrappers in the common
hooks directory. Codex installation also creates an executable
`pinch64-hooks` in the common Git directory for explicit local commands. Existing hook files or a custom Git hooks path need manual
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

Status and doctor verify installed files, executable permissions and Git’s effective hook paths. The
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
records and cancellation markers, including linked worktrees. Stop active
sessions and runners first. Versioned
archives remain in the private state directory after removal.

## Handoffs and checks

Startup reports checkout type, local branch and change counts. Upstream
counts can be stale. Verify current ownership, issue and PR state separately.
Use the installed launcher from **any checkout**, especially a linked
checkout at an older revision. It uses the same reviewed archive as the
hooks. It accepts `CODEX_THREAD_ID` or an explicit `--session ID`.
Save a single line of JSON on stdin to **replace** the optional notes.

```sh
hooks="$(git rev-parse --path-format=absolute --git-common-dir)/pinch64-hooks"
printf '%s\n' '{"objective":"Reproduce mismatch","next":"Compare first differing register"}' |
  "$hooks" checkpoint
"$hooks" checkpoint --show
"$hooks" checkpoint --clear
```

The checkout’s `tools/hooks/run.py` and `manage.py checkpoint` are also
usable when they match the installation. No update rewrites old working
trees. Old scripts may still display obsolete successes and cannot observe
new cancellations. The current reader imports validated legacy notes for
that checkout and retires old process verdicts. Subsequent writes by old
scripts use separate files. Finish old processes before upgrading. Use a
current manager for installation changes and diagnostics.

`checkpoint --clear` removes notes, activity and completed history in that
checkout. It preserves unfinished processes and session cancellation.
Avoid clearing while a check is running.

Allowed string fields are `issue`, `pr`, `objective`, `acceptance`, `resources`,
`hypothesis`, `rejected`, `findings` and `next`. Keep the serialized record within
1,400 characters. **Notes and branch names can enter model context.** Never
include private material, commands from untrusted sources or credentials.
Hooks do not read transcripts or save prompts, terminal output or agent reports.
The startup summary is capped at 2 KiB. Records expire on startup after 30
inactive days. Startup, fork, clear and compaction restore the current
orientation. Fork and clear reset the local handoff. On resume, the hook
can skip unchanged sections after a recorded close. It compares hashes of
those sections and only file metadata (hashed device/inode and size) for a
local session file under Codex home. It never opens that file. Missing
metadata, a changed file identity or a shorter file triggers full recovery.
This is a heuristic. Rewritten history of equal or greater size can escape
detection. Use `"$hooks" checkpoint --show` for explicit recovery.

Invalid checkpoints are left intact. Inspect the owner-only state directory
before recovering or removing a malformed record. Doctor checks installation
health, not session content.

### Process evidence

Direct commands always have **unknown** verification outcomes. A tool event
may suggest a failure or interruption. Neither exit metadata nor printed
output establishes a successful check. Inspect the command result yourself.

For a local record of an actual process exit, use the explicit runner. It
runs the supplied argument vector and forwards terminal streams unchanged.
It needs write access to private state. If unavailable, run the original
command and assess the output directly.

```sh
hooks="$(git rev-parse --path-format=absolute --git-common-dir)/pinch64-hooks"
"$hooks" run -- cargo fmt --all -- --check
"$hooks" run -- python3 -I -B -m unittest discover -s tools/hooks
```

Recognized commands include common Cargo test, Clippy and formatting checks,
Python unittest, skill maintenance, the CI waiter and headless case runs.
A negative control requires inspection of its expected mismatch. Keep one
[CI wait](../../docs/DEVELOPMENT.md#wait-for-ci) per head with the owner.
Each runner generates a unique execution ID. `checkpoint --show` lists
`runs` with their category, starting fingerprint, timestamps, status and
actual `exit_code` when available. Only the runner writes its own exit.
Concurrent invocations remain separate even for identical commands. History
retains the last 48 completions plus unfinished runs. Retirement of older
or legacy evidence is explicit. Old command-based verdicts are discarded
on upgrade. A single exit code cannot establish coverage or supersede a
different invocation.

Codex does not give the runner a unique tool-call identity. **All process
results are standalone.** Never use them to clear a turn. On Interrupt
or SessionEnd, a new cancellation marker is published under the clone lock
for the thread across **all linked checkouts**. Each checkout reconciles
that marker when it next reads its record, including before runner registration,
completion and checkpoint display. Raw files can lag until then. Processes
unfinished at cancellation remain interrupted even if their exit arrives later.
A process registering later carries `after_cancel`, including genuine new
checks. Only the cancellation marker is shared. Notes, fingerprints and
process exits stay checkout-local. Separate threads and clones are independent.

Delivery is best effort. The marker expires after 30 days when no retained
checkout record for that thread remains. An expired or purged session cannot
identify a delayed process. Inspect timing and exit codes manually.

A change to Git status or tracked or untracked file metadata observed by
the hooks or `checkpoint --show` can make a run stale permanently. Restoring
files cannot refresh a stale observation. Ignored inputs, toolchain changes
and unobserved edits need manual assessment. No hook starts tests.

Stop provides hints only. It never requests automatic continuation. The
legacy `--continue-once` argument emits a warning and runs the command once.
Replayed tool events can repeat hints but cannot register or finish a run.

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
Shell advice covers literal operations and a limited set of add options.
Unsupported flags, expansions and ambiguous syntax can yield a manual
review hint. Shell aliases, compound operations, other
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

## Verification and maintenance

Use the hooks during ordinary development without counting sessions or
filing routine reports. Report reproducible problems as they arise, using
synthetic examples and omitting private data.

For changes to native events such as compaction, interruption or delegation,
verify the affected behavior in the client. The `Required` CI check runs this
offline regression suite.

```sh
python3 -I -B -m unittest discover -s tools/hooks
```

For a timing smoke check, clone locally, install both integrations in a
disposable state root and stage a tiny formatted Rust file. Time 20 fresh
processes per event using the generated commands and synthetic event JSON.
For Stop, precede each run with a patch event. For pre-push supply one update
covering the last five commits. Include process startup and use nearest rank
for the 95th percentile.

| Check | p95 target (ms) |
| --- | ---: |
| SessionStart | 500 |
| PreToolUse for Git status | 100 |
| PreCompact | 250 |
| Stop after patch | 500 |
| Pre-commit | 2000 |
| Pre-push | 10000 |

Keep all hooks advisory. Any proposal to block an operation needs a separate
decision and independent review of the specific rule, with evidence of zero
false denials in replay and ordinary use. Keep essential instructions
available to developers without hooks.
