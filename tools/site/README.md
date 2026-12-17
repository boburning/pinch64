# Public site

[The public site](https://boburning.github.io/pinch64/) presents the project,
published application downloads and recorded compatibility evidence. The
[owner-authorized scope](https://github.com/boburning/pinch64/issues/1101) is
automatic documentation-site publication. Software release acceptance and
publication keep their existing requirements.

## Delivery ownership

The [product roadmap](../../docs/PRODUCT_ROADMAP.md#public-presence-and-release-delivery)
owns the sequence and triggers for future site work. M5-02
[#39](https://github.com/boburning/pinch64/issues/39) owns compatibility evidence
and release-scope traceability. M5-05
[#41](https://github.com/boburning/pinch64/issues/41) owns the public release
handoff: check package/channel presentation, release guidance and refresh using
the procedure below. M4-09 [#370](https://github.com/boburning/pinch64/issues/370)
owns the standalone journey that the guidance describes. Keep site defects and
remaining presentation checks bounded under their own acceptance; #1101 records
the initial delivery. Publishing failures need repair, independently of emulator
qualification. Website enhancements add no beta prerequisite.

## Sources and evidence

- `site/index.html` owns the short introduction and navigation. Its layout
  inherits the public Qt theme roles; it uses a text title and no private art.
- `docs/compatibility.json` owns observations and their player summaries.
  Generation preserves game revision, content identity, tested build, host,
  scenario, result, limitations and evidence. A revision entry is not a count
  of compatible games. Multiple observations remain separate, including
  failures and older results.
- The compatibility view groups titles by player label: Playable, Playable
  with a setting, Played to the end, Early test only, Known problem, Doesn't
  start and Not tried yet. Each heading states the label's promise. Each title
  shows its status, a one-sentence reason, players checked, saving, reaching
  the end, the last dated check and the platforms tried. It opens to the plain
  answer, setup, platform and edition results, and every observation. The
  opening sentence states from the labels whether any game is Playable.
  Unattended surveys get a limited description and links to their records.
  Other entries need a reviewed summary. A summarized game's History lists
  its dated checks newest first, each with its observation ID. Where a check's
  `compared_with` on the same edition passed while it failed, or the
  reverse, the line links that check; the reader judges whether the
  objectives match. Undated checks are counted, not placed. The platform filter uses only
  named platform results and keeps the other platforms visible for context.
- The generator derives every label from cited observations; an authored
  `label` is refused. Per platform, in order: `problem: true` with a cited
  failed observation gives Known problem; a qualifying Playable observation
  gives Playable, or Playable with a setting when `default_settings` is
  false; a qualifying completion observation gives Played to the end; only
  failed Boots observations give Doesn't start; anything else is Early test
  only. The headline is Playable, then Playable with a setting, then Played
  to the end on any platform, else Known problem, else Early test only, else
  Doesn't start. A qualifying observation must be cited by the summary and
  every answer it supports, or the build stops. A problem flag must cite a
  failure no older than the newest qualifying observation on that platform,
  so a newer good result forces the flag to be judged again. Both records
  then need `tested_at`; times are compared when both have one, otherwise
  dates.
- Playable requires a passed Playable observation with a build, evidence,
  host and interactive adapter. Set its `platform` to the displayed platform
  and `default_settings` to true for defaults or false for an explicit
  setting. Cite that same ID for the players, save and any required setting.
  Cite a passed Verified through completion observation, with its `platform`, for an ending.
  An ending does not establish playable speed. Review the referenced
  session, sound, edition and limits before publishing.
- `site/not-tried.json` lists well-known titles without a record. They appear
  under Not tried yet, which means unknown, not broken. The generator refuses
  a listed title that has a record. Remove a title in the change that adds it
  to the inventory.
- GitHub Releases owns release dates, channels and uploaded package assets.
  Source archives, tags alone and draft releases do not establish downloads.
- Issues and Project #3 own current work. The site links to them directly;
  issue status-request labels are not a second status source.
- Existing repository guides own build instructions, plans and contracts.
  The site links to those guides without maintaining another documentation copy.

The displayed refresh time describes the successful publication snapshot. The
source revision identifies the repository contents used to generate it. Each
observation retains its own tested build and evidence level. The page shows
an observation’s `tested_at` date when recorded. It leaves missing dates
unreported instead of inferring them from Git history. Add new observations
in the engineering or qualification PR that establishes them.

## Application download labels

On a published release, mark each application package with a GitHub release
asset **label** beginning with `Pinch64 package: `, followed by a reader-facing
description, for example `Pinch64 package: Linux x86-64 libretro core`.
The filename stays unchanged. The generator uses this explicit publication
decision, the uploaded state and a nonempty asset; it does not guess whether
an arbitrary ZIP contains the application. Keep source, symbols, logs and
checksums outside this package label. The release notes own requirements,
qualification and limitations.

Preview and stable releases are presented separately. Drafts are excluded even
when the API credential can read them. No suitable package means build
instructions and release links, not an invented platform download. Select
published previews explicitly; GitHub's latest-release endpoint excludes them.

Publish after attaching the intended assets and labels. After any later asset
change, refresh the site. A release workflow using `GITHUB_TOKEN` must explicitly
dispatch the site after successful publication because its release event does
not start another workflow. With the caller's scoped `actions: write` permission
and `GH_TOKEN` available, the supported command is:

```sh
gh workflow run pages.yml --ref main --repo boburning/pinch64
```

This command refreshes documentation; it does not publish a software release.

## Local verification

Use Python 3.11 or newer. There are no Python package or frontend dependencies.
Run from the repository root:

```sh
python3 -I -B -m unittest discover -s tools/site
mkdir -p target
printf '[]\n' > target/site-releases.json
python3 -I tools/site/build.py \
  --releases target/site-releases.json \
  --source-revision "$(git rev-parse HEAD)" \
  --output target/public-site
python3 -m http.server 8000 --directory target/public-site
```

An empty release list exercises the genuine no-download state. To exercise
current releases, use `gh api --paginate` and combine its arrays, as the workflow
does. A failed request must remain a failure; do not replace it with `[]`.
`--generated-at` accepts an explicit UTC timestamp for reproducible fixtures.
Inspect wide and narrow viewports in light and dark, keyboard navigation,
search and the status filter, deep links to `#game-…` and `#observation-…`,
expanded games and observations, and the page with JavaScript disabled.
At 390 and 1440 px wide, at least two titles with a written status should be
visible before any scroll.

Output is disposable and belongs under `target/` or outside the checkout.
The generator refuses source directories and unowned existing output. It
validates and renders before replacing its prior output. Generated files are
deployed as one Pages artifact and never committed back into `main`.

## Publication and recovery

The [Public site workflow](../../.github/workflows/pages.yml) refreshes on
relevant main pushes and public release changes, and supports manual dispatch.
Release events dispatch a fresh main-branch run so the `github-pages` environment
can remain restricted to `main`. A manual run on another branch cannot publish.
There is no scheduled polling, private Project credential or runtime backend.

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

If fetching metadata, validating data or generating the page fails, no new
artifact is deployed and the previous successful site remains available with
its original refresh context. Inspect the failing run, fix the input or service
problem, and run **Public site** on `main` again. The same refresh command
reconciles release edits or removals that lacked a usable event, including
releases made from tags predating this workflow. A successful refresh is not a
claim of new emulator qualification.

GitHub references: [Pages workflows](https://docs.github.com/en/pages/getting-started-with-github-pages/using-custom-workflows-with-github-pages),
[workflow token events](https://docs.github.com/en/actions/concepts/security/github_token),
[release metadata](https://docs.github.com/en/rest/releases/releases),
[billing and included allowances](https://docs.github.com/en/billing/concepts/product-billing/github-actions).
