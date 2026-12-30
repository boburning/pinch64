# Public site

[The public site](https://boburning.github.io/pinch64/) publishes compatibility
evidence and links to approved packages. [#1101](https://github.com/boburning/pinch64/issues/1101)
authorizes automatic documentation deployment. Software publication stays
with the release owner.

## Delivery ownership

The [product roadmap](../../docs/PRODUCT_ROADMAP.md#public-presence-and-release-delivery)
owns the triggers for future work. M5-02 [#39](https://github.com/boburning/pinch64/issues/39)
owns evidence and release traceability. [#1242](https://github.com/boburning/pinch64/issues/1242)
tracks presentation checks. M5-05 [#41](https://github.com/boburning/pinch64/issues/41)
owns release handoff using M4-09 [#370](https://github.com/boburning/pinch64/issues/370)'s
installed player journey. Site improvements add no beta prerequisite.

## Sources and evidence

Record a retest once in the PR that establishes it. The generator rebuilds
the page, counts, labels, links and dated history from those inputs.

| When | Who changes what |
| --- | --- |
| New test or retest | The tester adds cleared evidence to [docs/compatibility.json](../../docs/compatibility.json) under the tested revision. Keep older observations and their IDs. Remove a matching [Not tried yet](../../site/not-tried.json) entry in that PR. This optional list can stay empty. |
| Unattended survey | The tester runs the [survey merge](../bench/README.md#survey-a-private-collection) with its evidence link and reviews the diff. Keep images, paths and unsettled runs private. The site generates a description only for entries backed entirely by surveys. A survey proves at most boot. |
| New or changed player claim, contrary result or changed default | The author and reviewer check the affected summary, setup, players, saves and ending against the [evidence rules](../../docs/TESTING.md#compatibility-evidence-levels). Write player advice in the inventory. Explain changed claims with the relevant IDs in the PR. |
| Stage, target, policy, navigation or link destination changes | The site maintainer updates the affected text or link in [site/index.html](../../site/index.html) or [the Rust builder](../../crates/pinch64-site/src). Keep the approved public Pinch64 visual tokens and text wordmark across the [Slint transition](../../docs/SLINT_MIGRATION.md#future-roadmap-work). Leave private art out. |
| Presentation or filtering defect | The site maintainer fixes the template, style, script or generator and checks the affected behavior using [local verification](#local-verification). |
| Package or channel changes | The release owner updates [assets, labels and notes](#application-download-labels) on GitHub Releases. The site selects the corresponding build or download action. |
| Ordinary code change, issue closure, Project #3 update or guide edit at a stable URL | Update only the source of that information. These changes need no separate website edit or manual refresh. |

Link current development work to Issues and Project #3. Any derived progress
summary must name its source and observation date, separate accepted outcomes
from other closure reasons and preserve unknowns. A Done count is a count of
closed cards, not proof of features or milestone acceptance. Keep strategic
narrative in its owning guide and compatibility/release claims on the evidence
path above; a tracking report cannot establish those claims.

### Review a player answer

Write a self-contained platform note for each tested edition and setup.
Its `sources` identify the revision. Use the platform named by the
observation when present. A survey cannot support a platform note,
player count or successful save. A filtered answer must match the edition,
platform and status together, even when a different platform earned the
title's headline. Count each visible entry once. Keep the other tests
available for context.

Never enter a `label`. A reviewed problem takes precedence on that setup.
Otherwise the generator prefers Playable on defaults, Playable with a
setting, Played to the end, then Early test only. The title leads with
the strongest qualifying result across setups, then Known problem or
Early test only. An ending alone establishes no speed claim. For Playable,
check its measured speed, sound, save after a cold start and limits against the
[full definition](../../docs/TESTING.md#compatibility-evidence-levels). The
generator can't check speed or sound, so say in the PR where the evidence
shows them. Cite the same interactive run for the platform, players,
working save (or nothing to save) and any required setting.

A failed or timed-out recheck can challenge a qualifying result even when
omitted from the summary. Review direct comparisons and matching scenarios
on the same edition and platform. A later pass with different settings,
host, CPU or memory size cannot clear the original failure. A timeout alone
cannot establish a problem. For a confirmed problem, cite the failure and mark
`problem: true`. When a qualifying result exists on that setup, the
failure must be at least as recent as the newest qualifying result. Supply
`tested_at` for both. Compare times only when both have them. If the results
differ because of objectives or settings, cite both in the platform note
and a `before_you_start` caution or setting explaining the difference.

Preserve both observations and leave missing dates unknown. Date the
verdict from supporting evidence. Show a later dated check separately.
When a game has dated checks, History lists them newest first, counts
undated checks separately and links
opposite outcomes via `compared_with`.

## Application download labels

Follow the [preview criteria](../../docs/IMPLEMENTATION_PLAN.md#december-15-audit-follow-through)
and [candidate and release scope](../package/README.md#candidate-and-release-scope). Candidate
tags only rehearse builds. Before publication, attach the approved application
assets and give each a GitHub release **label** starting with
`Pinch64 package: ` and a clear description of target, architecture and type,
for example `Pinch64 package: Linux x86-64 libretro core`. Keep that prefix
off source, symbols, logs and checksum files. In the release notes provide
or link to source, notices, requirements, limitations, trusted digests and
version-matched [player guidance](../package/PLAYER.md).

Within an eligible release, Windows ZIP and Linux AppImage lead the
standalone choices. The Linux archive stays visible as the option that
runs without FUSE. Each says how to start it, and the section links the
[player guide](../package/PLAYER.md) at the release's own tag. Libretro
cores have their own section for frontend users. Labels and filenames
organize packages only after approval; familiar filenames never supply
approval. Historical labels and names remain usable, and other approved
formats remain in a secondary group. Clearly named source,
runtime-source, symbol, log and checksum files cannot become application
downloads, even if they receive a package label by mistake.

Missing platform downloads are stated explicitly. Never fill a missing
platform with an asset from a different release. File details retain the
exact name and available digest without crowding the initial choice.
Release notes and their source links stay accessible through **All releases
on GitHub**, including when no application package is approved.

Each channel shows its newest published `v`-tagged release with an eligible
uploaded, nonempty package. Other releases, such as the players' Qt sources,
are ignored. Stable leads and preview remains separate. Drafts and
tags alone cannot supply downloads. With no package, the site offers the
source build. A newer release without packages can leave an older one
visible with a warning. **A label is continuing approval.** Before a
withdrawal, review older fallbacks and remove obsolete labels. Take unsafe
bytes down at the source immediately, even if the site is stale.

After [publication](#publication-and-recovery), follow the public link and
check the channel, target and version. The site displays a SHA-256 digest
when GitHub provides one. Verify the downloaded bytes against the approved
digest even when the API supplies none. For each new or changed package,
repeat extraction, first launch, controls, sound, save, quit, reopen,
profile backup and recovery on each advertised target.
For a notes-only edit, verify the guidance and destination.

## No-Intro release catalog

The [local build](#local-verification) generates [the release catalog](https://boburning.github.io/pinch64/catalog.html)
and [CSV](https://boburning.github.io/pinch64/n64.csv) alongside the compatibility
page. Both pages recognize a full archive name or the actual DAT filename,
including any extra tags. Ambiguous exact names stop the build. Partial
searches still match related titles. Use `#0351` to find a specific archive
in the catalog. The static list and test links work without JavaScript.

Each row represents one archive in the selected BigEndian export, including
non-retail material. Import `archive_id`, `parent_id` and `retail_family_id`
as text to preserve leading zeros. The [reviewed retail selection](../../site/catalog/retail.md)
groups original commercial cartridges for browsing. One tested edition counts
its family once. Results stay with the exact revision, including failures.
Identical content can have several names, so use the distinct revision and
observation totals in `site.json` instead of summing CSV rows. Homebrew and
modified projects use the inventory's project IDs and may overlap the DAT.

Only a complete big-endian SHA-256 links evidence. The CSV keeps the DAT's
`sha256` separate from `reviewed_sha256`. For a missing hash, [verify one
cartridge](../bench/README.md#check-one-cartridge-against-no-intro) before
adding a cleared association to `REVIEWED` in the
[shared publication rules](../../crates/pinch64-catalog/src/publication.rs).
Pin the system, DAT fingerprint, archive, canonical digest and an existing
observation ID. A different DAT drops the association even if the archive ID
survives. Recheck it before repinning or remove it if upstream supplies the hash.

“Match pending” means neither source confirms the hash. “No record” means
no matching public record for that digest. No-Intro's verified and unmarked
statuses describe dump quality independently. Known bad dumps stay visible
for diagnosis and never count as pending, retail or tested. The build stops
on conflicting tests, unknown dump status or aliases that share a SHA-1
but disagree about a bad dump. Keep the curated title list
separate. Revisions outside the export retain their links. Follow
[modified game evidence](../../docs/TESTING.md#modified-games) for hacks,
translations and randomizers. Keep [local identification](../bench/README.md#check-one-cartridge-against-no-intro)
private.

Run `cargo xtask catalog dat --unlinked` for the list of
public revisions without a confirmed link, including software outside this DAT.

**Manual refresh.** Use [DAT-o-MATIC](https://datomatic.no-intro.org/index.php?page=download&op=dat&s=24)
when a change warrants review. Retain the [manifest](../../site/catalog/manifest.json)
selections, including BIOS and aftermarket content. Compare the unpacked
XML before touching the accepted pair.

```sh
cargo xtask catalog dat /path/to/candidate.dat
```

Check version, scope, changed fields, additions, removals and affected
evidence. Follow up on parent IDs outside the export without guessing
families. Check the [data terms](https://datomatic.no-intro.org/terms.html#Data).
If accepted, copy the original bytes to `site/catalog/n64-big-endian.dat`
and update the adjacent manifest, including the printed SHA-256, version,
original filename, retrieval date and any source or filter changes. Refresh
[retail groups](../../site/catalog/retail.md#manual-refresh) and recheck any
reviewed associations. A changed fingerprint disables both until review. Run
the site tests and build below, inspect the counts and linked editions,
and review both inputs together. Leave the old pair in place if uncertain.
Routine tests and retests only change the inventory. The CSV, site and
any spreadsheet exports stay out of Git.

## Local verification

Use the checkout's pinned Rust toolchain from the repository root. Cargo
builds the offline [site generator](../../crates/pinch64-site/src/main.rs)
and [catalog reader](../../crates/pinch64-catalog/src/lib.rs) independently
of the emulator. The catalog reader also supplies private cartridge surveys.
Public links and player claims are confined to the publication path. The
separate [hardware checks](../../docs/TESTING.md#automatic-hardware-qualification)
use `cargo xtask catalog` and never fetch upstream sources.

```sh
cargo test --locked -p pinch64-catalog -p pinch64-catalog-check -p pinch64-site
mkdir -p target
printf '[]\n' > target/site-releases.json
cargo xtask site \
  --releases target/site-releases.json \
  --source-revision "$(git rev-parse HEAD)" \
  --output target/public-site
```

Open `target/public-site/index.html` locally. The browser's edition matcher
also runs under Node.js in CI. Locally it runs when `node` is on PATH.
Browser behavior stays in `site/app.js` and `site/catalog.js`. No JavaScript
runtime is needed to generate the site.

Use the empty release array above to test the no-download state. For a
current snapshot, fetch every page before generating, as the workflow does.

```sh
gh api --paginate 'repos/boburning/pinch64/releases?per_page=100' > target/site-pages.json &&
  cargo xtask site --paginated --releases target/site-pages.json \
    --source-revision "$(git rev-parse HEAD)" --output target/public-site
```

`--paginated` reads consecutive arrays. An empty file, invalid page or
duplicate JSON member fails the build. Keep raw snapshots local since they
can include drafts. Reserve `[]` for a known empty list.
`--generated-at` accepts an explicit RFC 3339 timestamp with timezone.
For generator changes, compare two builds with fixed inputs. The
[publication tests](../../crates/pinch64-site/tests/publication.rs)
check local links, unique IDs and CSV record targets.
For interface changes, exercise these cases.

- Try a DAT filename, a pending identity and a bad dump on both pages. In
  the catalog, compare related editions, filter by evidence and open an
  exact record. Back should restore the selection. Check the CSV against
  the same archive IDs, links and counts.
- With a fixture where only PAL has libretro evidence, try the same title
  with NTSC and libretro. Expect no match, even if the NTSC edition has
  the selected status elsewhere. Relax filters without losing the query.
  Check focus and the announced count.
- Keep version and region searches intact. For example, a v1.0 result must
  not appear for v1.1, and the J in a title cannot match an NTSC-J filter.
  Check spaced dashes and slashes as well as parenthesized region codes.
- Open `#game-…` and `#observation-…` links directly and twice, then try Back
  and reload. Filtering a target away must leave no stale destination.
  Preserve a former `#game-record-…` link when grouping a survey into a
  written entry. A changed date must never move the link to another image.
- Check light and dark, keyboard, zoom and reading without JavaScript.
  Fit two short written verdicts at 390 × 664 and 1440 × 900 before scrolling.
  Read the complete reasons on scroll. Check for movement when filters load
  and for text clipped by a scrollbar.
  With a screen reader, check the Platform help, result count, Clear after
  a platform change and the count on the next search. Follow a named link
  to an expanded observation. Try a long
  query at 320 px and across the wide layout breakpoint.
- In Downloads, use an approved fixture with both standalone players, the
  Linux archive and both cores. Check the two primary choices, visible
  FUSE-free archive, separate core links and expandable file details at
  desktop and mobile widths. Repeat with an unlabelled preview, a missing
  platform and a withdrawal that leaves only an older approved release.

Output is disposable and belongs under `target/` or outside the checkout.
Use a direct path without symbolic links or `..` components. The generator
refuses source directories and unowned existing output. It validates and
renders before replacing its prior output. Generated files are
deployed as one Pages artifact and never committed back into `main`.

## Publication and recovery

The [Public site workflow](../../.github/workflows/pages.yml) builds current
`main` when the run starts. Only `main` can publish. There is no polling,
private Project credential or runtime backend.

| Event | Refresh and verification |
| --- | --- |
| Push to `main` affecting `site/**`, `tools/site/**`, `crates/pinch64-site/**`, `crates/pinch64-catalog/**`, `crates/pinch64-artifacts/src/lib.rs`, `docs/compatibility.json` or `.github/workflows/pages.yml` | The workflow tests the generator, fetches releases and deploys one artifact. The PR owner checks the changed result. |
| Release published, released, prereleased, edited, unpublished or deleted | The event requests a fresh `main` run. The release owner checks deployment, including the final assets and labels. |
| Asset or label edited separately, older tag or missed event | If no run covers the final change, dispatch once on `main`. A release workflow using `GITHUB_TOKEN` must explicitly dispatch after successful publication. |
| Validation, release fetch or generation fails | The last successful site remains. Inspect the failure, repair the input or service and let the fix deploy or dispatch once after recovery. Never substitute an empty list for a failed fetch. |
| Incorrect claim or withdrawal | Correct the original evidence or revert the faulty site change. For a withdrawal, follow the [package procedure](#application-download-labels). Verify the public page and the direct link after refresh. |

Run **Public site** on `main` in Actions or dispatch with `actions: write`
and `GH_TOKEN` available. This refreshes documentation only.

```sh
gh workflow run pages.yml --ref main --repo boburning/pinch64
```

Check the [deployment](https://github.com/boburning/pinch64/actions/workflows/pages.yml)
and [site.json](https://boburning.github.io/pinch64/site.json). Confirm that
`source_revision` includes the change, then check `generated_at`, the relevant
counts or tags, the affected public result and a preserved link. The hashes
cover normalized inputs. Verify archive bytes separately. Generation time,
release date and individual test dates describe different events.

### Deployment settings

Enable Pages with **Settings → Pages → Source → GitHub Actions**, and restrict
the `github-pages` environment's deployment branches to `main`. Keep the default
`github.io` address. The deployment uses standard public-repository Ubuntu
runners, small generated files, one-day artifact retention and no cache.
The two Pages actions are pinned to upstream release commits, with Renovate's
existing action maintenance. Review the artifact size in each run summary when
the dataset grows; additional storage or paid capacity is not authorized.

The build job has read-only repository access. Only the deployment job receives
Pages and OIDC write permissions; only the release-event routing job can
dispatch the workflow. No PR code gets deployment permissions. Publishing runs
do not compile the emulator or rerun hardware qualification. `Required` checks
the generator alongside the repository's existing focused tooling checks.

GitHub references: [Pages workflows](https://docs.github.com/en/pages/getting-started-with-github-pages/using-custom-workflows-with-github-pages),
[workflow token events](https://docs.github.com/en/actions/concepts/security/github_token),
[release metadata](https://docs.github.com/en/rest/releases/releases),
[billing and included allowances](https://docs.github.com/en/billing/concepts/product-billing/github-actions).
