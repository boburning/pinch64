# Production artwork

The December 9, 2026 direction extends D26 and
[M6-19 / #419](https://github.com/boburning/pinch64/issues/419) with optional
artwork for the shipping standalone application. It is planned work, not an
implemented provider integration or a prototype asset collection. The local
library, artwork and verified patch slices remain independently deliverable;
none adds an initial-beta gate.

Start with local images and a small libretro mapping/cache pilot. Qualify
SteamGridDB for richer presentation next. Add authenticated imports or other
providers when a demonstrated coverage or presentation gap warrants their
maintenance. Ordinary Open and play remain offline and account-free, including
for content absent from every external catalog.

The first slice is in the Slint games folder panel: a person gives a game a
cover from a local PNG or JPEG file. See the
[player guide](../crates/pinch64-slint/README.md). Other roles and every
remote source are still open.

## Sources and adoption conditions

These are provider priorities, not commitments to implement every provider.
Recheck the actual API, access model, terms and intended delivery route when
adopting one. Record the source/version, asset provenance, attribution and
applicable use/distribution terms separately from Pinch64's code license.
Permission to call an API does not establish permission to redistribute its
data or the underlying artwork.

| Source | Intended role | Qualification before automatic delivery |
| --- | --- | --- |
| Local images and user screenshots | First-class artwork and explicit overrides, including unknown, homebrew and modified content. | Support local import and replacement without remote recognition. Preserve the user's original and selected artwork independently of disposable provider caches. M6-20 owns creating captures; importing an existing image does not depend on that work. |
| [libretro-thumbnails N64](https://github.com/libretro-thumbnails/Nintendo_-_Nintendo_64) | First baseline candidate for original box art, logos, gameplay snapshots and title screens. | Qualify the intended endpoint, third-party usage, naming/mapping accuracy, availability and applicable asset rights. The public repository and thumbnail host are not an unlimited CDN or an availability guarantee. |
| [SteamGridDB](https://www.steamgriddb.com/) | Preferred enrichment candidate for custom grids/covers, wide heroes, transparent logos and icons. | Establish a supported Pinch64 access model that avoids mandatory personal API-key setup for ordinary players. Confirm request limits, caching, publishing references and any redistribution separately. Its first-party integrations do not grant Pinch64 transferable credentials or equivalent access. |
| [IGDB](https://api-docs.igdb.com/) | Optional richer metadata and additional media, preferably through an authorized maintainer-side importer when justified. | Keep confidential application credentials out of desktop/mobile binaries and UI assets. Confirm the intended catalog distribution and underlying media rights. The documented permission to store API data is not a blanket artwork license. |
| [ScreenScraper](https://www.screenscraper.fr/webapi2.php) | Optional regional coverage, identification or media when the baseline leaves a demonstrated gap. | Register the application, respect returned quotas/concurrency and qualify availability. Individual user credentials are optional on documented routes, but guest access may be refused under load. Do not promise dependable guest access or use a shared personal account to serve all players. |
| [TheGamesDB](https://api.thegamesdb.net/) | Reserve metadata/image option. | Add only for an evidenced gap, with its current API-key, quota, caching and distribution conditions recorded. Avoid a second overlapping provider integration without a clear benefit. |

Use documented APIs, published indexes and supported image endpoints. General
HTML/image-search scraping, blanket artwork bundles and whole-catalog mirrors
are outside this delivery plan. A rate limit is a reason to wait or retain
local art, not to rotate accounts or move traffic to an unqualified endpoint.
Optional personal-provider credentials can be an advanced feature if useful;
they cannot become a prerequisite for the baseline library or play.

## Identity and selection

Reuse the existing [content identity boundary](ARCHITECTURE.md#content-progress-and-external-consumers)
and M4-01 resolver. Keep these concepts distinct without creating a second
authoritative game database:

| Identity | Purpose |
| --- | --- |
| Game/title | Groups related releases for browsing. |
| Release/edition | Retains platform, region, language, revision and relevant variant information for a defensible match. |
| Exact local content | Uses Pinch64's existing normalized effective-byte identity for launch and the applicable session/progress contracts. Artwork mappings have no authority to change it. |

Provider IDs, exact asset paths and provider title aliases map onto those
records. Display names and local filenames are mutable labels. Document each
provider hash's algorithm and exact input byte representation; a CRC, MD5,
SHA-1, header code or provider ID is not a replacement for Pinch64's canonical
identity. Filename similarity can propose a match, but ambiguous candidates
need correction or an explicit selection. Preserve unknown entries and local
art when there is no verified catalog match.

Represent original box art, custom grid cover, wide background/hero, game logo,
gameplay screenshot and title screen as distinct roles. An attractive custom
cover is not original packaging. Preserve dimensions/aspect and transparency
where relevant; let the view choose a suitable rendition without changing
the underlying match or silently cropping important cover content.

An explicit per-role user choice wins over automatic provider refresh. Otherwise
prefer a verified release/region/language match, then a declared fallback that
respects the user's artwork preference. Retain the selected source and match
reason so the player can correct it. Do not silently attach another release's
art because a title string looks similar. Grouping or an artwork correction
cannot reassign saves, select a patch, change hardware defaults, establish
compatibility, or determine whether content may launch.

## Application and storage boundary

The shared Rust application/host service owns matching, provider selection,
background acquisition, local cache bookkeeping and durable user choices.
The planned Slint frontend consumes local image references and simple
availability/error state through typed Rust projection under the
[approved frontend cutover](SLINT_MIGRATION.md). Use maintained facilities for
HTTP, image handling and storage when adopted, following the
[dependency workflow](DEPENDENCIES.md#agent-workflow).
Keep provider-specific API details behind the small adapter needed by an actual
integration; no universal scraper framework or public provider plugin ABI is
required. Core, canonical state, headless execution and libretro stay independent
of the UI toolkit and artwork networking; libretro's frontend owns its own
library art.

Make a library entry usable before its art arrives. Fetch only the current
library's needed assets with bounded prefetch, download/decode work and disk
use. Coalesce duplicate requests, respect provider responses and retry limits,
and keep acquisition off launch, rendering and input paths. A clear remote-art
preference controls optional network access; explain the sources and requested
identifiers without prompting for every image. Send no ROMs, saves, private
paths or whole-library inventory. Local import and direct Open still work
with remote acquisition disabled.

Publish a cache entry only after validation and a completed write. Identify it
by provider/asset and applicable version or integrity information, not a display
name alone. Preserve the last usable permitted image through transient failure,
stale references, quota responses and interrupted replacement. Apply provider
retention/removal obligations when present. Use a stable fallback for missing
art instead of a permanent spinner, repeated login prompt or blocked action.

User-selected artwork, local originals and durable selection/match preferences
are distinct from evictable download/thumbnail caches. A downloaded image chosen
as a durable override needs the same protection, within its permitted retention
terms. Cache cleanup never deletes saves, user originals or those protected
selections. Apply the existing [resource and input boundaries](ARCHITECTURE.md#untrusted-inputs-and-recoverable-failures)
to corrupt/oversized images, paths, redirects and cancellation. Check aggregate
decoded memory/work as well as encoded bytes. Routine cache repair is local and
does not require a game or progress migration.

## Catalog and credentials

Begin with the minimal versioned mapping needed for the libretro pilot, reusing
the local identity/catalog work. Keep stable game/release references, provider
game/asset IDs, role, region/language, source/provenance and permitted download
references. Record dimensions or cache identity where the consumer needs them.
Keep imported data and asset terms distinct; importing a database does not
relicense it as GPL. Define the supported data-version/update path when this
format becomes durable rather than freezing a speculative public schema now.

When authenticated enrichment earns its cost, prefer a small reproducible
maintainer-side importer that resolves known provider records and produces
reviewable catalog diffs. Confidential keys stay in the authorized maintenance
environment. Publish only data/references permitted for that use, with no
credentials or transient authenticated URLs. Verify that clients may fetch the
referenced images through the intended route; a manifest does not remove an
upstream authentication requirement. Keep attribution and source revisions with
the derived data and make stale records repairable by stable provider/asset ID.

Use existing release distribution initially. Stage independently versioned
catalog updates after the first useful integration, so corrections can reach
players without replacing the executable. Validate origin, supported format
and integrity through the approved distribution channel; stage replacement
atomically and keep the last usable catalog on an interrupted, incompatible or
invalid update. Updates preserve local corrections and selected art and never
change effective content, saves or a running session. No online freshness check
is a prerequisite for browsing cached data or launching a game.

An always-on Pinch64 API proxy, new recurring service or paid provider capacity
is not part of this plan. Reconsider only for an actual unmet requirement with
provider permission, a maintenance owner, bounded operating cost and the
applicable product authorization. Reuse existing distribution before adding a
new service or parallel catalog/synchronization system.

## Delivery sequence and ownership

All slices remain under M6-19; split a sub-issue when execution needs a separate
owner or status. Dependencies mean the relevant usable behavior, not closure
of every platform's parent issue.

| Slice | Prerequisite and completion |
| --- | --- |
| Local artwork and baseline pilot | Use M4-01 identity and usable application/view behavior from M4-09, with M6-19's local records as they become available. Deliver explicit roles, local import/override, minimal libretro mapping, a qualified acquisition route, persistent cache and missing-art/offline behavior. Local art can qualify before broad indexing or remote access does. Preserve M4-03 progress ownership; patch preparation, compressed content loading and M6-20 capture are not prerequisites. |
| Richer presentation | Build on the first useful artwork slice. Qualify Pinch64's SteamGridDB access and add the needed heroes/custom covers/logos. Introduce a small authorized importer only if the selected delivery model needs it. Record unresolved access as deferred enrichment, not a reason to withhold local/baseline art. |
| Coverage or metadata enrichment | Add IGDB, ScreenScraper or TheGamesDB only against a concrete demonstrated gap. Measure the improved matches/media against the first source and record credentials, quotas, attribution and ongoing maintenance. Do not require all providers to complete M6-19. |
| Independent catalog corrections | Once mappings are useful and durable, qualify separately distributed data updates, stale-source repair, incompatible/corrupt/interrupted update recovery and preserved local selections. Existing app-release distribution is sufficient for the first pilot. |

The [frontend](FRONTEND.md#optional-library-artwork) presents qualified results.
M5-05 handles notices and distribution when an artwork/catalog feature is
included in a shipped package. Android exercises its actual storage/lifecycle
path when that feature is claimed there, under the existing host scope. Neither
adds a backward dependency to the initial PC beta. Implementation acceptance
uses the [focused artwork qualification](TESTING.md#artwork-and-catalog-qualification),
with evidence recorded on the owning issue/PR.

## Primary evidence and remaining questions

Research checked December 9, 2026. Revalidate adoption-sensitive facts rather
than treating this snapshot as a service contract.

- Libretro's [thumbnail workflow](https://docs.libretro.com/guides/roms-playlists-thumbnails/)
  describes name matching and individual downloads. Its
  [database documentation](https://docs.libretro.com/guides/databases/)
  distinguishes content identification from thumbnail-name matching and warns
  that database name changes do not synchronize artwork names.
- The [artwork repository](https://github.com/libretro-thumbnails/libretro-thumbnails)
  credits multiple upstream sources and game creators; no blanket artwork
  license was established by this review. The separate
  [libretro-database license](https://github.com/libretro/libretro-database/blob/master/LICENSE)
  is CC BY-SA 4.0; inspect applicable source notices for any derived data.
- SteamGridDB's [official API wrapper](https://github.com/SteamGridDB/node-steamgriddb)
  documents personal-key API access. The first-party
  [Decky discussion](https://github.com/SteamGridDB/decky-steamgriddb/issues/30)
  is evidence of a built-in-access precedent, not permission for Pinch64 to
  reuse it. The [API](https://www.steamgriddb.com/api/v2) and
  [terms](https://www.steamgriddb.com/terms) did not expose readable content in
  this review: app credentials, quotas, reference publication, caching and
  redistribution remain adoption questions.
- [IGDB's API and FAQ](https://api-docs.igdb.com/) document application
  authentication and permit/prefer storing retrieved API data. Twitch's
  [application guidance](https://dev.twitch.tv/docs/authentication/register-app/)
  distinguishes public client IDs from confidential secrets. User login/PKCE
  is not a substitute for IGDB's application-credential requirement.
- [ScreenScraper's API](https://www.screenscraper.fr/webapi2.php) documents
  application registration, optional member credentials, returned limits and
  guest restrictions during saturation. Proxy or bulk redistribution permission
  was not established. [TheGamesDB's API](https://api.thegamesdb.net/) and
  [key page](https://api.thegamesdb.net/key.php) are starting points for a later
  gap-driven evaluation, not verified quota or mirroring commitments.
