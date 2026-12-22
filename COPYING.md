# Copying and third-party material

Copyright (C) 2026 Pinch64 contributors.

Original Pinch64 code is free software: you can redistribute it and/or modify it
under the terms of the GNU General Public License as published by the Free
Software Foundation, either version 3 of the License, or (at your option) any
later version.

Pinch64 is distributed in the hope that it will be useful, but WITHOUT ANY
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A
PARTICULAR PURPOSE. See the [GNU General Public License](LICENSE) for more details.

Use the SPDX identifier `GPL-3.0-or-later` for original source where the format
supports it. The full GPL version 3 text is included in `LICENSE`; the grant above
provides the later-version option.

## Pinch64 desktop artwork

On 22 December 2026 the owner confirmed authority and approved inclusion of
the v3.1 Shell P icons, flat wordmarks and welcome mascot in the public
Pinch64 repository and desktop builds. Artwork rights are reserved. The
software license does not grant a separate license to reuse the artwork.
The [asset record](docs/FRONTEND.md#brand-permissions) identifies the
approved files, their sources and how to replace them.

## Other material

Third-party code, headers, shaders, tools, and diagnostic fixtures retain their
original copyright notices and license terms. The [dependency and provenance
records](docs/DEPENDENCIES.md#versions-provenance-and-patches) identify the
incorporated revisions, files and notices, including generated inputs and code
from the pinned renderer submodule. Apply the applicable notices to redistributed
artifacts.

The [Nintendo 64 metadata](site/catalog/manifest.json) used for the public
site comes from No-Intro's DAT-o-MATIC. The original DAT header credits
its contributors. The [Data Usage License](https://datomatic.no-intro.org/terms.html#Data)
covers reuse of the metadata to the extent of the operator's rights.
Third-party rights in game names, trademarks and content remain with
their owners. The release catalog distributes metadata only.

The source tree retains the archived QML workflow's BSD-3-Clause notice in
`tools/skills/evals/retired-qml/LICENSE.txt` and its attribution in the
third-party provenance section of `docs/SKILLS.md`.

Do not commit proprietary game images or firmware, private saves, credentials, or
unlicensed test material. The one owner-approved exception is the 32-byte
[IPL2 IMEM residue](docs/DEPENDENCIES.md#ipl2-imem-residue-owner-approved-firmware-exception). External gameplay evidence identifies the tested image
and revision without redistributing it.
