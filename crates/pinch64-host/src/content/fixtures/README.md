# 7z fixtures

7-Zip 23.01 for Linux made these archives, so they check the reader in
`seven_zip.rs` against an independent writer. The games are
[`libdragon-ipl3-compat.z64`](../../../../pinch64-core/tests/fixtures) with
another revision in the header and 4 KiB of data after it. The other files are generated.

| File | Contents |
| --- | --- |
| `solid.7z` | Defaults: one LZMA2 block and a compressed header. Notes, an empty file, a folder and two games, one of them byte-swapped. |
| `separate.7z` | LZMA, one block for each file: a game and notes. |
| `stored.7z` | A stored game and notes, with a plain header. |
| `filtered.7z` | An LZMA2 block with a game, and a filtered block without one. |
| `mixed.7z` | Two games in blocks of their own, LZMA and LZMA2, and a BCJ2 block of four coders without a game. |
| `unreadable-game.7z` | A game, and another in a PPMd block. |
| `filtered-game.7z` | A game in a filtered block. |
| `password.7z` | A game with a password and an encrypted header. |

To regenerate these from the checkout root, run
`cargo xtask roms --seven-zip DIRECTORY` with `7z` on the path. Choose a new
or empty directory so the generator cannot update an existing archive.
Compare entries, methods, block assignments and extracted contents. File times
and the password fixture's salt can change the bytes between runs.
