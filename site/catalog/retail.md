# Original retail cartridge selection

The [reviewed selection](retail.json) groups physical releases by No-Intro
family for browsing. Its scope is a reviewed subset of the
[full export](manifest.json). Every archive remains available in the full
catalog. A family with a test means at least one edition has an observation,
which may record a failure. It says nothing about the other editions.

The December 17, 2026 review used [DAT-o-MATIC system 24](https://datomatic.no-intro.org/index.php?page=download&op=dat&s=24),
Nintendo 64 BigEndian, version `20261112-143258`, under the
[No-Intro data terms](https://datomatic.no-intro.org/terms.html#Data).
Keep the full export's format and naming. For the reference export select
only **Full title**, **Licensed**, **Machine life span** and **Physical**.
Keep all regions, languages and special flags. Leave BIOS unchecked.
The reference export supplied 918 archive IDs, all agreeing with the full
export by ID and SHA-1. Its SHA-256 and the exact IDs are retained in
`retail.json` so the build needs neither a second DAT nor a network request.

The filters still returned 21 records outside scope. The exclusions list
removes BIOS files, test programs, the modem, Wide-Boy software and later
Piko Interactive and Limited Run Games releases. Original commercial
compilations count as one cartridge edition per release. The resulting
897 editions group into 388 No-Intro parent families for this snapshot.

Use the full DAT's `cloneofid` or the root archive's own ID. This keeps
Lylatwars and Star Fox 64 together, and the Japanese Bomberman 64 release
separate from its namesakes in Europe and the USA. Regional adaptations
can differ substantially, including the soccer editions under family
`0430`. Neither names nor parent links establish identical content.
Keep exact test history, saves and game settings independent.

## Manual refresh

When [updating the full DAT](../../tools/site/README.md#no-intro-release-catalog),
prepare the same version with the reference filters above. From the
checkout root, inspect the changes and regenerate the ID lines locally.

```sh
python3 -I -B - /path/to/filtered.dat <<'PY'
import hashlib, json, pathlib, runpy, sys
catalog = runpy.run_path("tools/site/catalog.py")
manifest, rows = catalog["load_catalog"](pathlib.Path("."))
data = pathlib.Path(sys.argv[1]).read_bytes()
version, filtered = catalog["parse_dat"](data)
known = {row["id"]: row["sha1"] for row in rows}
if version != manifest["version"] or any(known.get(r["id"]) != r["sha1"] for r in filtered):
    raise SystemExit("The two exports disagree")
ids = sorted(r["id"] for r in filtered)
print("catalog_sha256", manifest["sha256"])
print("filtered_sha256", hashlib.sha256(data).hexdigest())
print(",\n".join("    " + json.dumps(ids[i:i+12])[1:-1] for i in range(0, len(ids), 12)))
PY
```

Review the output before replacing the two digests and `filtered_ids`.
Check the exclusions against the new export, especially reissues,
accessories, dump status and newly split or joined parents. Update the
review notes and tests for intentional scope changes, then run the site
tests and build. A different full DAT fingerprint yields no selection
until it is reviewed. Do not publish either a guessed denominator or a
blanket playability claim.
