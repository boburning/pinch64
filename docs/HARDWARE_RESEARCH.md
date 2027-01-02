# Automatic hardware configuration research

This audit supports the [shared launch contract](ARCHITECTURE.md#automatic-hardware-configuration)
and [qualification plan](TESTING.md#automatic-hardware-qualification). Sources
below establish observations or research leads at the stated boundaries. The
audit did not run retail images or measure original hardware.

The two embedded tables below each state the content SHA-256 of their
canonical keys and values. Each table key has one record, whose single
identity bullet names the digest or links to the record that does. The
[catalog validator](TESTING.md#automatic-hardware-qualification) checks the
versions, keys, records and content digests. Review a changed value against
its record, update the content digest in the same PR, and decide whether the
change needs a new table version.

## Expansion Pak requirements

The shared host resolver embeds [memory requirements
v1](../crates/pinch64-host/src/cartridge.rs). Each entry means that normal
boot requires 8 MiB. Auto already installs the Pak for unspecified images, so
an entry makes a manual 4 MiB choice report the requirement. Keys are strictly
ordered unique SHA-256 values of complete normalized images. There are no
aliases, revision groups or save assignments. Add a key only with a
reproducible boot comparison, an unspecified memory declaration and a cleared
source record here. Keep disputed facts out of the table.
Content SHA-256 `2080482d973c0f97e6637e266678dd40470c727f70ff8242fb44fd8bba5e8edc`.

### VoidStrider64 v0.6a

- **Identity.** [Author release](https://github.com/Cyd0n1a/VoidStrider64/releases/tag/v0.6a),
  asset `VoidStrider64-v0.6a-alpha.z64`, 42,467,328 bytes,
  SHA-256 `1be35dc8d27ebd803cfecb78e05f17c4d8ecb27542931070acb6917f035ead9b`.
  The locally computed digest matches the published asset digest. The
  `ED` header version 0x10 specifies EEPROM and leaves memory unspecified.
- **Boot requirement.** [Pinch64 observation](https://github.com/boburning/pinch64/issues/39#issuecomment-7663103286)
  on dbc57c4. Run `pinch64 cartridge run --render --fields 150 --scanout base.ppm IMAGE`,
  then repeat with `--expansion-pak` and another output path. Inspect the
  frames. The 4 MiB guest asserts that expanded memory is required. The
  8 MiB guest passes the assertion and displays the SDK logo. The release
  notes independently identify the requirement. This fact covers boot only.
- **Rights.** The table uses Pinch64's own measurement and computed identity.
  No game bytes, graphics, software or third-party database entries are bundled.

### Legend of Blob 64 v0.0.1a

- **Identity.** [Author release](https://github.com/Cyd0n1a/LegendOfBlob64/releases/tag/v0.0.1a),
  asset `legend-of-blob-64-v0.0.1a.z64`, 212,992 bytes,
  SHA-256 `e5b75eaefae05c4f9c9e5159615cc590916a46265358caf40209e131570e4500`.
  The computed digest matches the published asset digest. The `ED` header
  version 0x20 specifies EEPROM and leaves memory unspecified.
- **Boot requirement.** [Pinch64 observation](https://github.com/boburning/pinch64/issues/39#issuecomment-7665365798)
  on 311f37a. Run `pinch64 cartridge run --render --fields 40 --scanout base.ppm IMAGE`,
  then repeat with `--expansion-pak --fields 100` in place of `--fields 40`
  and another output path. The 4 MiB guest shows its memory assertion.
  The 8 MiB guest reaches the arena. The release notes and
  [startup check](https://github.com/Cyd0n1a/LegendOfBlob64/blob/v0.0.1a/src/main.c#L8-L11)
  independently identify this boot requirement.
- **Rights.** Only Pinch64's measurement and computed identity are included.
  No game data or third-party database entries are bundled.

### Majora's Mask, US retail

- **Identity.** NZSE revision 0, 33,554,432 bytes, normalized SHA-256
  `efb1365b3ae362604514c0f9a1a2d11f5dc8688ba5be660a37debf5e3be43f2b`.
  CIC 6105/7105, NTSC, FlashRAM, memory unspecified in the header. The
  privately held image's MD5 equals the matching project's
  [US compressed retail checksum](https://github.com/zeldaret/mm/blob/c632c7afa7c1501e44cff42e5f45f8ef14d40b69/baseroms/n64-us/checksum-compressed.md5).
  Use a lawful local copy.
- **Boot requirement.** [Pinch64 observation](https://github.com/boburning/pinch64/issues/34#issuecomment-7824604875)
  on cd84553e. Run `pinch64 cartridge run --render --fields 300 --scanout base.ppm IMAGE`,
  then repeat with `--expansion-pak` and another output path. Inspect the
  frames. The 4 MiB guest shows the game's own "N64 Expansion Pak not
  installed" screen. The 8 MiB guest shows the title intro. The linked
  observation also records that the 8 MiB guest creates a file on FlashRAM,
  reaches player control in the Lost Woods and offers the saved file (File 1,
  three hearts) after a cold reload. Nintendo's
  [Japanese product page](https://www.nintendo.co.jp/n01/n64/software/nus_p_nzsj/normal/index.html)
  states the same requirement for the Japanese release. It is not evidence
  for this revision. This fact covers boot of this revision only. Optional
  rumble needs separate evidence.
- **Rights.** Only Pinch64's measurement and computed identity are included.
  No game data, captures or third-party database entries are bundled.

## Games with no cartridge save

- **Observation.** On `05f573d` and `bf7113de`, headless, reference CPU,
  8 MiB, with a formatted Controller Pak in port 1 and scripted input, 279 of
  482 retail images had no cartridge save. 86 of those wrote to the Pak within
  a few thousand fields. No image halted with the Pak in place. The rest may
  never use one, or may not have reached a save, so this is no recommendation
  for any exact image.
- **Status byte.** In a sample of longer runs, 26 cards held notes. In 10 of
  them the note's status byte was not 2 but `0x82`, `0x3f`, `0x0a` or
  `0xbf`. Bit 1 was set in all of them, and the allocation was consistent.
  Read bit 1 as written and ignore the others.
- **Mounting.** The card belongs to one game, and a game can repair one
  allocation table from the other. Mount a card with an intact ID and one
  checksummed table. Refuse it otherwise, because a game can then format it.
  The listed games keep their stricter checks.
- **Interrupted writes.** libdragon finishes one table before the other. The
  SDK alternates between them in 32-byte blocks, and the checksum is in the
  first. In one retail image on `96a74e9`, the card matched this order after
  exactly two block writes, for one field, with neither checksum valid. Play
  that ends there leaves a card that Auto refuses, so restoring an earlier
  one must accept it as the card to replace.

## Games with a cartridge save

- **Rumble is not safe for every game.** On `fa735fb8`, headless, reference
  CPU, 8 MiB, with a Rumble Pak in port 1 and scripted input for 1,800
  fields, no image of 98 US retail games with a cartridge save halted, and 95
  went on past startup. Two games stop at a Pak error (header IDs `NBC` and
  `NCU`), and one never shows a picture (`NKI`). All three start with an
  empty slot, and `NCU` also with a Controller Pak.
- **Known rumble.** Auto uses the header IDs that ares v134 marks with both a
  save chip and a Rumble Pak
  ([table](../crates/pinch64-host/src/rumble_games.rs)). None of the three
  above is among them. 35 Japanese and European images from the table also
  went on with a Rumble Pak, for 1,200 fields. The Mupen64Plus game database agrees for each of the
  titles that match by name, about 100. An ID outside the table gets
  no Rumble Pak.
- **Rumble for every player.** When Auto gives port 1 a Rumble Pak because of
  the header ID, ports 2–4 get one too, also in an exact image listed below
  with a port 1 Rumble Pak. On `f8c96a24a`, headless, Fast,
  8 MiB, draws discarded, 100 images, 97 of them with IDs from the table, ran
  for 4,801 fields with four controllers and scripted input, with a Rumble
  Pak in port 1 and then in all four. None halted either way, and controller
  1 stayed in use, though `NVLE` read all controllers in a quarter fewer
  fields with four Paks, which wasn't looked into. Pictures weren't viewed. Motors on ports 2–4 ran in eight:
  on all three for `NDYE` and `NRCE`, on one for `NKAE`, `NKGE`, `NMFJ` and
  `NW4E`, and for a single field on port 4 for `CZLJ` and `CZLE`. The input
  chose no multiplayer mode, so more games may use them. 15 of
  the images also went on for 3,301 fields from a state made with the one
  Pak and loaded with four, and the other way round. None halted. With the
  added Paks, motors on ports 2–4 then ran in `NDYE`, `NKGE`, `NMFJ` and
  `NW4E`, but not in `NRCE` and `NKAE`, which ran them when started with
  four. So a game may not use a Pak right after such a load.
- **Progress on the Pak.** That ares file marks 60 header IDs with both a
  save chip and a Controller Pak. One image of each was started with an empty
  slot, and within 1,500 fields 11 said that they can't save without a
  Controller Pak. Some do so with a Rumble Pak too. The save chip then holds
  only smaller data. Another 23 of the 60 are marked with rumble as well. On
  `f771db6f`, headless, Fast, 8 MiB and drawn, 22 of them and `ND3` ran for
  2,401 fields with a Rumble Pak and with a card. `NDY` was left out. Two more
  need a card:
  - `NCG` checks the slot at startup. It says that game data can be saved with
    a card, blank or used, and that it can't with a Rumble Pak. With an empty
    slot it only says that there is no Pak. No run got as far as a save.
  - `NGL` asks for a Controller Pak at the start of a new game, with a Rumble
    Pak and with an empty slot. With a card it creates its note.
  - `NKA`, `NFG` and `NFY` gave no warning in ordinary versus play.
    On `457089f1` with Auto rumble, the games warned that progress
    could not be saved in Master Challenge (`NKAE`) and the board modes
    (`NFGE`, `NFYJ`). The scripted Linux player service probes used Fast,
    8 MiB and one revision per ID, with draws skipped between observations.
    With a Controller Pak, winning an ordinary bout in each game left
    the player note unchanged. In `NKA`, a named best time returned from
    EEPROM with rumble alone. Beating the master, learning a move and
    quitting with save changed the note. Losing the next challenge
    instead can cost the learned move.

  Auto gives these 16 IDs a Controller Pak for progress even though each
  has a cartridge save. A game that asks later than these runs went would
  be missed.
- **Open with rumble.** These IDs use a card too, but get a Rumble Pak from
  Auto:
  - `NNB` offers to save only minimal statistics on the cartridge.
  - `NTR` can't save ghosts and paint shop data, and says so. `NVP` keeps win
    records on a card. `NPD` creates a note. Auto prefers rumble to extras.
- **Extras on the Pak.** The other 26 IDs with both can have an empty slot,
  because no rumble is known for them or for some of their releases. On
  `f771db6f`, headless, Fast, 8 MiB, 43 images of them ran for 4,801 fields
  with an empty slot and with a formatted card, twice with different scripted
  input. None halted, and all kept reading the controller. A Pak can still
  hide progress: `NBC` offers its one cartridge save without a Pak, and with
  one only the four files on the card. So one image of each of 24 IDs then ran
  for 1,501 fields each way, 5 from an existing save and 19 from the save that
  its own scripted run left. Two of those were still erased, and several held
  little more than a header. `NB6`, `NBM`, `NCU`, `NDA`, `NKT`, `NSI` and
  `NWR` showed their progress with a card in the slot as well. Auto gives them
  their own Controller Pak. `NCU` first asks to create its note. For the
  others no progress was seen either way, often because the save held none, so
  their slot stays empty. Other releases of the seven weren't checked this
  way. That a game uses a Controller Pak comes from the ares file. Only for
  `NKT` was an extra stored and read back, on `f771db6f`: it saved a ghost,
  and after a cold start offered it with that card, but not with an empty slot.
- **Changed medium.** Some patches change the ID's first character from `N` to
  `C`. An unlisted `C` ID uses the save chip, accessory and clock facts of its
  `N` ID (`CartridgeImage::board_id`). `CP2` and `CPS` are listed, because
  they are other games than `NP2` and `NPS`.
- **Scope.** A header ID covers every release and patch that keeps it, so this
  is no recommendation for an exact image.

## Controller accessory recommendations

The shared host resolver embeds [controller accessory recommendations
v1](../crates/pinch64-host/src/cartridge.rs). Each key is the SHA-256 of a
complete normalized image, with one recommendation per guest port. Use a verified
save card only on a safely bound storage path. Apply an optional Rumble Pak
to a present standard controller with an unassigned Auto
slot. Honor explicit choices and existing media assignments first. For an
unknown digest, give port 1 a Controller Pak if [the game has no save on a
cartridge](#games-with-no-cartridge-save) or disk, or [can't save its progress
there](#games-with-a-cartridge-save). If it has one, give port 1 a
Rumble Pak only when its header ID is [known to use
one](#games-with-a-cartridge-save), and ports 2–4 as well, or else
a Controller Pak only when the ID is [listed for
extras](#games-with-a-cartridge-save). Leave the other unassigned Auto slots
empty. Host vibration is a separate output route.
Content SHA-256 `e964d53ff5d4c0d20d6951e402abc4520f4a9ded3da74c9d9e49f7501356784c`.

### VoidStrider64 v0.6a rumble

- **Identity and rights.** Use the [exact v0.6a release above](#voidstrider64-v06a).
  Only the measured digest and Pinch64 observations inform this entry.
  The release source connects [the Z action](https://github.com/Cyd0n1a/VoidStrider64/blob/1b4994bb7c191334e009e349e9541136d39cadcf/src/main.c#L297-L308)
  to [port 1 rumble](https://github.com/Cyd0n1a/VoidStrider64/blob/1b4994bb7c191334e009e349e9541136d39cadcf/src/input/rumble.c#L39-L43).
- **Port 1.** On Pinch64 `4f3501e`, use the release libretro RDP core,
  reference CPU and a C frontend with a rumble callback on Linux x86-64
  with Mesa llvmpipe. Cold boot with fresh EEPROM, Auto 8 MiB and four
  joypads. Give port 1 a Rumble Pak and leave ports 2–4 empty and neutral.
  In `retro_run` calls from 1, send port 1 neutral 300, N64 B 8, neutral 60,
  Start 8, neutral 45, N64 Z 8, neutral 50 (RetroPad Y, Start and L2).
  Expect nine strong pulses on port 1 only, first on at 425 and last off
  at 452. Repeat with no Pak. Both runs enter gameplay and spend the charge,
  with no motor callbacks on the empty slot.
- **Scope.** The accessory is optional. Physical vibration, other revisions
  and sustained play require separate evidence.

### Star Fox 64, US revision 1

- **Identity and rights.** NFXE revision 1, 12,582,912 bytes. The normalized
  SHA-256 of the privately held cartridge image is
  `385bcf1901ed12fb1152f3c227d1968cc54ae41e8566da66695df71af40a573f`.
  [Revision cross-check](https://github.com/sonicdcer/sf64/blob/65eacdc7708fcfdda2d9a044ceaf55e0d62b5061/README.md#L16)
  · [US booklet, Rumble Pak section](https://www.world-of-nintendo.com/manuals/nintendo_64/star_fox_64.shtml).
  Only measured identity and observations are included.
- **Port 1.** Use the `cec3d4ad` release libretro RDP core on Linux x86-64
  with llvmpipe, reference CPU, native RSP, Auto 8 MiB and fresh 512-byte
  EEPROM. Connect one joypad with an explicit Rumble Pak. Capture the
  frontend rumble callback. From `retro_run` call 1, hold Start on calls
  345–354 and 474–482, full right on the left stick on 629–638, N64 A
  on 709–716, Start on 873–880, N64 A on 1,054–1,061 and Start on
  1,251–1,258, 1,412–1,421 and 1,837–1,844. Use neutral input otherwise.
  Watch the start of Corneria through call 5,650. Expect 13 strong pulses
  on the first port, first on at 5,566 and last off at 5,632.
- **Control.** In [paired Expert flights](https://github.com/boburning/pinch64/issues/34#issuecomment-7763210195),
  steering away from a hit also removed its pulse. With an empty slot the
  same route reached play without motor commands. Keeping the Rumble Pak
  attached and withholding the host callback preserved every frame, audio
  sample and save byte. This optional accessory has no bearing on the
  cartridge save board. Other revisions, multiplayer and physical vibration
  need separate evidence.

### Super Mario 64, Japan revision 3 (Shindou Edition)

- **Identity and rights.** NSMJ revision 3, 8,388,608 bytes. The normalized
  SHA-256 of the privately held cartridge image is
  `f8807b5e28f1b1a31c5d3675d23ece73f949ccb553dcbb07972666a1e76adfa2`, which
  matches the verified No-Intro record for the Shindou Edition. The matching
  source, whose [Shindou checksum](https://github.com/n64decomp/sm64/blob/9921382a68bb0c865e5e45eb594d9c64db59b1af/sm64.sh.sha1)
  equals that record's SHA-1, [enables rumble](https://github.com/n64decomp/sm64/blob/9921382a68bb0c865e5e45eb594d9c64db59b1af/include/config.h#L34-L35)
  for this build and the iQue build, not the original Japanese, US or
  European builds. It [queues rumble when Start is pressed at the title](https://github.com/n64decomp/sm64/blob/9921382a68bb0c865e5e45eb594d9c64db59b1af/src/menu/title_screen.c#L173-L176)
  and on [file select clicks](https://github.com/n64decomp/sm64/blob/9921382a68bb0c865e5e45eb594d9c64db59b1af/src/menu/file_select.c#L661-L665).
  Only measured identity and observations are included.
- **Port 1.** On Pinch64 `5357eef`, use `pinch64 cartridge run --render
  --fields 900 --rumble-pak --format json` from the headless RDP build on
  Linux x86-64 with llvmpipe, reference CPU, 4 MiB (the headless default,
  no `--expansion-pak`) and fresh EEPROM. In the `--input` script hold
  controller 1 at rest and press Start (`0x1000`) on script fields 100–103,
  200–203, … 800–803, counted from 0. Expect the motor on at the end of 48
  requests, counted from 1, the first 604 and the last 753. The run reaches
  the opening cutscene after file select without a halt.
- **Control.** The original Japan release, normalized SHA-256
  `9cf7a80db321b07a8d461fe536c02c87b7412433953891cdec9191bfad2db317`
  with the same game code, run with the same script and Pak, never turns the
  motor on, and every field's picture and audio equal its run with an empty
  slot. The Shindou build's picture and audio do differ between a Rumble
  Pak and an empty slot, so its evidence compares revisions, not slots.
  With an empty slot the Shindou build still reaches the same opening
  cutscene without a halt, and both of its runs write the cartridge EEPROM. [Pair observation](https://github.com/boburning/pinch64/issues/34#issuecomment-7824599591)
- **Scope.** The accessory is optional, and the cartridge EEPROM stays the
  save board. The evidence is the guest motor bit in menus. Gameplay rumble,
  the frontends' host haptics route, other revisions and physical vibration
  need separate evidence.

### Driving Strikers 64 1.03

- **Identity.** `release_103` asset `drivingstrikers64.z64`, 16,547,840 bytes.
  Pinch64 measured the normalized SHA-256 as
  `b1b8475b0b3d7ee0f9f554f1818305d347ebb0e5453918c0801d7788bf7b1185`.
  [Author release](https://github.com/SpookyIluha/Driving-Strikers-64/releases/tag/release_103) · [Compatibility observations](compatibility.json)
- **Port 1.** On Pinch64 `a93d4da`, use the release libretro RDP build with the
  reference CPU and standalone C frontend on Linux x86-64 with Mesa llvmpipe.
  Cold boot with fresh EEPROM, Auto 8 MiB and four joypads with Rumble Paks.
  In `retro_run` calls, keep ports 2–4 neutral and send port 1 neutral 860,
  Start 8, neutral 90, A 8, neutral 80, A 6, neutral 170, A 10, neutral 173.
  Expect strong port 1 pulses at the title and through Quick Match team
  selection. This timing then reaches a guest RSP high-priority queue timeout
  before Choose Stadium. [Port 1 observation](https://github.com/boburning/pinch64/issues/39#issuecomment-7673754626)
- **Ports 2–4.** Repeat the cold boot with port 1 neutral 877, Start 9,
  neutral 85, A 10, neutral 88, A 10, neutral 155, A 10, neutral 181.
  At Choose Stadium, send A 10 and neutral 168 to reach Team Assign. Save state.
  Send Start for three calls on ports 2–4 together, then neutral for 20.
  Expect each joining port to request strong vibration at call 1606 and stop
  at 1613. Restore and send Start for nine calls on port 3 alone, then neutral
  for 18. Expect only port 3 to join and pulse. Qualification covers the menu
  route and emulated callbacks in this harness. [Team Assign observation](https://github.com/boburning/pinch64/issues/39#issuecomment-7673791438) · [Release menu code](https://github.com/SpookyIluha/Driving-Strikers-64/blob/cf540504068368970440095a330678766695c689/src/menu.c#L284-L316)
- **Optional scope.** An earlier Linux SDL run on `20064ef` with an empty port
  1 Pak slot reached Quick Match kickoff, moved the ball, paused and resumed.
  The recommendation covers optional menu rumble on all four guest ports.
  Physical haptics, frontend device mapping and sustained gameplay would need
  separate qualification. [Quick Match without a Pak](https://github.com/boburning/pinch64/issues/39#issuecomment-7663259049)
- **Rights.** The table includes Pinch64's measured identity and observations
  only. Obtain the game asset from the author's release, whose notes record
  the original developers' distribution approval. [Release notes](https://github.com/SpookyIluha/Driving-Strikers-64/releases/tag/release_103)

### Free64Doom v0.23

- **Identity and rights.** Pinch64 measured the complete normalized
  `FREEDOOM.z64` (27,557,888 bytes) from the [author release](https://github.com/RetroGamer02/free64doom/releases/tag/v0.23).
  SHA-256 `0c8036b2176228e8a9fdfced918799b073c755ab5aa76b93dd056245c1c36fbe`.
  Include only the measured identity and observations. No game or save data.
- **Before play.** At startup the guest [formats a card it considers
  unformatted](https://github.com/RetroGamer02/free64doom/blob/09d331459e967bb9fe95621e2529373e7d9878e7/src/i_main.c#L64-L79)
  on [controller 1](https://github.com/RetroGamer02/free64doom/blob/09d331459e967bb9fe95621e2529373e7d9878e7/src/i_main.c#L159).
  This includes some [damaged cards with existing data](https://github.com/boburning/pinch64/issues/34#issuecomment-7679471572).
  During boot and reset, libretro Auto leaves the slot empty unless the
  actual card passes the host's one-bank format and allocation checks
  and its ID checksum is at most `0xfff2`. The guest reformatted a test
  card with a wrapped inverse even though the generic reader accepted it.
  See [libdragon's widened subtraction](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/src/joybus/mempak.c#L105-L117).
  The frontend can supply different bytes after loading content, so check
  again before the first run even after early serialization. The check
  cannot verify note contents. Back up saves before explicit selection.
- **During state load.** A manual checkpoint can carry an unverified card
  into an Auto session before startup. In the Linux libretro replay, a
  flipped ID checksum byte or two bad allocation table checksums each
  led to the guest clearing an existing note without input. A bad primary
  checksum alone left the bytes unchanged. [libdragon accepts either
  table](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/src/joybus/mempak.c#L606-L648)
  and [updates the alternate copy first](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/src/joybus/mempak.c#L993-L1018).
  For this revision, require the same stable one-bank ID as at boot, at
  least one checksummed table and no conflicting save name. The ID check
  is conservative. A valid checksum alone does not establish allocation
  consistency or ownership.
- **Port 1, single-player save.** The [port matches the WAD stem as a prefix](https://github.com/RetroGamer02/free64doom/blob/09d331459e967bb9fe95621e2529373e7d9878e7/src/g_game.c#L1246-L1309)
  and [can delete the first matching note before writing](https://github.com/RetroGamer02/free64doom/blob/09d331459e967bb9fe95621e2529373e7d9878e7/src/g_game.c#L1516-L1598).
  In a [rendered replacement on Linux](https://github.com/boburning/pinch64/issues/412#issuecomment-8067917938)
  both allocation tables agreed on an empty card while the game wrote
  the new data into free pages. The directory entry came last. An empty
  directory alone cannot tell an idle card from a save in progress.
  [Save Game replaced a FREEDOOMX note](https://github.com/boburning/pinch64/issues/36#issuecomment-7688109611)
  but preserved FREEDOONX. The ordinary note uses game code `00 00 00 41`
  and [company code E5](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/src/joybus/mempak.c#L948-L951)
  with no extension. Qt warns when a numbered card has a matching prefix
  with a longer name, an extension or different codes. Identical metadata
  cannot establish ownership or identify the payload.
  Libretro uses the frontend's existing per-content port 1 region. Qt Auto
  uses a dedicated card bound to the normalized game and card ID. It checks
  the same format on open and restart. Shared numbered cards still require
  explicit selection. With a numbered card saved as the controller 1
  default, ordinary Qt startup could silently expose its contents to
  formatting. On Linux, 1,280 bytes of a 32 KiB card filled with `0x59`
  changed by the end of a 220-field run without input. Qt now pauses at
  tick zero for this release if the mounted card contains nonzero data
  and fails the same checks. The player can remove it or explicitly
  accept the risk. See the [Qt card guide](https://github.com/boburning/pinch64/blob/99d88dce01208e87186348cb3e2c3f48485e5635/frontend/qt/README.md).
  No claim about cartridge boards, later levels, other releases or other WADs.
- **Reproduce** the [Linux observation](https://github.com/boburning/pinch64/issues/39#issuecomment-7679100676)
  on `35edc8d`, reference CPU, libretro RDP, Mesa llvmpipe, 8 MiB, fresh
  save memory and four joypads. Set port 1 to memory and other slots to none.
  In `retro_run` calls, keep ports 2–4 neutral. On port 1 send neutral 390,
  Start 10, neutral 24, twice (C-Down 10, neutral 24), C-Down 10, neutral 95,
  D-Up 16, neutral 15, Start 10, neutral 24, three times (D-Down 9, neutral 18),
  then C-Down for 9 three times with neutral intervals of 25, 30 and 35
  respectively after each press. C-Down uses maximum positive right-stick Y.
  Expect “Saved game to mempak” at call 860. With no Pak expect a missing
  or bad Pak and unchanged save memory. After another 180 neutral calls,
  carry just the successful frontend save memory to a fresh process.
  Send neutral 390, Start 10, neutral 24, twice (D-Down 9, neutral 18),
  C-Down 9, neutral 25, C-Down 9 and neutral 140. Expect “Loaded game from
  mempak” over the level at call 661. Repeat with all four slots on Auto
  on builds containing the recommendation.

### Doom 64, US revision 0

- **Identity and rights.** NDME revision 0, 8,388,608 bytes, normalized SHA-256
  `d3404a7e8ca9d20ba034651932e67aa90c6c475c5f4738f222cd1e3056df935f`.
  Pinch64 measured this private retail image and the transactions below.
  Use a lawful local copy. Keep game data, saves and captures private.
  The [US booklet, page 8](https://www.emulation64.net/pdf/N64%20-%20Doom%2064%20%28Anglais%29.pdf#page=8)
  describes the one-time note prompt. The [password load on page 11](https://www.emulation64.net/pdf/N64%20-%20Doom%2064%20%28Anglais%29.pdf#page=11)
  needs a populated note. Creating a note does not record a completed level.
- **Controller 1.** [First creation](https://github.com/boburning/pinch64/issues/497#issuecomment-7766647152)
  at `c5669de8`, Linux x86-64, llvmpipe, release libretro RDP core with
  default CPU and RSP, NTSC, Auto 8 MiB, one joypad and a newly formatted
  Controller Pak. Start at zero-based `retro_run` indices 311–320 and
  415–422, A (RetroPad B) at 532–540 and 650–658, otherwise neutral.
  Expect New Game to offer note creation. After accepting, expect difficulty
  selection and 121 free pages. Start a fresh process with only that save
  memory and omit the final A. Expect difficulty selection without the prompt.
  With no Pak the game also offers difficulty selection but creates no note.
  For a [separate cold load with progress](https://github.com/boburning/pinch64/issues/13#issuecomment-7766304832),
  select Options → Password and press C-Left and C-Right together.
  The imported card in that check was labeled US revision 1. Only the
  revision 0 cartridge was exercised.
- **Media safety.** The [16-card comparison](https://github.com/boburning/pinch64/issues/34#issuecomment-7767230914)
  found changes to a damaged ID, directory or allocation tables before input.
  With a missing game code the guest released both pages and later overwrote
  their contents. Check media before boot. A consistent full card can still
  be used. The game kept it unchanged on this route and offered its Pak menu.
  The [initialization](https://jrra.zone/n64/doc/n64man/os/osPfsInitPak.htm)
  and [note lookup](https://jrra.zone/n64/doc/n64man/os/osPfsFindFile.htm)
  documentation provide independent context for the format and key.
- **Note.** The exact key is game code `NDME`, company `5D`, four zero
  extension bytes and name bytes `1d 28 28 26 0f 16 14` padded to 16 with
  zeros. Even a change in the last padding byte left the other note intact.
  With a matching key the guest read all the pages in a one-, two- or
  three-page chain and picked the first of two duplicates. Accept at most
  one match of the observed two-page size, including fragmented chains.
  During creation the key and allocation appeared on call 683 counting from
  one. The guest set directory byte 8 to 2 on call 684. A [cold start from
  call 683](https://github.com/boburning/pinch64/pull/1298#issuecomment-7768441095)
  offered to create another note, then reported a bad Pak. Only resume
  that entry with its in-flight game state. A [manual startup state](https://github.com/boburning/pinch64/pull/1298#issuecomment-7768844687)
  can contain the same bytes. Libretro records whether the card passed
  automatic checks at insertion when that distinction matters. Qt can
  restore a verified copy over the interrupted card when both tables
  agree and the owner still matches.
- **Allocation tables.** The [SDK checksum](https://github.com/n64decomp/libreultra/blob/1aca5c13ca041cef86f8dc194b727361dad9c09b/src/io/contpfs.c#L221-L266)
  includes both bytes of each link from page 5 through 127. Verify zero
  bank bytes in both copies even when resuming with one bad checksum.
  Then summing page bytes alone gives the same result. Two different
  checksummed tables are ambiguous. Verify ownership separately. No claim
  about password integrity, other revisions or rumble.

## Special devices

Version 1 uses the existing [public No-Intro catalog](../site/catalog/manifest.json)
(system 24, 20261112-143258, [terms](https://datomatic.no-intro.org/terms.html#Data))
for identity only. Each of the four complete big-endian images matched both its
catalog record and the revision 0 observation in the [inventory](compatibility.json).
The host build uses the manifest-checked reader and includes the selected
identities in the session fingerprint. Recheck the full matches when updating
the catalog. Only the normalized image digest selects hardware at run time.
No header, filename, regional alias or inferred Game Boy pairing qualifies.
The placement facts below come from Pinch64 observations. No game content,
third-party accessory table or save is included.

* Game 1 (0283, US) needs the Voice Recognition Unit for normal speech play.
  Keep the pad on port 1 and attach the unit on port 4. In the
  [talk scene](https://github.com/boburning/pinch64/issues/399#issuecomment-8259521201)
  on both engines, holding Z and saying the selected word produced a reaction.
  Saying it outside the listening window did not.
* Game 2 (0165, Japan) can reach the same menu and cursor
  [with or without the mouse](https://github.com/boburning/pinch64/issues/400#issuecomment-7899337844).
  A pad on port 1 and a mouse on port 2 let the player
  [move, open and cancel in the editor](https://github.com/boburning/pinch64/issues/400#issuecomment-8259515338).
  Leave pointer capture to the player.
* Games 3 and 4 (0576 and 0583, US) keep the controller on port 1.
  The optional Transfer Pak sits in that pad. Compare the
  [baseline runs](https://github.com/boburning/pinch64/issues/398#issuecomment-7646419061),
  [cartridge checks](https://github.com/boburning/pinch64/issues/398#issuecomment-7890423237)
  and [replay](https://github.com/boburning/pinch64/issues/421#issuecomment-8259607169).
  Leave the slot empty on fresh starts for both games. These optional
  modes need a user-selected cartridge. The earlier game 3 recommendation
  remains available for recorded starts on that exact revision only.
  Game 4 has a
  [connector warning](https://github.com/boburning/pinch64/issues/398#issuecomment-7891318802)
  in cartridge mode with an empty Pak. Use an explicitly selected
  compatible cartridge for that mode. The earlier results are mode evidence,
  not a hardware comparison or a fresh qualification of every menu.

## Pinch64 audit

Reviewed [main at `32dcc22`](https://github.com/boburning/pinch64/tree/32dcc2211930db871b21c77cedb23844b9aa6b4d)
on December 9, 2026, after the peripheral, multiplayer and product audits.
[Project #3](https://github.com/users/boburning/projects/3) had 83 cards and
the repository had 59 open and 26 closed issues across seven milestones.
M2-02, M2-06 and M5-02 were in progress. M5-01 was Ready. The affected M4
work packages were in Backlog. Review live status on the board.

| Existing owner | Coverage and remaining selection work |
| --- | --- |
| M2-02 [#27](https://github.com/boburning/pinch64/issues/27) | `CartridgeImage` already normalizes three raw byte orders and hashes every normalized byte with SHA-256. Existing boot accepts explicit 4/8 MiB configuration. The ares-derived save lookup uses header ID, region and revision, and the `ED` declaration path interprets the homebrew save nibble. Neither path proves retail full-image identity. The existing cartridge/save implementation remains M2's foundation. [Loader and save selection](https://github.com/boburning/pinch64/blob/32dcc2211930db871b21c77cedb23844b9aa6b4d/crates/pinch64-core/src/cartridge.rs) · [Board table](https://github.com/boburning/pinch64/blob/32dcc2211930db871b21c77cedb23844b9aa6b4d/crates/pinch64-core/src/save_boards.rs) |
| M2-06 [#31](https://github.com/boburning/pinch64/issues/31) | The shared cartridge session models a live pad on port 1, pads the host connects on ports 2–4, and an optional Controller Pak or Rumble Pak in each port's slot. Headless diagnostic restore already checks identity and startup hardware. Full port/accessory and rendered-checkpoint evidence is staged. Port mapping, auto selection and writes to files have separate owners. [Current host session](ARCHITECTURE.md#cartridge-host-session) |
| M4-01 [#34](https://github.com/boburning/pinch64/issues/34) | The issue already calls for exact normalized identity, required hardware and optional advice. The gaps were common precedence, evidence and data governance, safe legacy convergence, per-port choices and an explicit scoped beta gate. |
| M4-02/03 [#35](https://github.com/boburning/pinch64/issues/35) [#36](https://github.com/boburning/pinch64/issues/36) | Four ports, ownership, swaps, durable saves and snapshot recovery were planned. Specify resolution and persistence handoffs and what happens on a refused swap or changed catalog. Existing standalone Pak files and libretro combined SRAM need compatible handling. |
| M4-05/06/09 [#12](https://github.com/boburning/pinch64/issues/12) [#13](https://github.com/boburning/pinch64/issues/13) [#370](https://github.com/boburning/pinch64/issues/370) | The Android bridge remains diagnostic. Libretro currently inserts Pak 1 and preserves inactive regions in frontend-owned save memory. Its cartridge device setter and serialization are unfinished. Desktop has diagnostic launch paths. Each product adapter needs the shared result and distinct host authority. |
| M4-07, M5 and M6 | Restore/rewind and multiplayer already have a deterministic timeline and confirmed effects contract. Add resolution, version and media agreement at that boundary. M5 owns reusable behavior cohorts and compatibility observations. M6 already owns later peripheral families and replay/online features. No additional package is needed. [Plan](IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages) |

## Joey64

Reviewed [Joey64 at `fab37cc`](https://github.com/JoeysRetroHandhelds/Joey64/tree/fab37cc9e386797db19f2d62d8068ca1ec3df150).
Its offline launcher provides a close workflow precedent.

| Area | Observed implementation and Pinch64 disposition |
| --- | --- |
| Generation | `make-pakdb.py` reads explicit `Rumble=Yes`, `Mempak=Yes`, save type and bounded `RefMD5` inheritance from Mupen. It emits sorted normalized z64 MD5 tables for Rumble, Controller-Pak-only and Stadium Transfer defaults. It uses a cleaned short-title consensus among verified GoodN64 labels to fill No-Intro gaps, a Nintendo64EVER inclusion list to exempt possible rumble games from its Controller-Pak-only list, and name rules for Stadium regional releases. Reuse reproducible offline generation and per-field source tracing. Treat name and inheritance matches as research candidates. [Generator](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/devtools/make-pakdb.py) |
| Audit and corrections | F-M1 found common No-Intro dumps fell back to Controller Pak, including Paper Mario (Europe) and GoldenEye 007 (Japan, Switch Online). The fix recorded 28 additional No-Intro matches and excluded ambiguous cases like original versus Shindou Mario/Wave Race and Pak-saving titles. Upstream omission still misclassifies cases such as Rayman 2, Castlevania and Gex 64 unless independently checked. Joey64 records an adverse Rumble configuration for Cruis'n USA and a provisional empty-slot workaround for Pro Mahjong Kiwame 64. Preserve the observation and limit, with an exact trigger and removal criterion for any Pinch64 workaround. [Audit F-M1](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/app-parts/partF.md) · [Fix log](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/FIXES.md) · [Game findings](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/gamedb/games.json) · [Kiwame discussion](https://github.com/ares-emulator/ares/issues/2321) |
| Per-player choices | Global and per-game settings expose Auto, Controller, Rumble, Transfer and None. The launcher resolves each port and sends a concrete option. Unknown images default to Controller Pak. The Controller-only rule also replaces a selected Rumble Pak and the UI disables that selection for known entries. Retain the per-port affordance and reason. Pinch64 preserves an explicit supported choice and explains the conflict before continuing. [Controls store](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/controls/ControlsStore.kt) · [Pak workflow](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/screens/PaksPopup.kt) |
| Transfer and special devices | The app can prepare four distinct GB ROM/save pairs at startup for explicitly configured Transfer Paks. A failed selected save mount leaves the Transfer Pak attached without a GB cartridge for that session and explains why. The generated GB title groups rely on a secondary compatibility list, name matching and known partners, with a broad chooser when no group exists. Selecting different GB data during play requests restart. Auto Transfer can produce an empty Pak. Mouse automation uses an exact MD5 list for Paint Studio variants and a startup option, with an explicit environment override. Bio Sensor Auto on Tetris 64 is port 1, with an approximated pulse in the core. These examples expose media, identity and signal requirements. They do not establish compatibility with every preferred title, disk conversion or camera operation. [Transfer generator](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/devtools/make-tpakdb.py) · [GB chooser](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/screens/TransferPakPopups.kt) · [Startup and reload](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt) |
| Runtime and tests | Pause UI changes are sent to core options for a later frame. This is a user action. The reviewed launcher has no command-driven intent detector. Tests cover MD5 normalization, unknown and Kiwame fallback, Stadium selection, explicit override, Bio port and mouse exceptions, and Cruis'n USA versus Rayman 2. These are policy and lookup regressions. SI/Pak transaction boundaries, media lifecycle and canonical replay need separate evidence. [Controls tests](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/test/java/com/joeysretro/joey64/controls/ControlsTest.kt#L383-L427) |

I ran both Joey64 generators twice using the launcher revision above and the
[core INI at `cb4ff9e`](https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/mupen64plus-core/data/mupen64plus.ini).
All four outputs matched both each other across runs and the committed assets
byte for byte. This reproduces the selection data, including 28 Rumble entries
inferred by short title. It supplies no additional evidence about those
revisions' guest behavior.

## Other implementations

| Comparator | Finding and relevance |
| --- | --- |
| Mupen64Plus | Normalizes input before MD5. Its header-CRC fallback, `RefMD5` inheritance and defaults can cause apparently confident settings without explicit evidence. For unknown cartridge entries, ordinary defaults include Controller Pak and rumble as allowed and 4 Kbit EEPROM unless the advanced homebrew header specifies a save. The core combines save and RDRAM settings with allowed Pak implementations and the input plugin's actual choices. SDL ships manual memory/rumble switches. INI compatibility and timing fields have different policy meaning from hardware claims. [ROM selection and database reader](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/main/rom.c) · [Core attachment](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/main/main.c#L1641-L1712) · [SDL input](https://github.com/mupen64plus/mupen64plus-input-sdl/blob/842c39e89749aa3a8d02202b2afddd20b29cdfdb/src/plugin.c#L693-L749) |
| Mupen64Plus-Next | Libretro opts into concrete Pak choices per port and exposes a Transfer Pak subsystem with GB media. It also searches sidecar paths in its normal load flow. Reuse the negotiated workflow shape where real frontends support it. A neighboring file gives no authority to bind writable progress. Verify serialization and frontend save-memory behavior directly. [Core options](https://github.com/libretro/mupen64plus-libretro-nx/blob/8623e490a8773fcb6c10f424cebbdb0ac44e88ea/libretro/libretro_core_options.h#L1664-L1727) · [Subsystem and loading](https://github.com/libretro/mupen64plus-libretro-nx/blob/8623e490a8773fcb6c10f424cebbdb0ac44e88ea/libretro/libretro.c) |
| RMG | Reads Mupen ROM settings then exposes per-game overrides for memory, save type and Transfer Pak, separately from configured four-port input/Pak profiles. Useful precedent for inspectable defaults and manual control. Its bundled Mupen data has common ancestry. [ROM settings](https://github.com/Rosalie241/RMG/blob/e2bbb66415ef96ffe622b03672eafc11ae7c9e18/Source/RMG-Core/RomSettings.cpp) · [Input plugin](https://github.com/Rosalie241/RMG/blob/e2bbb66415ef96ffe622b03672eafc11ae7c9e18/Source/RMG-Input/main.cpp) |
| simple64 and simple64X | The original source URL was unavailable and the [Flathub package](https://github.com/flathub/io.github.simple64.simple64) archives the retired line. The inspectable Windows fork v1.0.0 adds a controller-accessible manual Pak swap menu, per-game persistence and per-player Transfer Pak choices. It warns to swap when the game is idle and keeps the Pak fixed in netplay. A user prompt alone cannot establish the internal transaction boundary. [Release](https://github.com/GamesExObscura/simple64X/releases/tag/v1.0.0) · [Input implementation](https://github.com/GamesExObscura/simple64X/blob/78c5641e0a6beb4b3f291f9297f94c6a4f4fbd78/simple64-input-qt/main.cpp#L565-L730) |
| Project64 | RDB sections use header CRC words and country and combine RDRAM/save values with emulator tuning. The core's Paks and input plugin have distinct configuration paths. Useful historical board and exception clues, with independent checks needed for provenance and exact identity. [RDB](https://github.com/project64/project64/blob/1e78614f1621b683e39633068897a8f65b6473d8/Config/Project64.rdb) · [Identifier](https://github.com/project64/project64/blob/1e78614f1621b683e39633068897a8f65b6473d8/Source/Project64-core/N64System/N64Rom.cpp) · [Settings](https://github.com/project64/project64/blob/1e78614f1621b683e39633068897a8f65b6473d8/Source/Project64-core/Settings.cpp) |
| ares | The medium analyzer uses board codes and region/revision checks, then constructs manifest attributes. Its heuristic for both Controller and Rumble Paks distributes them across ports 1 and 2. That is only useful when a title actually reads those slots for the intended features. Desktop offers manual allocation, per-port Transfer media and Bio Sensor controls. The existing Pinch64 save table already credits this source under ISC terms. [Medium analyzer](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/mia/medium/nintendo-64.cpp#L700-L845) · [Desktop integration](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/desktop-ui/emulator/nintendo-64.cpp) |
| Gopher64 and libdragon | Rust Gopher64 uses header-derived save types and has four Transfer Pak instances and specific per-player settings. libdragon provides independent Joybus and Pak filesystem diagnostics and documents the advanced homebrew declaration with EverDrive conventions. Reuse evidence and authored tests where rights allow. A software-declared profile still requires validated, bounded fields and supported behaviors. [Gopher64 save selection](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/ui/storage.rs) · [Gopher64 ports](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/device.rs) · [libdragon header tool](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/tools/ed64romconfig.c) |
| Native recompilations | Zelda64Recomp pins the supported ROM and FlashRAM and implements its own rumble forwarding. Pokémon Stadium Recomp pins US v1.0 and implements individual GB bindings, with a Transfer Pak compatibility shim where its runtime enum cannot express the device. These supply exact-workload traces and UX comparisons. Their runtime shims and hashes do not establish N64 peripheral protocol behavior. [Zelda launch record](https://github.com/Zelda64Recomp/Zelda64Recomp/blob/b65c482ed672258eb684ab94a4e8c8aa662615ee/src/main/main.cpp#L350-L368) · [Stadium workflow and source](https://github.com/mstan/PokemonStadiumRecomp/tree/c99ed8effd71f9dcea6ede78f606512daa57ea2a#transfer-pak) |

## Representative revisions and modes

Use these findings to choose a compact qualification cohort. The named
revisions delimit available evidence. Verify the actual local normalized
SHA-256 and protocol/game observations before enabling a shipped default.

| Workload | Evidence and expected scope |
| --- | --- |
| Cruis'n USA, US v1.0 | The GoodN64 and No-Intro z64 identities agree for US v1.0. Mupen and ares record 4 Kbit cartridge EEPROM and Controller Pak capability. Joey64's US v1.0 test targets the failure with a Rumble Pak, and its follow-up records the Controller Pak save notice and race. Exercise Auto selecting Controller Pak on the evidenced save path, with cartridge EEPROM still present. Determine which progress belongs to each medium by cold reload before recording the mode. Europe and the other US revisions have separate DAT rows. [Mupen data](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/data/mupen64plus.ini#L3198-L3260) · [Joey64 finding](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/gamedb/games.json#L40-L49) |
| Majora's Mask, US v1.0 and Japanese retail | Nintendo's Japanese product page explicitly requires the Expansion Pak and lists Rumble Pak support. The US v1.0 matching project has its own FlashRAM and rumble code, and the Mupen US row specifies both. US v1.0 is NZSE revision 0, and its 8 MiB boot is [recorded](#majoras-mask-us-retail). Japanese 8 MiB boot and optional rumble remain to qualify. Haptics availability cannot satisfy or change the memory requirement. Match each regional revision and avoid carrying the profile over to demos, ports or conversions on the name alone. [Nintendo Japan](https://www.nintendo.co.jp/n01/n64/software/nus_p_nzsj/normal/index.html) · [US v1.0 source](https://github.com/zeldaret/mm/tree/c632c7afa7c1501e44cff42e5f45f8ef14d40b69) · [US DB row](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/data/mupen64plus.ini#L7940-L7947) |
| Super Mario 64 and Wave Race 64, initial Japanese releases and Japanese Shindou reissues | Super Mario 64 matching source builds rumble for Shindou and a separate iQue path, while the original JP/US/EU cartridge builds lack it. DAT identifies Shindou as Japan Rev 3 for Mario and Rev 2 for Wave Race. Mupen marks both respective Shindou revisions, and ares uses distinct region/revision conditions. Nintendo's original Wave Race page describes Controller Pak use for transferable tuning and records. Keep the Wave Race save and rumble choices independent and verify the Shindou saving mode before choosing a default. The Mario Shindou default is [recorded above](#super-mario-64-japan-revision-3-shindou-edition). [Mario source](https://github.com/n64decomp/sm64/blob/9921382a68bb0c865e5e45eb594d9c64db59b1af/include/config.h#L34-L35) · [Wave Race original](https://www.nintendo.co.jp/n01/n64/software/nus_p_nwrj/index.html) · [Wave Race rows](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/data/mupen64plus.ini#L17443-L17482) |
| Diddy Kong Racing and Top Gear Rally | The Diddy Kong Racing matching US v1.0 project shows menus that prompt to insert a Controller Pak or replace it with a Rumble Pak before returning to play. Use a prompt-to-manual-swap case with a save sentinel and the correct slot status. On US v1.0 (normalized SHA-256 `dcf54c82a58f6b38603b5865e90c3baabfe553a4d141a1ea2b282170a2e98876`), headless `--pak-change` on Pinch64 `da480d8` (RDP build, reference CPU, 4 MiB) reproduces the [save menu's round trip](https://github.com/DavidSM64/Diddy-Kong-Racing/blob/a5eb080fa8f91b97d6f6495e0549ef7121ae7496/src/menu.c#L4940-L4956): a Rumble Pak at boot draws a caution that a Rumble Pak was detected and asks for any Controller Paks to be inserted now, a card swapped in then receives a copied Times note, and leaving the menu asks for the Rumble Pak back. An empty slot or a card at boot draws no caution. The title stays out of the Auto table, so swaps remain manual ([swap observation](https://github.com/boburning/pinch64/issues/34#issuecomment-7825356929)). Mupen's Top Gear Rally US row lists both Paks and no cartridge save. Qualify its memory card progress before optional rumble, and verify other-region boards separately. An automatic hint can surface a documented expected swap. The game's accessory query alone cannot authorize it. [Diddy Kong Racing post-race menu](https://github.com/DavidSM64/Diddy-Kong-Racing/blob/a5eb080fa8f91b97d6f6495e0549ef7121ae7496/src/menu.c#L10802-L10836) · [Top Gear Rally US row](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/data/mupen64plus.ini#L16134-L16140) · [Nintendo SDK Pak insertion and error semantics](https://jrra.zone/n64/doc/n64man/os/osPfsInitPak.htm) |
| Pokémon Stadium US v1.0 and Pokémon Stadium 2 US | Use rental/base scenarios separately from GB cartridge operations. Mupen identifies Transfer Pak and FlashRAM for the named US releases. Joey64's traces report Transfer Pak probes and no motor writes in the tested boot, Pak check and mini-game scopes. Nintendo64EVER lists Stadium as Rumble compatible. Keep the broader rumble claim unresolved without a matching use case and stronger evidence. Test compatible GB ROM/save selection, an empty Pak, wrong version/language and independent pairs only in M6-07's qualified scope. [US rows](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/data/mupen64plus.ini#L12523-L12622) · [Joey64 observations](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/gamedb/games.json#L469-L484) |
| Pokémon Stadium Japanese sequence | Nintendo's 1998 original bundled the 64GB Pak, documents using it with the Pokémon GB cartridge and offers rentals under the stated conditions. This confirms original Japanese Transfer Pak support where Joey64's Auto generator left it uncertain. No-Intro's Pokémon Stadium 2 (Japan), CP2J, is the Japanese sequel in the lineage of the first Western Stadium. Japanese Kin Gin, NP3J, lists 64GB Pak support and explicitly lists Crystal as well as the previous GB releases. Treat these as separate N64 identities with region, language, media and mode-specific evidence. [Nintendo original](https://www.nintendo.co.jp/n01/n64/software/nus_p_npsj/index.html) · [Nintendo sequel](https://www.nintendo.co.jp/n01/n64/software/nus_p_cp2j/index.html) · [Nintendo Kin Gin](https://www.nintendo.co.jp/n01/n64/software/nus_p_np3j/index.html) |
| Hey You, Pikachu! and Pikachu Genki Dechu | Nintendo documents the Japanese VRS bundle and voice gameplay. The inventory records the North American VRU case and standard port 4 connection. Scope the English and Japanese vocabularies and the exact device/port path separately. Once M6-08 qualifies the virtual device and a recognition or vocabulary-selection route, expose it as required for normal play. Otherwise explain the unsupported path. [Nintendo VRS](https://www.nintendo.co.jp/n01/n64/software/nus_p_npgj/sound/index.html) · [VRU protocol and inventory](PERIPHERALS.md#controller-ports-and-memory-hardware) |
| Mario Artist and Tetris 64 | Paint Studio's Japanese 64DD release and bundled Mouse are a mouse-path case. Capture Cassette and GB Camera import are distinct title/mode and media workflows. Confirm exact mouse ports and pad alternatives in each disk and mode before adopting further Mario Artist defaults. Joey64's Paint Studio match list includes conversions and translations with separate identities. For Japanese Tetris 64, Mupen and Joey64 name Bio Sensor, and hardware measurements establish the pulse format. Qualify the optional Bio modes independently of normal Tetris and verify port 1 and timing before M6-10 offers it. [Joey64 Paint Studio finding](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/gamedb/games.json#L335-L351) · [64DD history](https://64dd.org/feature/2026-05-31-64DDExplainer.html) · [Tetris row](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/data/mupen64plus.ini#L15721-L15726) · [Bio Sensor measurements](https://www.raphnet.net/divers/n64_bio_sensor/index_en.php) |
| Four ports, dual controls and unknown software | Use independent per-port inputs and Pak observations for a four-player local cohort. Use an exact title's documented dual-controller mode with two assigned guest ports and one player. An authored or legally reusable homebrew image can exercise a declared board and unknown-image fallback. A modified payload retaining a known header must not acquire that release's hardware identity or overwrite its save. [Local multiplayer contract](MULTIPLAYER.md#local-player-experience) · [Test cohorts](TESTING.md#automatic-hardware-qualification) |

## Data sources and adoption

- **Identity.** [No-Intro DAT-o-MATIC](https://datomatic.no-intro.org/) and its
  [pinned libretro DAT mirror](https://github.com/libretro/libretro-database/blob/493bd57d76085920649f3e2e07fb14c766fc638b/metadat/no-intro/Nintendo%20-%20Nintendo%2064.dat)
  provide alternate hashes, byte counts, byte-order labels and region/revision
  candidates. Original retail, later release, prototype, bad dump, conversion
  and patch records remain distinct. A DAT CRC over a full image differs from
  the N64 header CRC pair used by emulator databases. Hashes belong to the
  specified byte representation. Bind aliases to Pinch64 identities through
  independently checked local normalized images, recording source version,
  byte order and size. Keep ambiguous matches unresolved. Source terms grant
  reuse to the extent the publisher controls rights, with separate restrictions
  on third-party material. [No-Intro data terms](https://datomatic.no-intro.org/terms.html#Data)
- **Game and device evidence.** Use Nintendo manuals, first-party product
  pages, SDK behavior, original hardware captures and board observations for
  their actual scope. A manual describes a mode or intent, an SDK describes the
  API, and an independent capture observes a setup. [N64brew](https://n64brew.dev/wiki/Joybus_Protocol),
  [64DD.org](https://64dd.org/), [Raphnet](https://www.raphnet.net/divers/n64_bio_sensor/index_en.php)
  and the hardware-preservation sources in the [inventory](PERIPHERALS.md#sources-and-reuse)
  give concrete protocol and media leads. Nintendo64EVER lists many positive
  candidates at title level, including false or unresolved positives and no
  revision guarantee. Compare matching decompilations, recompilations and
  independent traces for mode and command behavior. Maintain source- and
  scenario-specific confidence. [Nintendo64EVER Rumble list](https://www.nintendo64ever.com/Nintendo-64-Games-Rumble-Pak.html)
- **Emulator metadata.** Use explicit Mupen entries, Joey64's corrections,
  Project64 RDB and ares settings as candidates with lineage, field semantics
  and rights recorded. GoodN64 and No-Intro collections partly overlap. Their
  differing normalized hashes identify different bytes or dump representations,
  even where a label looks identical. Multiple copies of the Mupen data are
  related evidence. Leave contradictory candidates unresolved until corroborated
  for the named revision and claim. Give negative observations their scope.
  A test that never exercises a mode cannot rule it out. [Pinch64 evidence levels](TESTING.md#compatibility-evidence-levels)
- **Authoring and release.** Start with a reviewed subset using the existing
  typed Rust table and workspace validation tools where they fit. Mupen's INI
  and Project64's RDB mix hardware, tuning and historical defaults. DAT
  formats carry identity rather than game-mode claims. Joey64 TSVs encode a
  policy outcome, and ares BML is an internal manifest. None needs to become
  the Pinch64 runtime format. Evaluate the current workspace's supported
  serialization tooling for a structured authoring file when growth warrants
  it. Do deterministic local transforms and schema/semantic checks, review
  added assertions and corrections in the same PR, retain source pins and
  version the bundled artifact. Keep a change history for defaults with
  affected revision/mode, reason and save impact. Build and runtime remain
  usable with the checked-in cleared inputs and shipped offline data.
  [Dependency and provenance policy](DEPENDENCIES.md#research-data-and-generated-artifacts)
- **Rights.** The existing ares-derived table carries ISC attribution. Joey64
  declares GPL-3.0-or-later for its application and identifies the Mupen INI
  source as GPLv2+. Those notices do not automatically clear external list
  material, scans, artwork or proprietary assets. Check the exact source terms
  and compatibility for each redistributed dataset or subset, preserve required
  notices and sources, and record the basis for independently established
  facts. Consult sources whose reuse terms are unclear as evidence. Keep game
  images, firmware and private media or saves out of published artifacts.
  [Joey64 licensing](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/README.md#licence) · [Pinch64 notices](../COPYING.md)

Priority follow-ups belong to M4-01 and the existing device owners. Bind a
small beta cohort to local normalized images and independently verify its
defaults. Resolve the legacy header-board transition with M4-03 and quantify
how much verified data needs a separate authoring format. Verify the actual
guest-visible absence, reinsert and media progress sequence for a game-led
swap, along with libretro lifecycle and ownership. Validate regional GB
pairings and the actual per-mode port and media requirements as M6 adds those
paths. Preserve gray areas as scoped unknowns until new evidence resolves them.
