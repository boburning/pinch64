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

Third-party code, headers, shaders, tools, and diagnostic fixtures retain their
original copyright notices and license terms. The repository bootstrap does not
vendor the proposed emulator dependencies. Before incorporation, record the exact
upstream revision, the files used, their applicable terms, required notices, and
integration boundary as described in [the dependency policy](docs/DEPENDENCIES.md).

Do not commit proprietary game images or firmware, private saves, credentials, or
unlicensed test material. The one owner-approved exception is the 32-byte
[IPL2 IMEM residue](docs/DEPENDENCIES.md#ipl2-imem-residue-owner-approved-firmware-exception). External gameplay evidence identifies the tested image
and revision without redistributing it.
