# Save fixture source reference

Research snapshot: December 14, 2026. This page preserves the researched
32-title working list and public-save leads for repository runners. Select a
scene for an active engineering question using the [save-seeded procedure](TESTING.md#save-seeded-scenes).
The tiers and numbered rows give the recommended development order below;
they do not define a release cohort or a required dependency chain.

No game or emulator was executed for this source inspection. A **candidate** has
inspectable source bytes; it is not a verified ROM pairing, recognized save or
Pinch64 gameplay result. Progress descriptions are source claims unless explicitly
qualified. Runtime evidence belongs in [compatibility.json](compatibility.json).
Private ROM bindings, working saves and game-derived captures stay outside Git.

## Recommended development order

Use **A → B → C → D**, then the numbered order within a tier, when choosing
between similarly useful, ready investigations. Preserve the existing investment
in the first four games, then use the other four A cases to broaden the starting
coverage as their relevant mechanisms become runnable.

| Tier | Positions | Development purpose |
| --- | --- | --- |
| **A — The first eight retail games** | 1–8 | Preserve Mario 64, Mario Kart 64, OoT and Tetris 64 routes; add Paper Mario, Yoshi's Story, Doom 64 and Star Fox 64 for further storage, audio and input coverage. |
| **B — Broaden the core** | 9–16 | Expand the useful gameplay and subsystem mix beyond the initial anchors. |
| **C — Targeted compatibility stress** | 17–24 | Investigate more demanding graphics, RSP and cross-subsystem cases when they expose a distinct risk. |
| **D — Breadth and generalization** | 25–32 | Rotate in additional engine, regional and gameplay patterns to assess shared fixes and transfer. |

An active defect, a missing behavior or a shorter useful reproduction can move a
later case forward. A relevant C or D case can run while A or B work continues.
Missing media or unsupported behavior blocks only that scenario; continue other
ready work. Preserve existing qualified routes and use the affected public
diagnostics alongside retail investigations. Completing a tier, acquiring every
save or proving every listed game is not a prerequisite for the next useful
change. Priority describes what to investigate, not current compatibility.

## Title and source mapping

Links identify the inspected source revision where available. Listing and issue
links are leads whose artifacts may change or be unavailable. Preserve exact
source/prepared identities when selecting one; recheck its relevant constraints.

| Tier / order | Game / source | Seed | Disposition and selection constraint |
| --- | --- | --- | --- |
| A / 1 | [Super Mario 64](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/opt/retropie/configs/n64/mupen64plus/save/Super%20Mario%2064%20%28U%29%20%5B%21%5D.eep) — RetroPie 120-star EEPROM | EEPROM | Used unchanged (SHA-256 `48c83e462ed030e2996400875c1c068874d7c2881a8bb66d634ddc4e07f20d23`). [File A showed 120 stars and opened the castle grounds at 120](https://github.com/boburning/pinch64/issues/38#issuecomment-7861902556); that route reads the save only. [The desktop writer kept a copy of file A in file B across a cold relaunch](https://github.com/boburning/pinch64/issues/38#issuecomment-7862723816). [The copy also survived a SIGKILL after the per-field commit](https://github.com/boburning/pinch64/issues/38#issuecomment-7862990184). Completion changes event flags. |
| A / 2 | [Mario Kart 64](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/Mario%20Kart%2064%20%28USA%29.sav) — N64GameSaves completed EEPROM | EEPROM | Used unchanged (SHA-256 `98721687058bd938f18f66fe5301e313193c2078e760a8a75e2d8c84ecd814ff`). [Game Select offered the Extra class](https://github.com/boburning/pinch64/issues/38#issuecomment-7861902556). The route reads the save only. No ghost data is included: Mario Kart ghosts use a separate Controller Pak. |
| A / 3 | [The Legend of Zelda: Ocarina of Time](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/opt/retropie/configs/n64/mupen64plus/save/Legend%20of%20Zelda%2C%20The%20-%20Ocarina%20of%20Time%20%28U%29%20%28V1.0%29%20%5B%21%5D.sra) — RetroPie USA v1.0 SRAM | SRAM | Source is 32-bit-word-reversed; use the [prepared bytes](#known-word-order-conversions). [The file loaded in Kokiri Forest and saved; a cold boot from the exported SRAM loaded it again](https://github.com/boburning/pinch64/issues/38#issuecomment-7861902556). |
| A / 4 | Tetris 64 — Fresh boot is the useful fixture | No supplied save | Fresh route; no useful seed found. Preserve the existing ROM, configuration and recorded route. |
| A / 5 | [Paper Mario](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/Paper%20Mario%20%28N64%29/Chapters%201-4/Paper%20Mario%20%28U%29%20%5B%21%5D.fla) — RetroPie chapter 1–4 and 5–8 FlashRAM packs | FlashRAM | [File four in the chapters 1–4 pack](https://github.com/boburning/pinch64/issues/39#issuecomment-7722364150) loaded, saved a partner change and resumed after a cold restart on the US revision 0 cartridge. Chapters 5–8 remain untested. Apply the conversion below only to the listed source hashes. |
| A / 6 | [Yoshi's Story](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/Yoshi%27s%20Story%20%28USA%29%20%28En%2CJa%29.sav) — N64GameSaves unlock EEPROM | EEPROM | [The unmodified 2 KiB file](https://github.com/boburning/pinch64/issues/38#issuecomment-7723027153) populated the Trial Mode grid on US revision 0. [Magma Castle](https://github.com/boburning/pinch64/issues/39#issuecomment-7723055876) loaded and Yoshi collected a banana. The game-created control showed empty slots. |
| A / 7 | [Doom 64](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/controller-pak/Doom%2064%20%28USA%29%20%28Rev%201%29.mpk) — N64GameSaves level-save Controller Pak | Controller Pak | The 32 KiB Pak is [labeled for US revision 1](https://github.com/boburning/pinch64/issues/38#issuecomment-7724012080). On the **revision 0** cartridge, [Level 02 opened at The Terraformer](https://github.com/boburning/pinch64/issues/39#issuecomment-7724202626). Export preserved the full card. The revision 1 cartridge remains untested. |
| A / 8 | [Star Fox 64](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/Star%20Fox%2064%20%28USA%29%20%28Rev%201%29.sav) — N64GameSaves medals/expert EEPROM | EEPROM | [The unmodified 512-byte file](https://github.com/boburning/pinch64/issues/38#issuecomment-7723781756) enabled Expert on US revision 1. [The Corneria flight](https://github.com/boburning/pinch64/issues/39#issuecomment-7723793190) started from the mission opening. Earning the medals remains untested. |
| B / 9 | [F-Zero X](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/F-Zero%20X%20%28USA%29.sav) — N64GameSaves unlocked SRAM | SRAM | Used unchanged (SHA-256 `72033705a47f254d3becc5f0d1c0d209c7d6a715f0fe665b9a37dfe5efdbf054`). [Select Course showed the X Cup and every difficulty cleared on the other four cups](https://github.com/boburning/pinch64/issues/38#issuecomment-7862343326). The route reads the save only. |
| B / 10 | [Super Smash Bros.](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/Super%20Smash%20Bros.%20%28USA%29.sav) — N64GameSaves roster/stage SRAM | SRAM | Used unchanged (SHA-256 `047d35e6174eb1193c142dc26e5e83b94e9cc5056d3f77c12d9b5c65dc8da56b`). [Character select offered all 12 fighters](https://github.com/boburning/pinch64/issues/38#issuecomment-7862343326). The game rewrites a few record bytes in the menus; a cold boot from the exported SRAM kept the roster. A public listing's small advertised download size is not the size of raw SRAM. |
| B / 11 | [GoldenEye 007](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/GoldenEye%20007%20%28USA%29.sav) — N64GameSaves mission-unlock EEPROM | EEPROM | Used unchanged (SHA-256 `574b95a520f140a15b3dcf86edcc7293f03df206a7a0799686de49e4e17a5547`). [The folder marked 007 offered all 20 missions](https://github.com/boburning/pinch64/issues/38#issuecomment-7862343326); the default folder offers only Dam. The route reads the save only. Unlocked cheats are not evidence that cheats are enabled. |
| B / 12 | [Banjo-Kazooie](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/opt/retropie/configs/n64/mupen64plus/save/Banjo-Kazooie%20%28U%29%20%28V1.0%29%20%5B%21%5D.eep) — RetroPie USA v1.0 EEPROM | EEPROM | Used unchanged (SHA-256 `867c472a89c99e6113ecfc689f59e486cab6ee33b304793a34af5a47ca7ba62c`). [Game 1 showed 100 jigsaws and 900 notes and loaded in Gruntilda's Lair](https://github.com/boburning/pinch64/issues/38#issuecomment-7862343326). A cold boot from the exported EEPROM kept the summary. A completion save changes tutorial and collection events. |
| B / 13 | [The Legend of Zelda: Majora's Mask](https://github.com/grayhex/5GenSaves/blob/00f279e05e10a06c2f67a58aab3e45baa58fd9ac/NTSC-U/8e94f2dd/cartridge-save/community-nzse-bc8dc8ef00b8/summercart64.zip) — 5Gen full-size FlashRAM candidate | FlashRAM | Member used unchanged. [File 1 is early: 3 hearts, a mask count of 0, and it loads human Link in South Clock Town on the first day](https://github.com/boburning/pinch64/issues/38#issuecomment-7863746029). File 1 does not provide the Lens or a later day/time. |
| B / 14 | [Perfect Dark](https://github.com/grayhex/5GenSaves/blob/00f279e05e10a06c2f67a58aab3e45baa58fd9ac/NTSC-U/bc576a02/cartridge-save/community-npde-03c13371ac88/summercart64.zip) — 5Gen full-size EEPROM and Controller Pak candidates | EEPROM; optional Controller Pak | The EEPROM member was used unchanged on US revision 1 with 8 MiB. [Mission Select listed Mission 9 and both Special Assignments, each with three stars](https://github.com/boburning/pinch64/issues/38#issuecomment-7863746029). The Controller Pak member remains untested. |
| B / 15 | [Donkey Kong 64](https://gamefaqs.gamespot.com/n64/191702-donkey-kong-64/saves) — Vigor2025 Crystal Caves partial save | Advertised N64 save; actual container uninspected | Listing only. The site's displayed 2 KB is not a measured payload size. |
| B / 16 | [Pokémon Snap](https://gamefaqs.gamespot.com/n64/198311-pokemon-snap/saves) — Existing VC-derived save and unresolved native leads | VC-derived FlashRAM candidate held; foreign state inaccessible | Existing source held / new lead unresolved. Catalog conversion takes 131,072 bytes from a 147,456-byte VC object. |
| C / 17 | [Mario Tennis](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/opt/retropie/configs/n64/mupen64plus/save/Mario%20Tennis%20%28U%29%20%5B%21%5D.eep) — RetroPie unlock EEPROM | EEPROM | Used unchanged on US revision 0 (SHA-256 `fd3d9d6d1dffee4f6a56321bfe93b84fa7c427eeb27e90438b5c71b3107c778b`). [Player Select listed 18 characters, including Shy Guy and Donkey Kong Jr.; with a fresh save the same route showed 16 portraits, two of them locked star slots](https://github.com/boburning/pinch64/issues/38#issuecomment-7864185726). The route reads the save only. Do not substitute a foreign emulator state. |
| C / 18 | [Conker's Bad Fur Day](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/opt/retropie/configs/n64/mupen64plus/save/Conker%27s%20Bad%20Fur%20Day%20%28U%29%20%5B%21%5D.eep) — RetroPie completed EEPROM | EEPROM | Full-size 2 KiB file used unchanged on US revision 0 (SHA-256 `da902e0acf5bd28b938e8ea69baf60fd2444d80faab2d8b3570d672a1555115e`). [The file screen showed Game 1 with 1000000 cash and a time of 8:49:03](https://github.com/boburning/pinch64/issues/38#issuecomment-7864185726). Chapters and play remain untested. |
| C / 19 | [Banjo-Tooie](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/opt/retropie/configs/n64/mupen64plus/save/Banjo-Tooie%20%28U%29%20%5B%21%5D.eep) — RetroPie progression EEPROM; 5Gen alternate | EEPROM | Used unchanged on US revision 0 (SHA-256 `8e32de76415034424771bf7da1d95b0a889a38f33bd5a16f990e29a003d3af57`). [File select showed Game 1 with 20:21:01 and 90 Jiggies, and the file loaded](https://github.com/boburning/pinch64/issues/38#issuecomment-7864185726). [The 5Gen alternate](https://github.com/boburning/pinch64/issues/38#issuecomment-7921869843), used unchanged on the same revision, showed Game 1 and Game 2 each with 17:20:40 and 90 Jiggies, and Game 1 loaded; seeded runs left its bytes unchanged. The separate MattKimura/N64GameSaves 100% source explicitly enables cheats and special abilities. |
| C / 20 | [Resident Evil 2](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/Resident%20Evil%202%20%28USA%29%20%28Rev%201%29.sav) — N64GameSaves SRAM plus GLideN64 scene pack | SRAM; Project64/Mupen64Plus states as comparators | Candidate; byte order/revision review. Catalog source revision is unknown and its swap32 direction was inferred upstream. |
| C / 21 | [Star Wars: Rogue Squadron](https://github.com/MikeSemicolonD/RogueSquadron64Recomp/blob/main/README.md) — Fresh Mos Eisley route; synthetic editor fallback | No existing public save artifact established | Fresh route; no useful seed found. A save editor is not an existing natural-progress save. |
| C / 22 | [Indiana Jones and the Infernal Machine](https://github.com/mupen64plus/mupen64plus-core/issues/331) — Public Mupen64Plus first-level and Meroe/shop states | Mupen64Plus .st0 / .st9 states | Foreign state only. No ordinary cartridge/Pak save was found in these archives. |
| C / 23 | [World Driver Championship](https://github.com/grayhex/5GenSaves/blob/00f279e05e10a06c2f67a58aab3e45baa58fd9ac/NTSC-U/1ef07919/controller-pak/community-nwoe-60bdf8413324/summercart64.zip) — 5Gen NWOE Controller Pak | Controller Pak | Candidate; progress unknown. 32 KiB payload and source metadata report an 11-page NWOE note with four valid ID copies. |
| C / 24 | [Body Harvest](https://github.com/ares-emulator/ares/issues/2366) — Fresh Greece route | No save artifact found | Fresh route; no useful seed found. Use the early Greece route for a concrete normal-boot investigation. |
| D / 25 | [Wave Race 64](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/Wave%20Race%2064%20-%20Kawasaki%20Jet%20Ski%20%28USA%29%20%28Rev%201%29.sav) — N64GameSaves course-unlock EEPROM | EEPROM | Candidate; runtime untested. Confirm the advertised course/mode unlocks in the selected slot. |
| D / 26 | [Diddy Kong Racing](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/Diddy%20Kong%20Racing%20%28USA%29%20%28En%2CFr%29%20%28Rev%201%29.sav) — N64GameSaves Adventure 1/2 unlock EEPROM | EEPROM | Candidate; runtime untested. Use the N64 submission, not DS .duc entries on mixed-platform pages. |
| D / 27 | [Rayman 2: The Great Escape](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/controller-pak/Rayman%202%20-%20The%20Great%20Escape%20%28USA%29%20%28En%2CFr%2CDe%2CEs%2CIt%29.mpk) — N64GameSaves completed Controller Pak | Controller Pak | Candidate; runtime untested. The expected 32 KiB PFS structure is not proof of each progression field or availability of the intended level from its menu. |
| D / 28 | [Mischief Makers](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/Mischief%20Makers%20%28USA%29%20%28Rev%201%29.sav) — N64GameSaves USA v1.1 completion EEPROM | EEPROM | Candidate; runtime untested. Match the explicit v1.1 revision. |
| D / 29 | [Turok 2: Seeds of Evil](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/controller-pak/Turok%202%20-%20Seeds%20of%20Evil%20%28USA%29%20%28Rev%201%29.mpk) — N64GameSaves endgame Controller Pak | Controller Pak | Candidate; runtime untested. This is not a Port of Adia starting save. |
| D / 30 | [Sin and Punishment: Hoshi no Keishousha](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/summercart64/Tsumi%20to%20Batsu%20-%20Hoshi%20no%20Keishousha%20%28Japan%29%20%5BT-En%20by%20Zoinkity%20v1.0%5D.sav) — Japanese-cart unlock EEPROM extracted by N64GameSaves | EEPROM | Candidate; runtime untested. The archive associates this save with a Zoinkity-translated ROM, but its notes trace the source to the unpatched Japanese cart. |
| D / 31 | [International Superstar Soccer 2000](https://github.com/heyjonanderson/N64GameSaves/blob/5356501d464ca33016aede05386f153e6bc7cc9c/saves/controller-pak/International%20Superstar%20Soccer%202000%20%28USA%29%20%28En%2CEs%29%20%28Rev%201%29.mpk) — PAL all-star-team Pak; USA-relabeled output held | Controller Pak | USA output held; original PAL is separate. The downloaded USA-named Pak was relabeled from a PAL save. |
| D / 32 | [Wonder Project J2: Koruro no Mori no Josette](https://github.com/ares-emulator/ares/issues/1659#issuecomment-2395440098) — ares Japan shop-menu state | ares .bs1 state | Foreign state only. No ordinary Controller Pak save was present. |

## Transfer Pak Game Boy saves

These public Game Boy saves seed Transfer Pak runs
([M6-07 #398](https://github.com/boburning/pinch64/issues/398)). Each is used
unchanged from the named Internet Archive item, except where its notes say
otherwise. The archive's macOS resource-fork entries are ignored. Results are
in the Transfer Pak row of [Peripherals](PERIPHERALS.md).

| Game | Source | Save SHA-256 | Notes |
| --- | --- | --- | --- |
| Pokémon Red (USA, Europe) | [Twitch Plays Pokémon Red](https://archive.org/details/TwitchPlaysPokemonSaveFiles), `Twitch Plays Pokemon Red.zip`, entry `Twitch Plays Pokemon.sav` | `96f4bb6b2d53d802a99c3b4b3e353a1e7db8bb678b26f4d010af193301e14141` | 32 KiB. Natural progress. In a private run, Stadium's Pokémon Lab said it was not saved at a Pokémon Center. |
| Pokémon Red (USA, Europe) | [My Pokémon Red save](https://archive.org/details/my-pokemon-red-save), `My POKEMON RED SAVE.sav` | `87844bc810b63b6bfb073af4017c8ba8f1092ee8a84a38ba7d178994e86ba277` | 32 KiB. Made in a save editor, as its description says, so it is not natural progress. In a private run, Stadium's Lab PC listed a full party and a full first box. |
| Pokémon Red (USA, Europe) | [Pokémon Red save](https://archive.org/details/pokemon_202308), `POKEMONR.SAV` | `27939dda0b554c264c7086f52ff8e6665ce41edfa0306812e94409856d10c3c1` | 32 KiB. Its description reads "My original Pokemon Red save. 150." Its trainer ID differs from the other Red saves' IDs, and its saved map is a Pokémon Center. In a private run, Stadium's Lab traded with it. |
| Pokémon Gold (USA, Europe) | [Pokémon GBC save files](https://archive.org/details/pokemon-gbc-save-files), `Pokemon Gbc Save Files.zip`, entry `Pokemon Gold.sav` | `8e1da90894cc537a117fc6b842f969d972637d2a3fbe53cc9de34a3cc6c4dffd` | 32 KiB, no clock footer. Progress is not described. In a private run, Stadium 2's Lab PC said it was not saved at a Pokémon Center; it accepted the save written after playing this one in GB Tower and saving in a Pokémon Center (a private file, not a published fixture). |
| Pokémon Silver (USA, Europe) | [Pokémon Silver Version save file](https://archive.org/details/pokemon-silver-version-usa-sgb-enhanced), `Pokemon Silver Version (USA) (SGB Enhanced).sav` | `d269fc8c13c68b0735b965cfdbda16ad0985a5a2829c9a8562ffbfd49fb93b78` | 32 KiB with a 44-byte clock footer. Progress is not described. In private runs, Stadium 2's Lab PC said it was not saved at a Pokémon Center, and GB Tower continued it in its overworld. None of its five party members knows Fly, so the Crystal Version save was used for the two-trainer trade instead. |
| Pokémon Crystal (USA, Europe) (Rev 1) | [Twitch Plays Pokémon Crystal](https://archive.org/details/TwitchPlaysPokemonSaveFiles), `Twitch Plays Pokemon Crystal.zip`, entry `Twitch Plays Pokemon Crystal.sav` | `65b12b2560de5f8a288ea69bf067f77a281b183f2d3761b0593adce24b500b95` | 32 KiB with a 44-byte clock footer. Natural progress. The source does not state the game revision; a private run continued it on Rev 1. |
| Pokémon Crystal (USA, Europe) (Rev 1) | [Pokémon Crystal Version save file](https://archive.org/details/pokemon-crystal-version_202508), `Pokémon Crystal Version.sav` | `d7d52267846567b65e70c65c5880395329ab899b2bb172d390a0ab9d905a3b15` | 32 KiB plus a 24-byte trailer, a length Pinch64's loader rejects. The runs use its first 32 KiB, without clock data, so the timer starts at day 0 (SHA-256 `b06dbfba60da02d1dc26fd1736bd726b619067b91b66d53b44e6b410490e885a`). Its description says all eight badges. In a private run, Stadium 2's Lab PC said it was not saved at a Pokémon Center, and GB Tower continued it outdoors. After a GB Tower run flew to a town with a Pokémon Center and saved in that Pokémon Center, the Lab PC accepted the written save (a private file, not a published fixture), which then traded with the Gold Pokémon Center save. |

### Game Boy Camera photo save

The Game Boy Camera import run starts from a public save and adds one
authored test photo. In the base save, all 30 photo slots
(0x2000-0x1FFFF, 0x1000 bytes each) have a zero image (first 0xE00) and
thumbnail (0xE00-0xEFF), and slot 1's picture-owner fields at
0x2F00-0x2F35 are zero, so the album holds no photos except the authored
one. The sensor's last-image buffer (0x0000-0x0FFF in the notes) is not
blank in the base save; it holds a camera image from the public file, which
the run keeps.

- **Base save.** `Universal_unlocking_save.sav` from
  [Inject pictures in your Game Boy Camera saves](https://github.com/Raphael-Boichot/Inject-pictures-in-your-Game-Boy-Camera-saves/tree/467c723c6123dc7552e0651b40513222f68aa223/Universal%20cheater%20all%20cameras)
  (128 KiB, SHA-256
  `5b5e6a4e27ad547730b878fc33d0aa3423adc926c007fb8cd083cfe036517082`).
  The repository has no license file, so Pinch64 links to the save and names
  it by SHA-256 but does not copy it. Its slot table (0x11B2-0x11CF) marks
  all 30 photo slots unused.
- **Format.** The offsets come from that repository's save-format notes.
  The notes give each checksum's seed as "Magic" followed by 0x2F, 0x15,
  the checksum of a range whose bytes other than "Magic" are all zero
  (0x4E, 0x54 if "Magic" were zeros too). Equivalently, the byte at
  0x11D5 is 0x4E plus the 8-bit sum of 0x11B2-0x11D4, a range that includes
  "Magic" at 0x11D0-0x11D4, and the byte at 0x11D6 is 0x54 XOR the XOR of
  the same bytes. This gives the base save's stored bytes and the notes'
  example (E2 14 for a table holding 0x00-0x1D).
- **Changes.** The slot table changes in one byte: slot 1 becomes photo 1
  (0x11B2 = 0x00). Both checksum bytes are recomputed, and 0x11B2-0x11D6
  is copied to its echo at 0x11D7-0x11FB. Slot 1's image (0x2000-0x2DFF,
  16 x 14 tiles) and thumbnail (0x2E00-0x2EFF, 4 x 4 tiles) are replaced
  by an authored pattern in the Game Boy's 2-bit tile format (16 bytes a
  tile, two bytes a row with the low bit plane first, the leftmost pixel in
  the high bit), tiles in row order. In the image, the top 7 tile rows hold
  four 4-tile (32-pixel) bands of color 0, 1, 2 and 3 from left to right,
  and the bottom 7 rows hold colors 3, 2, 1 and 0. The thumbnail uses
  one-tile bands: its top 2 tile rows run from color 0 to 3 and its bottom
  2 from 3 to 0. Slot 1's owner data (0x2F00-0x2FFF) and the rest of the
  save are kept from the base save.
- **Result.** The written file has SHA-256
  `3c0a6d77375525e82bad7873baab2c7a36a26eff4cfb69a68f298bf83ca89331`.
  It is not published. These rules rebuild it from the base save; check a
  rebuilt file against this hash. Results are in the Game Boy Camera row of
  [Peripherals](PERIPHERALS.md).

## Preparation findings

The pinned [RetroPie source](https://github.com/JagDogger2525/RetroPie-Game-Saves/tree/0570677a392178a07b3e8baf02951ab8c4eb3e3e),
[N64GameSaves outputs](https://github.com/heyjonanderson/N64GameSaves/tree/5356501d464ca33016aede05386f153e6bc7cc9c)
and [5Gen archives](https://github.com/grayhex/5GenSaves/tree/00f279e05e10a06c2f67a58aab3e45baa58fd9ac)
are different representations. Do not infer byte order from the extension alone.
The inspected N64GameSaves `summercart64`/Pak outputs need no additional blanket
word reversal; RE2 retains its unresolved qualification above. Raw RetroPie
EEPROM candidates are used unchanged. Record actual hashes for an active fixture.

### Known word-order conversions

For exactly these source hashes, reverse the bytes within each consecutive
four-byte word once. Each output has the same length as its input. A file already
matching the prepared hash is used unchanged. These identities verify a byte
transformation, not in-game validity.

| Source | Bytes | Source SHA-256 | Prepared SHA-256 |
| --- | ---: | --- | --- |
| [OoT USA v1.0](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/opt/retropie/configs/n64/mupen64plus/save/Legend%20of%20Zelda%2C%20The%20-%20Ocarina%20of%20Time%20%28U%29%20%28V1.0%29%20%5B%21%5D.sra) | 32768 | `1d9babaa0d43b310630105b2ff078e2850165cc6e1f121746d80602b3c671b37` | `a51f6372dd1ac7588f506ef61136f977f4f93b73aee545fe8beb184575116dd3` |
| [Paper Mario chapters 1–4](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/Paper%20Mario%20%28N64%29/Chapters%201-4/Paper%20Mario%20%28U%29%20%5B%21%5D.fla) | 131072 | `8a25c7b72256941fbc5187ef2fd9d41698aa9f68a1cd0886d51a361ff5e6e74b` | `c323c8cc350fe3a3378b9b2e985a44053c768f43c50d05bd7996a657218f68c0` |
| [Paper Mario chapters 5–8](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/Paper%20Mario%20%28N64%29/Chapters%205-8/Paper%20Mario%20%28U%29%20%5B%21%5D.fla) | 131072 | `efc4183c6267755c4346aad846639a1498ebf2d462742b21c63d92e64db5fbde` | `9219afc5f57b9afb8c4671f0d260b0f423787bd2303f9750f9062fff77f03570` |

The Paper Mario packs expose chapter progression around Toad Town/Star Haven,
not eight boss-door checkpoints. Most later slots have modified coin totals.
Select and observe the slot before defining a route or a correctness claim.

### Named archive members

Extract the exact member from each linked 5Gen archive. The payload is already
normalized; do not reverse it again. The archives describe progress as
undocumented/untested. Full-size bytes and a matching hash do not establish a
useful resume point.

| Archive | Member | Archive SHA-256 | Payload bytes / SHA-256 |
| --- | --- | --- | --- |
| [Banjo-Tooie alternate](https://github.com/grayhex/5GenSaves/blob/00f279e05e10a06c2f67a58aab3e45baa58fd9ac/NTSC-U/4f9832d9/cartridge-save/community-nb7e-2770907742f4/summercart64.zip) | `saves/Banjo-Tooie (USA).sav` | `c68bdea9364e62fc528d38a33d7f3318eac31f5a9f60bc47cfd12af2d313544e` | 2048 / `2770907742f461048c4ddfd4c30f91c3c883a911a7ddd2ac1f97c416bda1bc00` |
| [Majora's Mask](https://github.com/grayhex/5GenSaves/blob/00f279e05e10a06c2f67a58aab3e45baa58fd9ac/NTSC-U/8e94f2dd/cartridge-save/community-nzse-bc8dc8ef00b8/summercart64.zip) | `saves/Legend of Zelda, The - Majora's Mask (USA).sav` | `88edcb565b36318992b0430fa3d5b7584e2bc2d05486cbee8abad4d76c33f71e` | 131072 / `bc8dc8ef00b8160e9219d063d1d6a4472da28e321eca85c208a7966927fd8de5` |
| [Perfect Dark EEPROM](https://github.com/grayhex/5GenSaves/blob/00f279e05e10a06c2f67a58aab3e45baa58fd9ac/NTSC-U/bc576a02/cartridge-save/community-npde-03c13371ac88/summercart64.zip) | `saves/Perfect Dark (USA) (Rev 1).sav` | `698725b30a0a1eeab90ab191bfa40485b85873b10e2eb893cada3fdbeb88b906` | 2048 / `03c13371ac88d99681b664b49ddec53f07cc7a4805bf3192144026e48316f94a` |
| [Perfect Dark Pak](https://github.com/grayhex/5GenSaves/blob/00f279e05e10a06c2f67a58aab3e45baa58fd9ac/NTSC-U/bc576a02/controller-pak/community-npde-fddf500e66b8/summercart64.zip) | `cpak_saves/community-npde-fddf500e66b8.mpk` | `4e80b80db2bbf2319b82aebc5b39f28fd65837743f6abf5f913a795e2b55abd0` | 32768 / `fddf500e66b8abe5630665c7fe4df62a552f14781537d789e025914dfc2ac802` |
| [World Driver Championship](https://github.com/grayhex/5GenSaves/blob/00f279e05e10a06c2f67a58aab3e45baa58fd9ac/NTSC-U/1ef07919/controller-pak/community-nwoe-60bdf8413324/summercart64.zip) | `cpak_saves/community-nwoe-60bdf8413324.mpk` | `5c18d250d74c8035a3cda394accf0182d0487bd51a6de8524ec9bdfb581bfc1d` | 32768 / `60bdf8413324a28855ea02e6a32d0bc667834018b304ef95a9b99af7c91f1220` |

### Held inputs and foreign states

Keep these holds visible when choosing alternatives:

- The [RetroPie Perfect Dark file](https://github.com/JagDogger2525/RetroPie-Game-Saves/blob/0570677a392178a07b3e8baf02951ab8c4eb3e3e/opt/retropie/configs/n64/mupen64plus/save/Perfect%20Dark%20%28U%29%20%28V1.0%29%20%5B%21%5D.eep)
  is a 2,000-byte source plus 48 zero bytes. Its SHA-256 is
  `f5dc21d97b26155bd67019e36054453a5ebd91015447b55416abb0181bdbeb94`;
  the expected 2,048-byte length does not remove that hold.
- The ISS 2000 USA-named Pak has SHA-256
  `109df213ab3de36eaf765da4dd283a53d48a81f1813bc8c416dd63a65dbf238e`.
  Static comparison found a PAL note relabeled for USA with allocated payload
  unchanged. The [original PAL listing](https://gamefaqs.gamespot.com/n64/562991-international-superstar-soccer-2000/saves/33816)
  is a separate candidate; the relabeled output is not USA qualification.
- Older padded DK64/Conker sources and the trimmed Pokémon Snap VC object retain
  unresolved semantics. Do not substitute expected-size output for an explicitly
  selected alternative or qualified local save.
- Mischief Makers' selected source targets USA v1.1. Sin and Punishment's save
  traces to the unpatched Japanese cart despite its translated catalog filename.
  Neither a renamed file nor the catalog's ROM identity establishes the pairing.

Foreign-state leads include the [Indiana Jones Meroe/shop transition](https://github.com/gonetz/GLideN64/issues/2473#issuecomment-809526685),
[Wonder Project J2 shop](https://github.com/ares-emulator/ares/issues/1659#issuecomment-2395440098)
and [RE2 graphics scenes](https://github.com/gonetz/GLideN64/issues/2152).
They can help inspect a named scene in the matching source emulator. Bind its version, configuration and
ROM; recover an ordinary save and record a Pinch64 route when useful. Neither the
state format nor a historical bug-state position establishes a clean Pinch64
starting point. Keep ordinary imports, source-state examination and same-build
Pinch64 checkpoint continuation as separate evidence.

This reference supplies candidate inputs only. It adds no downloader, conversion
API, runtime status database or requirement to qualify all listed titles.
