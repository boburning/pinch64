# pinch64-libretro

Thin libretro adapter for cartridge images
([#31](https://github.com/boburning/pinch64/issues/31)) and the M1 direct-load
diagnostic ([M1-03](https://github.com/boburning/pinch64/issues/23)). It builds
`pinch64_libretro` as a `cdylib`.

## Install the cartridge core in RetroArch

**Upgrading from Preview 25 or earlier?** This build [can't load those
cartridge states](#states-from-another-version). Carry progress over with
an in-game save.

1. With RetroArch closed, back up the old core, saves and states together.
   Before opening a game, turn off automatic state loading and saving in
   RetroArch's saving settings (**Auto Load State** and **Auto Save State**
   in RetroArch 1.20).
2. If your progress is only in a state, work on a copy of the backup.
   Use the matching old core to load that state, save in the game and
   close the game normally. [Check save protection and the instructions
   for intentional rollback](#protect-saves-from-state-loads) first.
   RetroArch can keep an earlier **allow rollback** choice across updates.
3. Quit RetroArch. Replace the core and its info file. Keep the old states
   separate. If you recovered a save in step 2, use that save. Start the
   game from power-on and check your progress in the game. If you used a
   Controller Pak, check that the card is connected on the same port.
   Confirm save protection is enabled before using new states.

On x86-64, versions after Preview 23 run games on the [fast engine](#engine)
unless you choose otherwise. Earlier ones had only the accurate one.

**Downloaded core.** Extract the RetroArch core ZIP for your operating system
and architecture from [Releases](https://github.com/boburning/pinch64/releases).
Install its core and `pinch64_libretro.info` using the destinations below; no
compiler or build step is needed. Follow that release's requirements and linked
guide, since the guide on `main` can describe newer behavior.

**Building from source.** Follow the
[renderer setup](../../docs/DEVELOPMENT.md#parallel-rdp-fixtures) for a C++17
compiler and Vulkan runtime. From the workspace root run

```sh
git submodule update --init third_party/parallel-rdp-standalone
cargo build --release --locked -p pinch64-libretro --features rdp
```

With RetroArch closed, copy the following files into the directories shown
under **Settings → Directory**. Use the installed names exactly so RetroArch
can match the core to its information file.

| Platform | From a release archive | From a source build | Destination |
| --- | --- | --- | --- |
| Linux | `pinch64_libretro.so` | `target/release/libpinch64_libretro.so` | Cores → `pinch64_libretro.so` |
| Windows | `pinch64_libretro.dll` | `target/release/pinch64_libretro.dll` | Cores → `pinch64_libretro.dll` |
| Either | `pinch64_libretro.info` | [pinch64_libretro.info](pinch64_libretro.info) | Core Info → `pinch64_libretro.info` |

If RetroArch has already scanned the core, it may reuse cached information
even after you install the file. With RetroArch closed, create an empty file
named `core_info.refresh` in **Core Info** (no `.txt` suffix). RetroArch
1.20.0 rebuilds the cache and removes the marker on startup.

To build a reproducible archive with notices and a manifest, use
[tools/package](../../tools/package/README.md).

A core from a release shows its version and the start of its commit, such as
`0.1.0 0123456789ab`, in RetroArch's window title. The release page
names the same commit. Include both in a problem report. A core you built with
Cargo shows only the version.

Restart RetroArch and select **Load Core → Nintendo - Nintendo 64 (Pinch64)**.
The info file identifies the system as `nintendo_64`. Without it, querying
`GET_STATUS` during play crashed Linux RetroArch 1.20.0 in a clean profile.
The file advertises cartridges, [64DD disks and playlists](#64dd). The core
also accepts diagnostic `.bin` files when loaded explicitly. Cartridge save
memory is supported independently of save states.

### CPU, RSP and states

Games run on the fast engine on x86-64 unless you choose the
[accurate one](#engine). There the Linux and Windows builds also
[compile busy CPU functions](../../docs/ARCHITECTURE.md#compiled-cpu-functions)
while a game plays. The accurate engine never does. On x86-64, builds with the
default `native-rsp` feature run local RSP work as compiled blocks. Set
`PINCH64_NATIVE_RSP=0` before starting the frontend to keep the RSP on the
interpreter when troubleshooting.

States contain no generated code. They load in this version and in some
[other versions](#states-from-another-version). Keep the original core
and its states together. Ordinary save files keep their [layout](#save-file-layout).

### Engine

**Engine** (`pinch64_engine`) defaults to **fast**, the engine that the
standalone player uses. It needs less CPU but times the game less exactly. If
a game goes wrong, try **accurate**, which needed about twice the CPU in three
measured games. Close and reload the game to apply a change. Missing or unknown values select the fast
engine. Only x86-64 builds offer the choice; others run the accurate engine.

Every game starts on the accurate engine. The fast engine takes over once
the game's own code runs. Ordinary saves work with both. Loading a state
restores the timing it saved, then the chosen engine takes over when it can.
Some states from another version [won't load](#states-from-another-version).

If the frontend offers a log, look for the timing profile and version when
opening a game or loading a state. For example, `fast v8 requested, exact v1
active` means fast is selected but the machine is still on accurate timing.
You can see this at startup or after loading an accurate state. A single
profile means the two agree. Rewind reports the first load and changes of
timing. Run-ahead and netplay report background restores separately.

Use the accurate engine for input recordings and forced netplay. Other timing
can still lead a game a slightly different way, so compare both engines from
the same state before reporting a fault.

### Keep ZIP games and their saves together

**Back up the save directory with RetroArch closed before changing how you
open a game.** One [`.srm` file](#save-file-layout) can hold both cartridge
progress and Controller Paks. Keep any matching `.rtc` file with it.

RetroArch extracts the game and chooses the save path. In command-line
tests with [RetroArch 1.22.2 on Windows](https://github.com/boburning/pinch64/issues/13#issuecomment-7682028927)
and [1.20.0 on Linux](https://github.com/boburning/pinch64/issues/13#issuecomment-7641777990),
opening a ZIP with one game used the archive name. Selecting a member
explicitly used the member name. These Windows examples shared one save
directory.

| Selection | Save file |
| --- | --- |
| `Progress.z64` | `Progress.srm` |
| `Alias.zip` containing only one game, `Progress.v64` | `Alias.srm` |
| `Alias.zip#Progress.v64` | `Progress.srm` |
| `Bundle.zip#Progress.n64` (a different game) | `Progress.srm` |

Use the same selection each time. Give different games distinct names
before the extension or keep their saves in separate directories. Even
two differently named ZIPs can share a save when you select members
explicitly. If progress appears missing, close RetroArch and check both
names in the configured save directory. Keep both originals and try the
original selection with a copy of the earlier save in an isolated directory.

### Leave a controller port empty

A connected controller at rest can still give the game access to its
Controller Pak. To leave the port empty, select **None** as the controller
device for that port. The Pak option controls the accessory separately.

**Back up the save directory with RetroArch closed before testing port
changes.** A loaded remap can override even `--nodevice`. On Linux
RetroArch 1.20.0, a core remap enabling all four controllers let the game
write to all four cards despite `--nodevice=1 --nodevice=3`. Setting the
devices only in the global configuration also left all four connected.

For a repeatable test on that build, use a separate profile and a copy of
the save. With four users and default port assignments, choose one route:

- Set `auto_remaps_enable = "false"` in the test configuration and pass
  `--nodevice=1 --nodevice=3` to leave ports 1 and 3 empty.
- With automatic remaps enabled, use a core remap named
  `Pinch64/Pinch64.rmp` under the remapping directory. Set
  `input_libretro_device_p1` through `input_libretro_device_p4` to
  `"0"`, `"1"`, `"0"`, `"1"` respectively. Check the verbose log for
  the remap RetroArch actually loaded.

## Adapter behavior

The guest machine, guest time and snapshot contents belong to `pinch64-core`.
This crate only translates between the core and libretro callbacks:

| libretro | Adapter behaviour |
| --- | --- |
| Content | Content whose path ends in `.z64`, `.v64` or `.n64`, or whose first word is the cartridge header's PI timing word `0x80371240` in one of those three byte orders, is a cartridge image; content whose path ends in `.ndd`, `.d64` or `.m3u`, or with an NDD or MAME dump's size, is a [64DD disk](#64dd) or a playlist of them; anything else (`.bin`) is a diagnostic program. Before copying cartridge data, the core checks the N64 image length and byte order and, for the Transfer Pak subsystem, the Game Boy header and declared ROM size. The frontend owns the original buffers. |
| Cartridges | `pinch64-host`'s cartridge session: the core authenticates the image and runs the guest's own IPL3, and each `retro_run` runs to the next VI field start. An image or boot the core refuses is refused with its reason logged. A halted game keeps its last frame. The core logs the reason and requests a frontend warning once per halt. Reset cold-boots the image with the committed save. If EEPROM or FlashRAM is still busy at the halt, the warning explains that Reset discards the unfinished operation. Video comes from paraLLEl-RDP with `--features rdp` (see Video); a reset keeps a renderer attached with fresh RDP state. The boot VI clock selects the announced region and nominal field rate. PAL uses 50 Hz and NTSC starts at the direct-load cadence. PAL-M uses the libretro NTSC region with the [MPAL LAN1 estimate](../../docs/ARCHITECTURE.md#brazilian-pal-m-console) until guest timing settles. See [Field timing](#field-timing). States are offered (see `retro_serialize*`). |
| Expansion Pak | `pinch64_expansion_pak` defaults to Auto. Auto installs the Pak (8 MiB) unless homebrew with an `ED` header declares it unused. Select Disabled for the base 4 MiB console. Disabled keeps 4 MiB and warns when the header or a [verified revision](../../docs/HARDWARE_RESEARCH.md#expansion-pak-requirements) requires 8 MiB. Saved choices still apply. Missing or unknown values select Auto. Close and reload to apply a change. Reset and save layout are unaffected. |
| Controller Pak | Select `memory` to use a Controller Pak, including to reconnect an existing card after resetting frontend options. Controller *n*'s Controller Pak is stored in the save file's *n*th Pak region. The first `retro_run` or `retro_reset` cold-boots with the Paks the frontend loaded, as for the save board, and every run publishes the committed contents back. A new Pak has 123 free blocks and 16 free note slots. Loading a save keeps the supplied cards, even if blank or damaged. Removing a card preserves its last committed bytes in that region. After publication the region stays untouched while empty or occupied by a Rumble Pak. |
| Automatic Pak | Each port advertises `auto` as its default. Saved frontend choices still apply. Auto resolves at load or reset. By [exact normalized SHA-256](../../docs/HARDWARE_RESEARCH.md#controller-accessory-recommendations), Auto selects the port 1 Controller Pak for Free64Doom v0.23 and Doom 64 (US revision 0) for single-player saves, a port 1 Rumble Pak for VoidStrider64 v0.6a, and Rumble Paks on all four ports for Driving Strikers 64 release_103, Star Fox 64 (US revision 1) and Super Mario 64 (Japan revision 3, Shindou Edition). Any other game with no save on its cartridge or a 64DD disk, or [known not to keep its progress there](../../docs/HARDWARE_RESEARCH.md#games-with-a-cartridge-save), gets the port 1 Controller Pak, since it has nowhere else to save; choose `rumble` for vibration instead. Any other game gets a port 1 Rumble Pak if its header ID is [known to use rumble](../../docs/HARDWARE_RESEARCH.md#games-with-a-cartridge-save); choose `memory` for extras it keeps on a Controller Pak. Controllers 2–4 then get one each as well. A game without rumble gets the port 1 Controller Pak if it is [known to keep extras there](../../docs/HARDWARE_RESEARCH.md#games-with-a-cartridge-save). Other slots stay empty. A state saved with an empty port 1 slot loads only while that slot is empty, so choose `none` if Auto now fills it. Rumble Paks in ports 2–4 never refuse a state that the player loads; those slots stay as the session has them. Likewise, choose `rumble` for a state saved with a Rumble Pak if Auto now picks a Controller Pak. [Card checks](#controller-pak-checks) apply before the game can change the card. Back up the save file before explicitly selecting memory, which bypasses these checks. The core logs the reason when the frontend provides logging. A Transfer Pak subsystem still owns each controller it gives a Game Boy cartridge, and the Bio Sensor option owns port 1. Auto never swaps a Pak during play or erases a stored card. |
| Homebrew EEPROM writes | `pinch64_homebrew_eeprom` defaults to `timed`, including for missing or unknown values. Choose `buffered` for [homebrew that expects consecutive writes](#homebrew-eeprom-writes). Close and reload the game to apply a change. |
| Controller Pak options | `pinch64_pak1` to `pinch64_pak4` offer `auto`, `memory`, `rumble`, `none` or `transfer`, an empty Transfer Pak with no Game Boy cartridge, which goes in and comes out only at load or reset (a live change into or out of it shows a notice to reset). At load and reset, missing or unknown replies select the legacy Controller Pak for controller 1 and `none` for 2–4. The fallback uses the Auto safety checks for both games with verified Controller Pak saves. An unchanged slot keeps its contents. A disconnected port keeps its slot. For a live swap, select **none**, resume until the game detects removal, then choose the new Pak. |
| Rumble | With a Rumble Pak, after each run the core tells `RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE`'s `set_rumble_state` to start (strong, 0xffff) or stop that controller's vibration (port *n* − 1) when the guest's motor changes. A state load keeps the saved guest motor but requests vibration only for currently connected frontend ports. Reset, unload, deinit and guest halt request a stop for each running motor. After an acknowledged start, if the frontend refuses a stop, the core retries once per run or reset while the motor should be off and makes a final attempt at teardown. Some frontends report failure even after starting the motor. After a refused start, the core sends one matching stop when vibration should end. It retries neither command until a new activation, so unsupported pads avoid repeated requests. libretro gives cores no pause event. Selecting None requests a stop on that port immediately, even while paused. If the frontend disconnects a port inside its start callback, the core sends the stop as soon as that callback returns. Otherwise a paused frontend keeps the last state unless it stops vibration itself. Without the interface, the motor still runs in the guest. |
| Transfer Pak | The subsystem "N64 Transfer Pak" (`RETRO_ENVIRONMENT_SET_SUBSYSTEM_INFO`, identifier `transferpak`, `retro_load_game_special` type 1) loads an N64 cartridge and a Game Boy or Game Boy Color image (ROM-only, MBC1, MBC2, MBC3 with or without its timer, MBC5, or the Game Boy Camera with its saved photos but no live capture) and puts that cartridge in a Transfer Pak in controller 1, whatever `pinch64_pak1` says; a reset keeps it. The subsystems "N64 Transfer Paks (Controllers 1-2)", "(Controllers 1-3)" and "(Controllers 1-4)" (identifiers `transferpak2` to `transferpak4`, types 4 to 6) take one Game Boy image for each of those controllers, each in its own Transfer Pak, for games that read two cartridges at once; a Voice Recognition Unit or N64 Mouse option naming one of those controllers is not plugged in, with a logged warning. Each Game Boy ROM needs its own file name (without its extension or archive), since the frontend names its save after it; the core refuses two with the same name, even from different folders. In RetroArch, choose the N64 Transfer Pak subsystem when loading content, or run `retroarch --subsystem transferpak game.z64 game.gbc` (checked on Linux with RetroArch 1.20.0, an authored N64 guest and an MBC1 cartridge, and with RetroArch 1.18.0 and retail Pokémon Stadium and Pokémon Red cartridges; see [Peripherals](../../docs/PERIPHERALS.md)). With RetroArch 1.18.0 on Linux, `retroarch --subsystem transferpak2 game.z64 first.gb second.gb` (Pokémon Stadium with two Pokémon Red cartridges) gave each cartridge its own save file; `transferpak3` and `transferpak4` are covered by the core's own tests only. The N64 cartridge keeps its usual `.srm` save memory. The Game Boy save is subsystem memory type `0x100` (`0x101` to `0x103` for controllers 2 to 4), which RetroArch persists as `<Game Boy ROM name>.sav` in the save directory, or next to the Game Boy ROM when none is set: its RAM and, for an MBC3 timer, the 48-byte clock footer that BGB, VBA-M and SameBoy share, so a save moves between them. A shorter file the frontend loads (RAM alone, or a 44-byte footer) fills the start of the memory and the timer starts at day 0, or from the footer's registers. The first `retro_run` or `retro_reset` cold-boots with the loaded save, as for the save board, and every run publishes the RAM and clock back with the current Unix time as the footer's write time. The timer counts guest time only: time between sessions does not advance it. A Game Boy image the core cannot mount, or a direct-load program, fails the load. |
| Save memory | For every cartridge, `RETRO_MEMORY_SAVE_RAM` is the save file, holding its EEPROM, SRAM or FlashRAM if it declares one and the Controller Paks; the frontend persists it, and the adapter writes no file. See [Save file layout](#save-file-layout). The board's part reads all ones (erased) until the frontend writes the file it loaded. The first `retro_run` or `retro_reset` then cold-boots with the board's bytes from it. An early reset selects accessories without ending the load window. Until the first executing run, snapshots, save protection and boot use the latest frontend bytes for the board, mounted Controller Paks and Game Boy save. A successful state restore takes precedence over further loading. After every run the board's part holds the guest's committed save again; the frontend's later writes to it are overwritten, not applied. Controller Paks are published the same way (see above). The rest of the file is kept as loaded. The address stays fixed until unload. Diagnostic programs expose no memory. |
| Cartridge clock | For a cartridge with a Joybus clock (an ED header that declares one, or the Dōbutsu no Mori board), `RETRO_MEMORY_RTC` is the clock's 32-byte file in the ares `save.rtc` layout (see [ARCHITECTURE](../../docs/ARCHITECTURE.md#cartridge-si-eeprom-and-controller-pak)), which RetroArch persists as `<content>.rtc`; other cartridges expose none. Until the frontend writes the file it loaded, the memory is a never-written file. The first `retro_run`, an earlier `retro_reset` or an earlier snapshot mounts it: a new clock starts at the host's local time, and a written one counts on by the wall time since its write unless the game stopped it. After every run the memory holds the clock with the current Unix time as its write time. Under the Transfer Pak subsystems the N64 cartridge's clock is subsystem memory with extension `rtc`. A successful state load uses the state's clock instead of the file's, so time while the console was off is not counted, also for a state RetroArch loads automatically at start; with save protection enabled such a load is refused unless the clocks match (see below). |
| System RAM | For cartridge content, `RETRO_MEMORY_SYSTEM_RAM` is RDRAM for frontend tools such as RetroAchievements (rcheevos) and memory viewers, in Mupen64Plus-Next's layout, which N64 achievement sets use: always 8 MiB, each 32-bit word in host byte order (on a little-endian host N64 byte `a` is at offset `a ^ 3`). Addresses that no RDRAM device answers read as zero, including the upper half on a normally mapped 4 MiB console. The view shows memory as the CPU would load it, including dirty data cache lines. The core copies it only after the frontend first asks for the pointer, then after every run, reset and successful state load. Run-ahead and rollback repeat the copy for each restore and hidden run. On a stable, in-order memory map the copy converts words to host order as it goes. Reading this view never changes the guest. Addresses held in data cache lines show the line, clean lines included. The memory is read-only: the next copy replaces frontend writes, so RetroArch's own cheat handler and cheat search cannot change the game (use the core's GameShark codes instead). Its address stays fixed until unload. rcheevos 5af87f64 maps its three N64 RDRAM regions (0x000000 to 0x7FFFFF) into this memory, which it merges into one 8 MiB span, and reads 8-, 16- and 32-bit values from it in this layout (#973). Programs (`.elf`) expose none. |
| `retro_load_game` | Boots a cartridge or a [64DD disk](#64dd) as above, or direct-loads a diagnostic program's bytes at RDRAM `0x1000`, entry `0xFFFFFFFF_A0001000` (`cases/m1-input-video-audio`'s environment). Loading is labelled as a diagnostic, not cartridge boot. A program that does not load is refused with its reason logged through the frontend's log interface. |
| `retro_run` | Polls input once, holds each connected port's pad on its controller port, except the [Voice Recognition Unit](#voice-recognition-unit)'s and the [N64 Mouse](#n64-mouse)'s ports, which get no controller (a direct-load diagnostic takes port 1 input and uses neutral when it is absent), and runs the guest to the next field boundary. It then delivers the requested audio and video. A guest that stops for any other reason (a fault, or a field that does not finish) is logged once and keeps presenting its last frame until reset or a state load. |
| Video | Cartridges built with `--features rdp` render with `pinch64-host`'s paraLLEl-RDP `Renderer` ([#33](https://github.com/boburning/pinch64/issues/33)). **On the frontend's device:** at load the core asks whether the frontend supports Vulkan context negotiation (`GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT`). Unless the frontend answers version 0, it sets `RETRO_HW_CONTEXT_VULKAN` (Vulkan 1.1) with negotiation v2 for reported support of 2 or higher and v1 otherwise. In v2 the core passes the application info to the frontend's instance wrapper and Granite's device creation info to the frontend's device wrapper. This preserves the selected GPU, requested queues and feature chain while allowing the frontend to add platform requirements. Wrapper failure leaves creation to the frontend's retry or fallback. The v1 `create_device` entry point accepts required features and extensions directly. The frontend owns the instance and device in either case; the presentation queue is the same queue. At `context_reset` it reads `GET_HW_RENDER_INTERFACE` (version 5 or later) and builds the renderer on that device and queue, holding the frontend's queue lock for every submission. Each field start is scanned out to an image on the device, in `SHADER_READ_ONLY_OPTIMAL`, and passed with `set_image` and `RETRO_HW_FRAME_BUFFER_VALID`, with no copy through host memory. The run doesn't wait for the GPU to finish the field's last drawing: the guest gets it at its first access that needs it, or at the next field start at the latest. `RETRO_MEMORY_SYSTEM_RAM` must hold it after each run, and saved states and cheats need it too, so a frontend that uses one of these in every run (achievements, rewind, run-ahead, netplay) brings the wait back. So does a device that cannot import the core's RDRAM. A dark field replaces the previous picture with a black 320×240 image on either path. A run that reaches no field start repeats the last image, or passes a NULL dupe before the first hardware image. The core waits for the frontend's current sync index before each handoff. It holds the image and its allocating device for every slot that used it until that slot's next wait, a mask change (device idle), or context teardown. Images from the same renderer share its RDRAM allocation until the last device reference drops. A separate reference keeps the last image available for redraws and NULL dupes across a guest reset. Shared-queue retirement also covers redraws the frontend submits between runs. A negotiated interface without the sync index, mask or wait callbacks receives only dupes. `context_destroy` publishes pending RDP output, keeps the renderer's continuation and destroys it with the negotiation context; the next `context_reset` rebuilds it from the machine's RDP state, as RetroArch's fullscreen toggle needs. A reset while no context exists starts a fresh renderer at the next `context_reset`. Runs between the two pass dupes and do not advance the guest. If a rebuild fails, the game stops until the next context or reset retries it. Frontends may destroy and reset the context inside `retro_run` (RetroArch does during `SET_SYSTEM_AV_INFO`); that run then passes a dupe. The core's negotiation `destroy_device` is NULL because RetroArch 1.18 calls it after unloading the core at exit; the core releases its context at `context_destroy`, which comes first. On a frontend device the core processes commands on the thread that runs it, so no renderer worker can outlive the core or race callback replacement. It waits for submitted drawing only when it needs the result. A separate thread prepares common pipelines at startup except on Android. Normally it also compiles rasterizer specializations while draws use a generic pipeline. A first draw can still wait for compilation. For example, the [qualified Linux x86-64 llvmpipe build](../pinch64-rdp/native/llvmpipe-shader.patch) specializes synchronously, and some devices compile the specialization inline while the generic pipeline is still being prepared. Scanout pipelines compile inline too. The pipeline thread never uses the queue and ends before `context_destroy` returns, when content is unloaded, and before the core abandons a replaced device. A repeated `context_reset` with a complete interface on the same device replaces the queue callbacks for all renderers and outstanding images. If a frontend omits `context_destroy` and creates another device or resets to an unusable interface, the core abandons the old frontend resources without touching the possibly dead queue. This leaks those resources. A running guest on that device stops until a guest reset because pending rendering cannot be recovered. A first `context_reset` without a negotiated device, or whose interface names another device, moves the renderer to the core's own device: the guest runs, without video, because the pinned Granite cannot adopt a frontend-created device; this is logged, and a later negotiated context moves it back. Until the first `context_reset`, a guest that draws stops. **Software fallback:** if the frontend answers negotiation version 0 or refuses the hardware context, the core keeps its own headless Vulkan device, created at load. It draws guest RDP work, and each field start's scanout, converted to XRGB8888, is passed like any other frame below; a request that reaches no field start passes the previous frame again. Without the feature, or when no Vulkan device is usable (logged at load), a guest that draws stops with the core's unsupported-access report, and cartridges pass black. At each RDP submission and field start it sends the renderer only the RDRAM that changed. On its own device, after each submission it reads back the images the commands can draw to, and each field it reads the scanout back; on the frontend's device the scanout stays on the GPU. Save adoption and reset reuse the device created at load until the renderer attaches. Attachment can happen on an early state capture or restore as well as on the first run. A reset after attachment destroys the private device before creating a replacement. If replacement fails, the guest stays halted with its committed media and the next reset retries initialization. Startup cost depends on the host and driver. For direct-load programs, big-endian RGBA5551 is expanded to `RETRO_PIXEL_FORMAT_XRGB8888` by bit replication, and alpha is dropped. Every run with video enabled passes one frame. On the software path, until the first accepted scanout after load, reset or successful state restore, the core sends nominal-size black. Otherwise it repeats the most recent accepted frame when no new one is available. A rejected state load preserves that frame. The initial maximum for cartridges with `rdp` is 640×576 to cover interlaced PAL output in any region. It starts at 640×480 otherwise. Before presenting a larger scanout, the core announces a maximum that fits it with `RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO`; if the frontend refuses, such frames are not presented (the previous frame is passed again), and this is logged once. A frame the core passed is not changed until the core passes another, and its memory is not freed before load, unload or deinit: frontends such as RetroArch keep the pointer of the last frame they drew to redraw it, and RetroArch's run-ahead runs the core with video suspended, so the core cannot tell which frame was kept. For the same reason the software path sends no dupes (null frames), whose geometry could belong to a frame the frontend did not keep; the hardware path above sends them because the frontend keeps its own hardware frame. |
| Declined output | Each run queries `RETRO_ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE`. Unsupported queries assume both outputs enabled. A cleared video or audio bit skips that callback for this run. Guest execution, rendering, save publication, AV negotiation and resampling continue. A hidden scanout remains eligible for the next visible run if no newer frame is accepted. The core can retain one additional frame buffer to keep the last delivered image intact. Muted samples are never queued for later delivery. |
| Frontend pacing | With frontend logging, the first run after load reports the frontend throttle mode and requested rate if available. Audio buffer status distinguishes unsupported registration, no sample yet, inactive audio and active occupancy with an underrun prediction. The core unregisters after this sample or on early teardown. These observations never control guest time, frame delivery or audio. |
| Audio | Stereo PCM goes through `audio_sample_batch`, the guest's first halfword as left. Cartridges report a fixed 48 kHz from load. The [host resampler](../pinch64-host/src/audio.rs) uses cubic interpolation at ratio 1. When the AI rate changes, it keeps the interpolation history and the fraction of an output period left until the next sample. The core never sends `RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO` for such a change, so frontends such as RetroArch can keep their audio device and recording open. The frontend still owns buffering and rate control. A reset, or a field in which the guest produced no PCM, restarts the resampler from silence, so input it held from before a guest gap is not played after it. For such a field, also after a halt, a cartridge delivers one field of silence, because frontends pace runs by their audio. Direct-load programs pass guest PCM unresampled for sample-exact checks: their guest rate (`clock_hz / clocks_per_sample`) is announced with `SET_SYSTEM_AV_INFO` once audio arrives, and before that `retro_get_system_av_info` reports a provisional 32 kHz. |
| Input | RetroPad → N64: B→A, Y→B, L2→Z, Start, D-pad, L, R. The left stick becomes signed bytes (Y inverted). Cartridges apply the [shared gameplay range](../pinch64-player/README.md#cartridge-stick-range) after frontend processing. See [Left stick dead zone](#left-stick-dead-zone). Direct-load diagnostic programs retain the raw signed bytes. The right stick past half deflection and [four independent buttons](#c-buttons) both drive C. Input descriptors are announced for ports 1–4, plus port 1's Select and L3 for the [word picker](#voice-recognition-unit) when the Voice Recognition Unit option is on. |
| Controller ports | `RETRO_ENVIRONMENT_SET_CONTROLLER_INFO` offers N64 Controller and None on all four cartridge ports. As libretro specifies, every port holds a controller until `retro_set_controller_port_device` sets `RETRO_DEVICE_NONE`; any other device id, subclassed or not, is a controller. `retro_init` connects all four again. Ports past 4 are ignored. The guest sees a change at the next `retro_run`. A controller plugged into an empty port starts with a centered stick origin. Each port keeps its own Pak slot when disconnected, and disconnect stops its rumble (see Controller Pak options). RetroArch sends None for every port no active user maps, so games see four controllers only with Max Users at 4 or more. A connected port accepts only controller commands (Info, Reset, poll and Pak transfers), unless the [Voice Recognition Unit](#voice-recognition-unit) or [N64 Mouse](#n64-mouse) option puts that device there. A game that sends another device's commands to a connected port stops with an unsupported-operation halt, where an empty port would answer no device. |
| `retro_serialize*` | Fixed size per loaded content (a larger frontend buffer is accepted and zero-filled): `pinch64-host`'s state envelope (an 8-byte magic, the loaded program's SHA-256, a little-endian `u32` length, the core's `m1_snapshot_bytes`), zero-padded to its capacity. Restore rejects state saved from another program, bad magic, oversize lengths, non-zero padding and core-rejected snapshots, without changing the session, and logs the reason through the frontend's log interface. A desktop state file for the same program restores too. **Cartridges:** `pinch64-host`'s `CartridgeSnapshot::to_bytes` (v5 header with tag, launch hardware including EEPROM mode, optional renderer continuation, the optional SHA-256 of the active [cheats](#cheats) and length, SHA-256 of that header and the core's CRC-32 trailer, then the core's snapshot bytes, which name the image and PIF ROM by SHA-256 and carry that trailer), with an optional [in-progress write prefix](#controller-pak-checks) before the header and zero padding at the end. Earlier envelopes are refused. Game Boy ROMs are named by digest too and must be mounted. The size is fixed at load: the state measured then plus 1 MiB for what can grow later (run-time Controller Paks, a renderer continuation, captured RDP commands). This margin is a best effort, not a proven bound: a state that outgrows it, a renderer stopped by an error, and RDP output still unfinished refuse the save, logged. A state restores only in a core built from the same sources and features or, for an ordinary load, with [the same state layout](#states-from-another-version), and with the same image, PIF ROM, Game Boy ROMs, launch hardware, Pak types, Voice Recognition Unit and mouse ports, debug boards, SD card image, renderer choice and active [cheats](#cheats); anything else is refused and logged. An ordinary load allows one difference: Rumble Paks in ports 2–4, which stay as the session has them. The machine's parts, buffer sizes and save board are checked, but values inside the state are trusted to come from an encoder of the same layout: the checksums detect damage, not crafted bytes, and a crafted state may halt or abort the core. Until the first executing run or successful restore, captures include current frontend bytes for mounted media. Neither a capture, an early reset nor a refused restore prevents the frontend from finishing its save load. A capture after hardware negotiation needs the initial context or an existing renderer continuation. A successful restore takes precedence over later pre-run writes and publishes the restored save at the next run. With a renderer, the restore rebuilds it on the current device (the frontend's, when negotiated) from the machine's RDP state and the saved continuation; a healthy renderer keeps its device and compiled pipelines and replaces only its command processor, which keeps RetroArch's run-ahead from recompiling shaders after every restore; without a context, a rendered state is refused, and a state saved while detached keeps the renderer's continuation. |
| `retro_reset` | Reloads the program into a fresh machine, or cold-boots the cartridge with its committed save. If reset interrupts EEPROM programming or a FlashRAM operation during play, the core requests a frontend warning. A halt that already reported the unfinished save does not trigger a second warning on reset. |

### C buttons

Keep using the right stick or use the following RetroPad buttons on any
controller. Both inputs work together. The names refer to the RetroPad,
so the letters printed on your controller may differ.

| RetroPad | N64 |
| --- | --- |
| X (north) | C-Left |
| A (east) | C-Right |
| R2 | C-Down |
| R3 (right stick click) | C-Up |

In **Doom 64**, open **Options → Password** and highlight a Controller Pak
save. Press **X and A together** to [load it](https://www.emulation64.net/pdf/N64%20-%20Doom%2064%20%28Anglais%29.pdf#page=11).
**After completing a level, the same buttons save to the highlighted
slot.** Check the slot before pressing them.

To use other buttons, open **Quick Menu → Controls → Port 1 Controls**
in RetroArch and select the C directions you want.

### Left stick dead zone

In RetroArch, choose **Left stick dead zone** under **Quick Menu → Core
Options** (`pinch64_stick_deadzone`). The setting applies to all four
cartridge controller ports.

- **standard** adds Pinch64's 12-unit radial dead zone to the left-stick
  samples it receives from the frontend. It is also the default for missing
  or unrecognized option values.
- **frontend** applies zero additional drift dead zone. Use it when the
  frontend is already responsible for drift correction.

The frontend processes the stick first. Pinch64 converts the axes to signed
bytes, applies the selected dead zone, and scales to the N64 gate with a
maximum radius of 85 (60 per axis at full diagonal travel) in both modes.
Pinch64 reads the option on load and reset, and applies a live change when
the frontend signals an option update. With frontend logging enabled, the
core reports the effective mode at load and whenever it changes.

For example, use RetroArch analog sensitivity 1.0, analog dead zone 0.25
and **frontend** to suppress the inner quarter of travel once. Use analog
dead zone 0.0 with **frontend** for no drift correction in either layer.
Small movements can still round to zero during axis conversion.

A frontend that explicitly assigns a controller or None before load
reserves that port against automatic voice or mouse selection. Close and
reload after changing the device. Pointer capture belongs to the frontend.

Auto leaves the slot on controller 1 empty for
[game 3](../../docs/HARDWARE_RESEARCH.md#special-devices).
For an older state made with an empty Transfer Pak, select `transfer`
and restart before loading. Use the subsystem to supply a Game Boy cartridge.

### Voice Recognition Unit

For games that use the Voice Recognition Unit, choose **Voice Recognition
Unit** under **Quick Menu → Core Options** (`pinch64_voice_unit`):
`controller 4` (where those games expect it), `controller 3` or
`controller 2`. Close and reload the game to apply a change. The default
`auto` selects port 4 for the [qualified revision](../../docs/HARDWARE_RESEARCH.md#special-devices)
when its Pak option is Auto and the GameShark button is off. Choose `off`
to restore the ordinary controller. Missing or unknown values act as `off`.

The unit takes that controller port: the port gets no controller input and
no Pak, whatever its Pak option says, and a live Pak change there shows a
notice instead. It is not plugged in, with a logged warning, when a Transfer
Pak subsystem gives that controller a Game Boy cartridge. Reset keeps the
unit, which powers up with an empty dictionary and starts listening when
the game initializes it. A state loads only with the unit in the same
port, so a state saved with the option off does not load with it on, and
the reverse.

Controller 1 picks and says words with two RetroPad buttons that the N64
mapping leaves free, labelled in **Port 1 Controls**:

- **Select** (`Voice word: next`) steps through the words the game has
  loaded, in the order it loaded them, then speech that matches no word,
  then back to the first word. Until you pick a word, the choice is speech
  that matches no word. An on-screen message shows the choice by number,
  for example `Voice word 3 of 27`. A word that a Japanese game loaded in
  kana also shows its kana, for example `Voice word 4 of 20, あさがお`,
  if the frontend's font has them. English games load phonetic codes, which
  the core cannot name yet.
- **L3** (`Voice word: say`) says the choice. The message says whether the
  unit took it. The unit takes a word only while it is listening and the
  game has read the previous one. Many games listen only while you hold
  their talk button, so hold it, press L3, and keep holding it until the
  game reacts.

### N64 Mouse

For games that use the N64 Mouse, choose **N64 Mouse** under **Quick Menu →
Core Options** (`pinch64_mouse`): `controller 1` to `controller 4`. Close
and reload the game to apply a change. The default `auto` selects port 2 for the
[qualified revision](../../docs/HARDWARE_RESEARCH.md#special-devices) when its
Pak option is Auto. Choose `off` to restore the ordinary controller.
Missing or unknown values act as `off`. The mouse is not plugged in, with a logged
warning, when the Voice Recognition Unit option names the same port, or
when a Transfer Pak subsystem puts a Game Boy cartridge in that controller
or the [Bio Sensor](#bio-sensor) option holds controller 1.

The mouse takes that controller port: the port gets no controller input
and no Pak, whatever its Pak option says, and a live Pak change there shows
a notice instead. Each run reads the frontend's mouse for that port
(`RETRO_DEVICE_MOUSE`): its motion since the last run and its left and
right buttons, which the guest sees as A and B. libretro's downward motion
is upward on the N64. Motion that a single guest read cannot carry
saturates (see [N64 Mouse](../../docs/ARCHITECTURE.md#n64-mouse)). Which
host mouse feeds a port, and whether the frontend sends motion only while
it captures the pointer, are frontend settings. As with controllers, the frontend must map a user to
that port (in RetroArch, Max Users at least the port's number). Reset keeps the mouse, and
a state loads only with the mouse in the same port.

### Bio Sensor

For games that use the SETA Bio Sensor, choose a rate under **Bio Sensor
in controller 1** in **Quick Menu → Core Options** (`pinch64_bio_sensor`),
from `40 bpm` to `150 bpm`. Close and reload the game to apply a change. The
default, `off`, also applies to missing or unknown values. The sensor is not
inserted, with a logged warning, when a Transfer Pak subsystem holds
controller 1. While the sensor is in, the [N64 Mouse](#n64-mouse) option
cannot name controller 1: the mouse is not plugged in, with a logged
warning.

The sensor takes controller 1's Pak slot, whatever its Pak option says, and
live changes of that option are ignored until the game is loaded again. A
Controller Pak saved for controller 1 stays as it was loaded. The sensor reports a
synthetic pulse at the chosen rate in guest time, not a real heartbeat;
see [Bio Sensor](../../docs/ARCHITECTURE.md#bio-sensor). Reset keeps it,
and a state loads only with the same rate.

### Homebrew debug boards

For homebrew that prints debug text, set **Homebrew debug boards** in
**Quick Menu → Core Options** (`pinch64_debug_boards`) to `on`, then close
and reload the game. The default, `off`, also applies to missing or unknown
values. The core then attaches an IS-Viewer 64 board, unless the ROM covers
its window at `0x13FF0000`, and a SummerCart64 board with an empty SD slot,
or with the card the [SD card subsystem](#summercart64-sd-card) loads.
Each line of IS-Viewer text and of SummerCart64 USB text packets goes to the
frontend log at info level, prefixed `Pinch64 IS-Viewer:` or
`Pinch64 SC64 USB:`; other USB packets, such as libdragon's heartbeat, are
not logged. libdragon's `debug_init_isviewer()` and `debug_init_usblog()`
both reach it. A line is logged when it ends, in pieces of 4,096 bytes, or
as it is when the guest halts or a reset or state load starts other text.
Control characters other than tab show as U+FFFD. Output past what the core
keeps between frames is reported as dropped, and past 256 lines in one frame
the rest are counted instead of logged. A state load or rewind replays the
guest, so its text is logged again.
See [SummerCart64](../../docs/ARCHITECTURE.md#direct-cartridge-execution-test)
for what the board models. With a ROM of 0x3FF0000 bytes or more there is
no IS-Viewer, and libdragon's IS-Viewer probe then stops the guest once
libcart has turned ROM write on, as after `debug_init_sdfs`. SDRAM that
the guest writes for USB packets grows states; libdragon reuses one area,
but large binary transfers can outgrow the state size measured at load. The
boards are launch hardware: reset keeps them, and a state loads only with
the same setting. The option does nothing for a disk loaded alone, which
the log says. Leave it off for retail games.

### SummerCart64 SD card

For homebrew that reads or writes `sd:/` files, such as libdragon's
`debug_init_sdfs()`, load the subsystem "N64 Cartridge and SD Card
(SummerCart64)" (identifier `sc64`, `retro_load_game_special` type 3) with
the cartridge and a raw SD card image (`.img`, whole 512-byte sectors, such
as a FAT16 or FAT32 file system made with `mkfs.vfat`). From the command
line: `retroarch --subsystem sc64 game.z64 card.img`. The core attaches a
[SummerCart64](../../docs/ARCHITECTURE.md#direct-cartridge-execution-test)
with the card in it and logs the card's size. The cartridge keeps its usual
save memory.

The card image is never written. What the guest writes to a card named
`<name>.img` goes to `<name>.pinch64-sd` in the save directory: the image's
SHA-256 and each written sector. The core saves it within about ten seconds
of a change and when the content closes, as [described
below](#disk-and-card-save-files). Loading the card again puts the writes back
before the console runs, so the card keeps its identity and states saved
in an earlier session still load. A file that holds writes to another
image, or that cannot be read, is left as it is, and the card's writes are
not saved; the player is told on screen. A card image changed outside the
core, for example with mtools, has a new SHA-256, so move or delete its old
`.pinch64-sd` file to start saving again. Without a save directory or a
content path nothing is saved, as the log says. No tool applies a
`.pinch64-sd` file to an image yet: the file is the format of
`pinch64_core::SdCardWrites::to_file`, the image's SHA-256 followed by
each written sector's big-endian number and its 512 bytes.

The board and card are launch hardware: reset keeps them and the card's
contents, and a state loads only with the same card image. With
[save protection](#protect-saves-from-state-loads), a state whose card
contents differ from the current ones is refused. The whole image is held
in memory, and a state carries the written sectors, so a guest that writes
more than about 1 MiB to the card can outgrow the state size measured at
load; such saves are refused and logged. Loading a card takes about twice
its size in memory, so prefer cards of tens of megabytes to whole SD cards.

### 64DD

Load a 64DD disk image (`.ndd` or `.d64`: an NDD, MAME or SDK D64 image) as
content to boot the drive alone, as for Mario Artist. For a cartridge that
uses a disk, such as F-Zero X with its Expansion Kit, load the subsystem
**N64 Cartridge and 64DD Disk** (`ndd`) with the cartridge, then the disk.
Either can instead be an `.m3u` playlist of disk images: one file per line,
relative to the playlist, with an optional `|label` after the file name.
Lines starting with `#` are skipped. Every disk in it must load. The core
reads the listed files itself, so a playlist inside an archive does not work.

The drive needs its IPL, which you dump from your own drive, in the
frontend's system directory. The disk's system area selects the file:
`64DD_IPL.bin` for Japanese retail disks (the name ParaLLEl-N64 uses),
`64DD_IPL_US.bin` for US retail disks and `64DD_IPL_DEV.bin` for development
disks. Without it the disk is not loaded, and the log names the file.
Disk-only content runs with the Expansion Pak unless its option says
`disabled`, as retail drives shipped with one; beside a cartridge the
option works as it does for the cartridge alone.

Swap disks with RetroArch's **Disk Control** (the core withdraws it for
content without a drive): eject the disk, choose another or **Load New
Disc**, and close the tray again. Ejecting takes the disk out even while the
game reads it, as the drive's eject button would. The list keeps an ejected
disk with what the game wrote to it, so inserting it again puts it back as
the game left it. A playlist starts with its first disk, or with the disk
RetroArch remembers for it. An added entry that has no disk yet cannot be
selected.

The core never changes a disk image. What a game writes to the disk
`Name.ndd` goes to `Name.pinch64-disk` in the frontend's save directory,
which holds the image's SHA-256 and the written blocks. It is saved when the
disk is ejected, about every ten seconds of play when the game has written
something new, and when the content is closed, as [described
below](#disk-and-card-save-files). Loading the disk again puts the writes
back before the game starts. A file for another disk, or one that cannot be
read, is left as it is: the log names it, and that disk's writes are then not
saved. Two disks of one list with the same file name share one file name in
the save directory, so only the first one listed is saved. The core compares
names exactly, so on a file system that ignores case, give such disks names
that differ by more than case. Each such case,
and a save that fails, shows an on-screen warning. Without a save directory
or a disk path, writes last for the session.

States hold the writes. Their size is fixed at load, with room for about 400
blocks more than any listed disk had written by then; a state that outgrows
that is refused. A state loads only with the same disk in the
drive. With save protection on, a state whose disk writes differ from the
drive's is refused, as for cartridge saves.

So far this has been checked through the core's C entry points with a
scratch frontend, not in RetroArch itself.

### Disk and card save files

A save of a 64DD disk or an SD card replaces its file whole. The core writes
the new bytes to `<save>.p64` beside it, flushes them to storage and renames
that over the save, so a crash leaves the old save or the new one. The save
keeps its permissions, and a new one gets the system's default.

If the save is a link when the disk or card is loaded, the file it names is
replaced and the link stays. A link to nothing is replaced by the save. This
also happens if the linked file is gone later, for example with an unplugged
drive, and the log says so. A linked file that turned up after loading stays as
it is. This is about the save itself: a save directory that is a link is
followed each time.

The temporary file is beside the file that is replaced. A crash can leave it
behind. The next save removes it if it is empty or starts as that save does,
with the same image's SHA-256. Any other file or folder with that name stays,
and the core uses `<save>.p64-1` and so on.

On Linux, macOS and Android the core also flushes the folder, so that a power
cut can't bring the old save back. If the system refuses that, the new save
stays and counts as saved. The player is told on screen, once for each disk or
card in a session, that it may not survive a power cut.

### When a state fails to load

If RetroArch says “Loaded state” and Pinch64 says “No load” for the same
attempt, **the state did not load**. RetroArch can report a successful
file read before Pinch64 checks the state. Pause and check your progress
before saving again. With logging enabled, look for
`Pinch64: the state was not loaded:` followed by the reason.

On refusal Pinch64 returns false to the frontend. For normal loads and
frontends without a state context query, it requests one on-screen
warning on the next video-enabled run. If you successfully load a state
before then, the pending warning clears, or gives way to the notice for
[another version](#states-from-another-version). If several attempts fail, the
warning describes the last ordinary refusal. The frontend controls
which warnings you see.

Save protection names the affected save (cartridge, Controller Pak,
Game Boy, 64DD disk or SD card) or the cartridge clock. Pinch64 can
also flag a cheat mismatch or warn that loading the state's Controller
Pak could damage saves. **No load (state)** is the general refusal.
A small RetroArch window may show only the first line of the warning.

Reported runahead, rollback and managed loads neither request nor clear
this warning.
RetroArch reports rewind loads as ordinary loads. The same refusal repeated
before every run, as while rewind is held, warns only once, until a run
happens without a refusal before it or a load succeeds.

### States from another version

Cartridge states saved during audio playback also keep the resampler’s
last four stereo samples and its position between samples. Rewind and
run-ahead can then continue the same 48 kHz stream. Older cores cannot
read states with this audio prefix. Loading a compatible state without
it starts interpolation from silence. Reset and gaps in guest audio
still clear the history.

A state holds the whole console. An ordinary load accepts a state from another
version of Pinch64 only if both store the console in the same way, which many
updates leave alone. The screen then shows **State from another version**. The
emulated console may have changed in between, so if the game goes wrong, reset
it and go on from the game's own save. If the versions store the console
differently, or the fast engine can't go on from the state's timing rules, the
state is refused and the running game stays as it is. No version promises
to load older states, so save in the game too before you update.

Through Preview 17, loading a cartridge state required the same core
sources and features. Preview 18 added support for ordinary loads across
builds with the same layout. **This build can't load cartridge states from
Preview 25 or earlier** because the layout has changed. Preview 25 also
cannot load this build's cartridge states. This applies to manual slots
and automatic states. RetroArch starts a new rewind history each time you
open the game. You can't rewind across an update.

Ordinary in-game saves are separate. [Save in the game before switching
cores](#install-the-cartridge-core-in-retroarch), including when going back
to Preview 25. If you need an old state, use the matching core and a copy
of the backed-up saves.

A state of a program loaded without a cartridge image depends on that
program and the state's format instead, and shows no such notice.

[Save protection](#protect-saves-from-state-loads), cheats and Paks are
checked as for any other state. The frontend must report an ordinary load
through `RETRO_ENVIRONMENT_GET_SAVESTATE_CONTEXT`. Netplay, run-ahead and
frontends that don't answer it need the same core sources and features,
because their two sides must run the same machine.

RetroArch reports the states inside its input recordings as ordinary
loads. Play a recording back with the core and the [engine](#engine) that
made it: another can start it and then go a different way.

If you force netplay on, use the same core on every side, with **Engine**
at **accurate**. Sides on different engines go out of sync without a notice.
When the host loads a state from another version, RetroArch passes that
state on and the others refuse it and go out of sync.

### Controller Pak checks

Free64Doom v0.23 and Doom 64 (US revision 0) can change a damaged card
before your first input. Auto checks the actual card supplied by the
frontend on first use and reset. An unverified card or conflicting note
leaves the slot empty. These checks also apply if the frontend cannot
supply a valid Pak option.

For any other game on Auto, the card needs an intact ID and at least one
checksummed allocation table, since a game can repair one from the other.
Otherwise the slot stays empty, because the game could format the card.

**Pak slot empty** means the game cannot save to that card. Back up the
whole save file before changing the Pak setting. Inserting the card
manually can put the saves on it at risk. The initial Auto recommendation
in the log comes before the card check. Look for `Paks 1-4 active` to see
which slots actually have a card.

* **Free64Doom** can format a damaged card at startup and replace the
  first note whose name starts with FREEDOOM when you save. Auto skips
  the card if a note with that prefix has a longer name, an extension or
  different game or company codes. Identical metadata cannot prove ownership.
* **Doom 64** uses a [two-page note](../../docs/HARDWARE_RESEARCH.md#doom-64-us-revision-0).
  Auto skips a card with duplicate matches, an unexpected note size or
  an unfinished note. If creation was interrupted, keep a copy of the
  save file and restore a good backup before starting a new session.
  Choose **Yes** to create a note for a new game. Use the [C buttons](#c-buttons)
  to save after a level and to load a saved password.

For Free64Doom and Doom 64, if Auto or this fallback mounted the
Controller Pak, a state made with a manually inserted card could bring in
a conflicting note. Pinch64 refuses such a state even with **allow
rollback** selected. It also refuses an unverified card ID or two bad
allocation table checksums.
A state captured during a save can still load with a usable table while
the other copy has an invalid checksum. Auto refuses a Doom 64 state if
either table refers to another bank or if two valid tables disagree.

For Doom 64, Auto can resume an unfinished write only if the recording
session also checked the card at insertion. A manual Memory state could
have started with a previously interrupted card. The same card bytes can
appear just before the game finishes creating a note. To tell these cases
apart, the core prefixes an automatic checkpoint that needs this check
with `pinch64/libretro/auto-pak-write/v1` and a zero byte before the
unchanged v5 cartridge snapshot. When present, the audio prefix
(`pinch64/libretro/audio/v1`, a zero byte and 40 bytes of resampler data)
comes before both the optional Pak marker and the snapshot. The size
limit, padding and save protection still apply.

A successful live Pak swap is manual. To override Auto at boot,
back up the save file and state, choose **memory** and reset before loading.
The next game save may replace the other note.

Back up important states before upgrading. RetroArch with automatic state
saving enabled can replace the auto-state on exit even after a failed load.
Cartridge saves and Controller Pak data are separate from that file.

### Homebrew EEPROM writes

Keep **Timed** for ordinary play. Some homebrew assumes EEPROM can
accept another write as soon as the previous reply arrives. **Buffered**
commits each block at that reply for games declaring 4 or 16 Kbit EEPROM in
the homebrew header. Other cartridges keep their normal behavior. The
frontend log shows the active EEPROM mode. Use a game-specific option in
the frontend if only one game needs this setting.

Back up the save before trying the option. The same frontend save file is
used in either mode. Buffering cannot restore missing writes. Reset keeps
the active mode and a state from the other mode cannot be loaded.

**“Game accessed busy EEPROM”** means a write was rejected or a read
returned erased bytes while an earlier write was programming. A game can
retry, so this alone cannot tell you whether the save is intact. Keep a
backup and check your progress after reopening. Waiting lets the accepted
write finish but cannot replay a rejected command.

The core requests this warning once per loaded game during video-enabled
play. Reset and state load do not rearm it. A halt or a restore that
discards activity before the next visible field can prevent the warning.
The frontend controls message display and save file writes.

### Cheats

The frontend's cheat list (in RetroArch, **Quick Menu > Cheats**) accepts
GameShark codes of the form `XXXXXXXX YYYY`, as N64 cheat files and the
libretro cheat database write them; codes in one entry can be joined with
`+`. The core supports 80/81 and A0/A1 stores, D0–D3 conditionals, the
50 repeater, F0/F1 boot-time stores and 88/89/A8/A9 button stores, the same subset as
`pinch64 cartridge run --cheats` (see
[Cheat pilot](../../docs/TESTING.md#cheat-pilot)). Boot-time codes apply
once, when codes first apply after the game starts or resets: one turned
on later takes effect after a reset. Button codes store only while the
GameShark button is held. The button is unbound by default: the
**GameShark button** core option (`pinch64_gameshark_button`) makes controller 1's Select the button
(remap it like any other RetroPad button). A Voice Recognition Unit
already uses Select, so with the unit plugged in the option does nothing.
An entry with any other code, such as a D8 code, or an address beyond
installed RDRAM, applies none of its codes. Each time the frontend sends
its cheats, the log names every refused entry, with its code and the
reason, and the frontend shows one notice.

Cheat entries carry codes only, so the core cannot check which game
revision they were written for. RetroArch loads a game's own cheat file by
the content's name, so keep one file per revision. A
`pinch64 cartridge run --cheats` file can name its revisions with
`cartridge` lines (see [Cheat pilot](../../docs/TESTING.md#cheat-pilot)).

The core receives cheats when the frontend applies them. In RetroArch that
is **Apply Changes** in the cheat menu, or each toggle and each game load
when **Apply Cheats After Toggle** or **Apply Cheats After Game Load** is
on (both are off by default). RetroArch numbers only the enabled cheats
it sends, so a log's entry number can differ from the menu position. The
core forgets its cheats when the game unloads, and so does RetroArch's
cheat list: after reloading the game, load and apply them again. With
**Apply Cheats After Game Load** on, RetroArch applies a game-specific
cheat file for you. Cheats stay set across reset and state loads.

A save state records the cheats that were active when it was saved, and
loads only while the same cheats are active: the same codes in the same
order, however they are spelled or split into entries. A state saved
without cheats loads only with every cheat off. Otherwise the load is
refused before anything changes, with the notice **No load (cheats)**, and
the log says whether the state was saved with cheats, without them or with
others. Apply the state's cheats, or turn them off, and load it again.
Rewind loads states too, so it stops at the point where the cheats last
changed. Run-ahead and preemptive frames, which the supplied info file
keeps off, also load states: if forced on, RetroArch turns them off at the
first cheat change.

Enabled entries apply in index order before every field, but only while
the game has the VI enabled (selects a pixel type), which can start while
the screen is still black. Boot code runs with the VI off and never sees
them; a game that turns the VI off pauses them. Turning a cheat off or
removing every cheat does not undo values already written: reset, or turn
every cheat off and load a state saved without cheats, for a clean game. A cheat can change saved
progress; keep a backup save.

On the accurate engine, a code that patches game code reaches it only when the
game next loads that code into the CPU's instruction cache. Code still in the
cache runs unchanged, and an 80/81 patch that lands in a data-cache line waits
until the game writes that line back, so such a patch may never take effect.
The fast engine keeps no such copies, so there the patch takes effect at once.
With the supplied info file, netplay and run-ahead stay unavailable, because
it does not declare deterministic states.

### Protect saves from state loads

**Protect saves from state loads** defaults to **enabled**. Check it for
each game, since a game-specific setting can override the core setting.
An older RetroArch profile can contain **disabled** even if you never
changed the option. Pinch64 treats that old value as **enabled**. Only
**allow rollback** lets a compatible state replace newer saves. Turning
protection back on cannot recover progress already overwritten.

1. With RetroArch closed, back up the save and state directories together.
   Preserve the core version that created the states.
2. Before opening the game, turn off automatic state loading in
   RetroArch's saving settings. Open the game, set **Protect saves from
   state loads** to **enabled** in Core Options and save the choice.
3. Close and reopen the game with automatic loading still off. Confirm
   the option is enabled and check your in-game progress. With frontend
   info logging enabled, look for `Pinch64: state loads protect saves`.

If the load messages disagree, see [When a state fails to load](#when-a-state-fails-to-load).

RetroArch's **Block SRAM Overwrite** alone can still lose progress.
In [1.22.2 on Windows](https://github.com/boburning/pinch64/issues/13#issuecomment-7747609896)
and [1.20.0 on Linux](https://github.com/boburning/pinch64/issues/13#issuecomment-7747637641),
the frontend put its backup back before the next run published the older
progress. A frontend that omits `pinch64_protect_saves` or supplies an
unknown value now gets protection. A frontend without core options can
still load a compatible state with matching progress.

With protection enabled, the core refuses a cartridge state if it would
change committed save bytes, an accepted programming or erase operation,
or the contents of a mounted Controller Pak on any port. A Transfer Pak
requires matching Game Boy battery RAM. For Game Boy cartridges with a
timer, and for an N64 cartridge clock (its `.rtc` file), the full emulated
clock must also match at the same guest tick, so for a running clock
protection refuses a state saved at any other moment. Two clocks
can differ by a fraction of a second even with identical save files. A
64DD disk's written blocks and a SummerCart64 SD card's written sectors
must match too.

For an intentional rollback, keep automatic loading off. Work on a copy of
the save directory. Set **Protect saves from state loads** to **allow
rollback** and reopen the game. The log will say `Pinch64: state loads
can roll back saves`. Loading a compatible state now restores its complete
progress, even if the save is newer. This choice can persist and affect
other games. Check the result, change the option back to **enabled** and
reopen the game before continuing. Reset alone does not change the policy.

The comparison uses live progress when the frontend applies the state.
Frontends must load the ordinary save before applying a state. A
successful restore takes precedence over later writes by the frontend.
RetroArch can run the guest before applying an automatic load, so a game
that writes on startup may already have changed its save by then.
The guest can still write its saves, and the frontend still manages save
files and auto-states. Keep automatic loading off for valuable progress.
Protection cannot separate two games that the frontend points at the same
ordinary save. Check the [game and archive names](#keep-zip-games-and-their-saves-together)
and the actual save paths before opening another copy.

### Changing a Pak during play

Wait until the game has finished saving. Frontends that signal option
changes through `RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE` can remove or
insert a Pak on each port independently. Use the two steps above so the
game can poll an empty slot. Changing directly between two occupied types
keeps the old Pak in place and requests a warning. Reset applies the
selected option directly, including on frontends without update support.
Each controller that a Transfer Pak subsystem gives a Game Boy cartridge
stays a Transfer Pak throughout the session.

After loading a state, let the game run before closing it. Pinch64 publishes
restored progress to frontend save memory on the next run that executes the guest. If a reset
removes a Controller Pak before then, the core keeps the restored card
until that run or until the same port takes it back.

Pinch64 checks for updates before advancing the guest. It waits for pending
SI work to finish and retries on subsequent runs. A newer update supersedes
any pending choices. If the frontend is recreating its Vulkan context,
the core keeps the latest request until the guest can run again.
Missing or unrecognized values never authorize live
changes. With frontend logging, the core reports the requested, effective
and pending slots. The frontend owns flushing save memory to disk.

### Output negotiation

After a successful Vulkan context reset the core logs the selected
[renderer profile](../../docs/GRAPHICS_STRATEGY.md#device-capability-record)
alongside the device, timing contract and CPU and RSP modes. A refused
attachment can report the capability check that failed. Confirm the
displayed image separately.

When timing and maximum frame size change together, the core offers both
in one AV update before delivering audio or video. This lets a frontend
restart its drivers once. On refusal the core tries timing alone, then
size alone at the original timing if timing was refused too. It never
presents a frame larger than the accepted maximum.

Frontends call back into the core from inside callbacks. RetroArch 1.18 calls
`retro_set_environment` and `retro_get_system_av_info` while handling
`SET_SYSTEM_AV_INFO`. So the adapter never holds a lock while a frontend
callback runs. A test drives the fixture through a fake frontend that re-enters
the core this way, and it times out if a lock is held.

During a run, each input read, environment command, audio submission and
video refresh uses the callback registered at that point. A poll can
install a new input reader. If a driver accepts only part of a stereo
batch and replaces itself, its successor receives the remaining pairs
in order. Withdrawing the audio callback or returning zero ends delivery
for that field. Even Vulkan's `set_image` can replace the video callback
before the core signals the frame.

Each `retro_set_environment` call supersedes pending option, controller and
subsystem registrations, even when it installs the same function again.
If the callback changes during the Vulkan support query, the core keeps
software video. Once the frontend accepts `SET_HW_RENDER`, the core must
use hardware video. A callback installed during that command gets its own
version query before the core offers a negotiation interface. If the
callback disappears or changes again during the query, the core skips
the offer. Without a device it can only repeat the previous frame.

`pinch64-desktop`'s `tests/replay.rs` drives this core through its C entry
points with a recorded input sequence and compares per-field canonical
observations with the desktop adapter (M1-05). It covers a fresh replay, a state
reload in place, and state saved by either adapter restored in the other. The
core passes a frame every run. For a field without a usable new scanout (none,
one outside the diagnostic subset, one without a whole frame of pixels, or one
larger than the frontend accepted), the libretro side records the previous
frame, or black of the nominal size before the first, where the desktop trace
records `-` or the new scanout; the comparison reports that field as a
mismatch. The fixture scans out every field at 320×240, so the replay meets
none of these cases. Conversely, a repeated frame identical to the new
scanout cannot be told apart from it: the fixture's picture is the same from
field 1 on, so the replay does not check that libretro replaces its frame after
field 1. The core's own tests cover frame replacement: by a larger frame, and
by a new frame of the same size with different pixels.

In RetroArch 1.18.0, state saves and loads need a core info file declaring
save states, or `core_info_savestate_bypass`. The supplied info file declares
`savestate_features = "serialized"`: save, load and rewind. RetroArch requires
`deterministic` for run-ahead, preemptive frames and netplay, so it keeps them
off. Those modes are deferred, and rewind is adopted for its own scope
([#37](https://github.com/boburning/pinch64/issues/37)). Rewind loads go
through the same save protection as other state loads, and RetroArch reports
them as ordinary loads:
- Under the default protection, rewind cannot go back past the guest's last
  save write. RetroArch keeps playing forward while rewind is held. The
  protection notice appears once per held rewind, not on every refused frame.
- A session with a running cartridge clock, or a Transfer Pak cartridge with
  a running MBC3 timer, refuses every older state (see above), so it cannot
  rewind at all. RetroArch still plays its reversed rewind audio while the
  game runs forward, and drops the refused history it popped.
- "Allow rollback" lifts both limits and rolls progress back with the
  state.
RetroArch wraps this core's buffer in a `RASTATE` `MEM ` block.

`tests/cartridge.rs` drives cartridge content through the C entry points with
authored images booted by libdragon's compatibility IPL3:
- a PAL boot initially reports PAL and 50 Hz with 48 kHz audio.
  Unload and NTSC reload restore NTSC timing. The nominal PAL rate follows
  [Mupen64Plus-Next](https://github.com/libretro/mupen64plus-libretro-nx/blob/8623e490/mupen64plus-core/src/device/rcp/vi/vi_controller.c#L48-L59).
  Guest VI registers still determine field boundaries.
- an authored guest records the IPL3 memory size and probes independent
  words at 3 MiB and 7 MiB. It increments a boot count in SRAM across reset
  while the rest of the frontend save remains intact.
- a save loaded into save memory, in the layout above, is the one the guest
  counts from;
- reset keeps that save, and the rest of the file is kept;
- the address stays fixed;
- all three dump byte orders load;
- each board type gets its size and round-trips a loaded file;
- controllers 2–4's Controller Paks count in their own Pak regions, and their
  Rumble Paks vibrate libretro port *n* − 1 until removal, reset, disconnect,
  unload, deinit or a halt. Live removal and reinsertion on all four ports
  preserve the running guest and independent save regions. A refused stop
  is retried on the next run;
- a damaged image, or a dump extension with an unknown first word, is refused;
- a drawing guest stops until reset without `rdp`; with `--features rdp` on a
  Vulkan device it is drawn red into the software frame, the frame passed after
  reset is still red (fresh or retained);
- a cartridge state keeps one size while loaded, refuses a short buffer,
  damaged or truncated bytes and another cartridge without changing the
  session, and every restore of it (in place after a reset, or in a newly
  loaded core before its first run) replays the same frames, audio and save,
  which reaches save memory at the next run;
- rewinding through one state per run, newest first, continues the same
  timeline from each state. Save protection refuses the state from before the
  guest's save write and changes nothing. Repeating that refusal before each
  run reports it once, and an attempt after a run without a refusal is
  reported again.

`tests/vulkan.rs` drives the hardware context with a fake frontend on a
Vulkan instance of its own (lavapipe in CI): negotiation version 0 or a
refused context keeps software frames; an accepted context without
`create_device` passes only dupes; a negotiated device passes images in
`SHADER_READ_ONLY_OPTIMAL` with `RETRO_HW_FRAME_BUFFER_VALID` under an
exclusive, non-recursive queue lock. The tests exercise both v1 and v2, including
wrapper refusal, retry and the selected physical device. They cover sparse sync indices,
mask changes, repeated images, context loss, a reset while no context
exists, and contexts with a foreign device, no device or no wait callback.
A state restored on the negotiated device rebuilds the renderer there and
replays the same frames; without a context it is refused, the next context
continues the session, and a state saved while detached restores there. `pinch64-rdp` compares the delivered image's
texels with a host scanout and rechecks them after later deliveries and
renderer destruction.

Not provided: cartridge video without `--features rdp`, memory maps other
than save memory, cheat code types beyond those [listed](#cheats), special content, core options beyond those listed above, rendering on a
frontend-created Vulkan device without negotiation, and frontend-independent pacing. The
frontend owns pacing, presentation, audio buffering and state files.

## Field timing

After ten consecutive field starts with the same modeled rate between 45
and 65 Hz inclusive, the core offers a change of at least 0.001 Hz through
`RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO`. This avoids restarting frontend
drivers for transient modes or the one-clock difference between nominal and
progressive NTSC fields. The estimate averages both interlace parities and
all five VI leap steps. Blank or unfinished requests break the streak.

The frontend still controls pacing. A refusal retains the previous rate and
is logged once for that stable mode when logging is available. Reset restarts
observation with the last accepted rate. A new load starts with the boot
profile. Neither the region nor the 48 kHz cartridge output rate changes
with VI programming. Rapid, irregular and out-of-range timings keep the
last announced rate.

## Save file layout

When the frontend offers logging, a successful cartridge load reports the
selected save device and its exact cartridge byte count at info level. The log
identifies a homebrew declaration or a header hint as the source and reports
the board as unresolved when the core cannot select one.

RetroArch v1.22.2 [sorts saves into per-core directories by default](https://github.com/libretro/RetroArch/blob/v1.22.2/config.def.h#L917-L921).
A shared save directory is a frontend configuration. Treat a file copied
between core directories as explicit interchange and copy it while both
sessions are closed. Preserve the original. RetroArch may read only what fits
and write the file back at the receiving core's buffer size.

Pinch64's cartridge save memory uses Mupen64Plus-Next's combined
[`save_memory_data` layout](https://github.com/libretro/mupen64plus-libretro-nx/blob/8623e490a8773fcb6c10f424cebbdb0ac44e88ea/libretro/libretro_memory.h).
[ParaLLEl-N64's source](https://github.com/libretro/parallel-n64/blob/9c419e3bd0437bdc73430b3fca19a6a8aaf07081/libretro/libretro.c#L4636-L4650)
exposes the same size for cartridges without a mounted 64DD disk. Its 64DD
layout includes a disk suffix. The [RetroArch cold-copy test](https://github.com/boburning/pinch64/issues/13#issuecomment-7649858170)
covered Pinch64 and Mupen64Plus-Next on Linux with 32 KiB SRAM and a
Controller Pak. A [separate Linux RetroArch test](https://github.com/boburning/pinch64/issues/13#issuecomment-7654103019)
round-tripped 32 KiB SRAM with Pak 1, both EEPROM sizes and chip-aware
FlashRAM between Pinch64 and ParaLLEl-N64. These tests used authored
programs and closed copies.

| Offset | Bytes | Contents |
| --- | --- | --- |
| `0x00000` | `0x800` | EEPROM (4 Kbit boards use the first `0x200`), cartridge byte order |
| `0x00800` | `4 × 0x8000` | Controller Paks 1–4, bytewise. Each port retains its last loaded or published card when empty. |
| `0x20800` | `0x8000` | 32 KiB SRAM, each 32-bit word's bytes reversed |
| `0x28800` | `0x20000` | FlashRAM, each 32-bit word's bytes reversed |

The file is `0x48800` bytes. Mupen64Plus addresses SRAM and FlashRAM as
host-order words (`^S8`, which is 3 on little-endian hosts, in
`osal/preproc.h`), so its files hold each word's bytes reversed; it copies
EEPROM bytewise. Pinch64 retains loaded data in inactive regions of the
combined layout. Before the frontend loads data, the buffer contains four
formatted one-bank Paks and all ones elsewhere outside the board. The new
cards use serials 1–4 by port so fresh boots are reproducible. These serials
repeat across files. Earlier builds supplied unformatted cards with all
zeros or all ones. Pinch64 preserves those bytes on load. Back up the file
before using a game's format command. A frontend that supplies only part
of a save leaves the remaining bytes at their initial values.

**FlashRAM users should test a copy in a separate save directory.** Check
that the receiving game loads the expected progress, then save, close and
relaunch to verify the update. Keep the original even if RetroArch reports
a successful write. Pinch64 uses halfword-indexed Macronix MX29L1100 for
[eight identified boards](../pinch64-core/src/save_boards.rs) and
byte-addressed Matsushita for other supported FlashRAM boards, including
the homebrew ED declaration. Earlier builds used Matsushita for all boards.
The 128 KiB data stays in place. Back up older saves before playing on a
new build, since a chip change can affect which data the game reads.
The Mupen64Plus-Next revision above [selects a Macronix chip](https://github.com/libretro/mupen64plus-libretro-nx/blob/8623e490a8773fcb6c10f424cebbdb0ac44e88ea/mupen64plus-core/src/main/main.c#L1393-L1394)
that [reads in halfword address units](https://github.com/libretro/mupen64plus-libretro-nx/blob/8623e490a8773fcb6c10f424cebbdb0ac44e88ea/mupen64plus-core/src/device/cart/flashram.c#L199-L213).
ParaLLEl-N64 also [selects Macronix](https://github.com/libretro/parallel-n64/blob/9c419e3bd0437bdc73430b3fca19a6a8aaf07081/mupen64plus-core/src/main/main.c#L817-L818)
and [reads in halfword units](https://github.com/libretro/parallel-n64/blob/9c419e3bd0437bdc73430b3fca19a6a8aaf07081/mupen64plus-core/src/device/cart/flashram.c#L196-L208).
In a [Linux RetroArch round trip](https://github.com/boburning/pinch64/issues/13#issuecomment-7649889812),
a test program that checked the chip ID updated one byte as intended.
Assuming byte addressing on both cores made it read the wrong page and
overwrite all 128 bytes of the target page. The file size stayed the same.

**Keep separate per-core save directories and untouched backups for banked
96 KiB and linear 128 KiB SRAM.** Pinch64 appends these boards at
`0x48800` in cartridge byte order. When a file contains only the combined
layout, Pinch64 preserves its ordinary SRAM and starts the extended board
erased. Mupen64Plus-Next and ParaLLEl-N64 treat those header types as
32 KiB SRAM. In the ParaLLEl-N64 test above, RetroArch dropped the entire
extension on both copies and reported a successful save.

Pinch64 asks the frontend to warn once when loading either large board.
The frontend controls the save path and may decline or hide the message.
Keep 64DD media and their backups separate as well.

## Android cross-build check

The core with `--features rdp` cross-builds for Android with the pinned NDK
(r30, `30.0.16248370`, from [DEPENDENCIES](../../docs/DEPENDENCIES.md)) and
API level 26, the Android app's minimum. On a Linux host, with the
paraLLEl-RDP submodule initialized:

```bash
ndk=/path/to/android-ndk-r30/toolchains/llvm/prebuilt/linux-x86_64/bin
rustup target add aarch64-linux-android x86_64-linux-android
for arch in aarch64 x86_64; do
  ARCH=$(echo "$arch" | tr a-z A-Z)
  env "CC_${arch}_linux_android=$ndk/${arch}-linux-android26-clang" \
      "CXX_${arch}_linux_android=$ndk/${arch}-linux-android26-clang++" \
      "AR_${arch}_linux_android=$ndk/llvm-ar" \
      "CARGO_TARGET_${ARCH}_LINUX_ANDROID_LINKER=$ndk/${arch}-linux-android26-clang" \
      cargo build --locked --release --target "$arch-linux-android" \
      -p pinch64-libretro --features rdp
done
```

Each build writes `target/<triple>/release/libpinch64_libretro.so`.
`pinch64-rdp` links the NDK's C++ runtime statically on Android, so the
library needs only `libc.so`, `libdl.so` and `liblog.so`. Set
`CXXSTDLIB=c++_shared` when linking into a module that already uses the shared
runtime, such as a Qt for Android app. volk loads the
Vulkan loader at run time. The load segments are 16 KiB aligned, as
Android 15 devices with 16 KiB pages require. This is a build check only.
Loading the core in RetroArch for Android, the Android app's own renderer
path and device qualification remain open ([#33](https://github.com/boburning/pinch64/issues/33),
[#12](https://github.com/boburning/pinch64/issues/12)).

## Pinned libretro interface

`src/sys.rs` is generated, not hand-written. It comes from the canonical header:

| Item | Value |
| --- | --- |
| Repository | [libretro/libretro-common](https://github.com/libretro/libretro-common) |
| Commit | `ae22debd425c33fe355ac2e51d9a140d7e8b3fa6` (2026-11-21) |
| File | `include/libretro.h`, SHA-256 `469b0fbe2919ca9f5372b48a94ff8af51f70ee00c364798ec70670ecf6b7f9da`, MIT, `RETRO_API_VERSION 1` |
| Generator | `bindgen` 0.73.2 (`cargo install --locked bindgen-cli@0.73.2`) with libclang 19 |

Only the items the adapter uses are generated. bindgen's size, alignment and
offset assertions are kept. A `const` block in `src/frontend.rs` puts each
exported `retro_*` function next to the generated declaration, so a signature
mismatch fails to compile.

The binding is committed, not generated at build time. Building therefore
needs no libclang. The existing crates (`libretro-sys` 0.1.1 and
`rust-libretro-sys` 0.3.2) bind older headers, and the latter runs bindgen at
build time.

To regenerate and compare (the output must be identical):

```bash
curl -L -o "${TMPDIR:-/tmp}/libretro.h" https://raw.githubusercontent.com/libretro/libretro-common/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro.h
```

```bash
echo "469b0fbe2919ca9f5372b48a94ff8af51f70ee00c364798ec70670ecf6b7f9da  ${TMPDIR:-/tmp}/libretro.h" | sha256sum -c
```

```bash
bindgen "${TMPDIR:-/tmp}/libretro.h" --use-core --ctypes-prefix core::ffi --no-doc-comments --allowlist-var 'RETRO_API_VERSION|RETRO_ENVIRONMENT_(SET_MESSAGE|GET_MESSAGE_INTERFACE_VERSION|SET_MESSAGE_EXT)|RETRO_ENVIRONMENT_SET_PIXEL_FORMAT|RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS|RETRO_ENVIRONMENT_GET_LOG_INTERFACE|RETRO_DEVICE_JOYPAD|RETRO_DEVICE_ANALOG|RETRO_DEVICE_ID_JOYPAD_.*|RETRO_DEVICE_INDEX_ANALOG_LEFT|RETRO_DEVICE_ID_ANALOG_[XY]|RETRO_REGION_NTSC|RETRO_REGION_PAL|RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO|RETRO_DEVICE_INDEX_ANALOG_RIGHT|RETRO_MEMORY_SAVE_RAM|RETRO_MEMORY_RTC|RETRO_MEMORY_SYSTEM_RAM|RETRO_ENVIRONMENT_(GET_VARIABLE|GET_VARIABLE_UPDATE|SET_VARIABLES|GET_RUMBLE_INTERFACE|SET_CONTROLLER_INFO|SET_SUBSYSTEM_INFO)|RETRO_DEVICE_NONE|RETRO_DEVICE_MOUSE|RETRO_DEVICE_ID_MOUSE_(X|Y|LEFT|RIGHT)|RETRO_ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE|RETRO_ENVIRONMENT_GET_SAVESTATE_CONTEXT|RETRO_ENVIRONMENT_GET_THROTTLE_STATE|RETRO_ENVIRONMENT_SET_AUDIO_BUFFER_STATUS_CALLBACK|RETRO_ENVIRONMENT_(SET_HW_RENDER|GET_HW_RENDER_INTERFACE|SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE|GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT)|RETRO_ENVIRONMENT_(GET_SYSTEM_DIRECTORY|GET_SAVE_DIRECTORY|SET_DISK_CONTROL_EXT_INTERFACE)' --allowlist-type 'retro_message|retro_message_ext|retro_av_enable_flags|retro_savestate_context|retro_pixel_format|retro_input_descriptor|retro_log_callback|retro_log_level|retro_variable|retro_rumble_interface|retro_rumble_effect|retro_controller_info|retro_controller_description|retro_throttle_state|retro_audio_buffer_status_callback|retro_subsystem_info|retro_subsystem_rom_info|retro_subsystem_memory_info|retro_hw_render_callback|retro_hw_context_type|retro_hw_render_interface_type|retro_hw_render_context_negotiation_interface_type|retro_hw_render_context_negotiation_interface|retro_disk_control_ext_callback' --allowlist-function 'retro_(set_environment|set_video_refresh|set_audio_sample|set_audio_sample_batch|set_input_poll|set_input_state|init|deinit|api_version|get_system_info|get_system_av_info|set_controller_port_device|reset|run|serialize_size|serialize|unserialize|cheat_reset|cheat_set|load_game|load_game_special|unload_game|get_region|get_memory_data|get_memory_size)' --rustified-enum retro_message_target --rustified-enum retro_message_type --rustified-enum retro_pixel_format --rustified-enum retro_log_level --rustified-enum retro_rumble_effect -o "${TMPDIR:-/tmp}/sys.rs"
```

```bash
diff "${TMPDIR:-/tmp}/sys.rs" crates/pinch64-libretro/src/sys.rs
```

### Vulkan interface

`src/sys_vulkan.rs` is generated from `include/libretro_vulkan.h` at the
same commit (SHA-256
`8c17fe6647069e22779cc5126cef43f8f5f0c83debf2ca2726385b5c8f493f9d`, MIT) with
the Vulkan headers of the paraLLEl-RDP submodule. Its enums come from
`src/sys.rs`, and `VkStructureType` and `VkFormat` are plain integers. The
`sys.rs` command above covers the hardware-rendering items it needs. Fetch the
header next to `libretro.h`, then generate, format and compare:

```bash
curl -L -o "${TMPDIR:-/tmp}/libretro_vulkan.h" https://raw.githubusercontent.com/libretro/libretro-common/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro_vulkan.h
```

```bash
echo "8c17fe6647069e22779cc5126cef43f8f5f0c83debf2ca2726385b5c8f493f9d  ${TMPDIR:-/tmp}/libretro_vulkan.h" | sha256sum -c
```

```bash
bindgen "${TMPDIR:-/tmp}/libretro_vulkan.h" --use-core --ctypes-prefix core::ffi --no-doc-comments --allowlist-var 'RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION' --allowlist-type 'retro_vulkan_image|retro_vulkan_context|retro_hw_render_interface_vulkan|retro_hw_render_context_negotiation_interface_vulkan' --blocklist-type 'retro_hw_render_interface_type|retro_hw_render_context_negotiation_interface_type|VkStructureType|VkFormat' --raw-line 'use super::sys::{retro_hw_render_context_negotiation_interface_type, retro_hw_render_interface_type};' --raw-line 'pub type VkStructureType = core::ffi::c_uint;' --raw-line 'pub type VkFormat = core::ffi::c_uint;' -o "${TMPDIR:-/tmp}/sys_vulkan.rs" -- -I"${TMPDIR:-/tmp}" -Ithird_party/parallel-rdp-standalone/vulkan-headers/include
```

```bash
rustfmt --edition 2024 "${TMPDIR:-/tmp}/sys_vulkan.rs" && diff "${TMPDIR:-/tmp}/sys_vulkan.rs" crates/pinch64-libretro/src/sys_vulkan.rs
```

## Real-frontend checks

The host checks use RetroArch 1.18.0 (Ubuntu 24.04 `retroarch 1.18.0+dfsg-1`)
under Xvfb with Mesa llvmpipe. Run it inside `dbus-run-session`: without a
session bus, RetroArch's GameMode/D-Bus initialisation aborts. Use
`video_gpu_screenshot = "false"` to get the core's own frame from
`--max-frames-ss`. Record audio losslessly with a recording config that sets
`acodec = flac`; the default AAC is lossy. After the core announces the guest
audio rate, RetroArch restarts the recording under its `records` directory at
32,006 Hz. RetroArch's `x` input driver accepts keys sent with `xdotool` to
its window under Xvfb. Exact commands and results are recorded with the
M1-03/M1-05 evidence.

The hardware context (M3-06) was checked in the same RetroArch with
`video_driver = "vulkan"` and `video_gpu_screenshot = "true"`, so screenshots
capture the presented image. With libdragon `98154daf` examples `vtest`,
`spriteanim`, `fontdemo` and `rspqdemo`, screenshots at frames 300 to 1200 are
byte-identical to those of the software path on main. Network commands
(`network_cmd_enable`, port 55355) sent `FULLSCREEN_TOGGLE` twice and `RESET`
during `spriteanim`; the log shows the renderer rebuilt on each new context,
the sprites keep moving in later screenshots, and RetroArch exits cleanly.
llvmpipe timing in this check is not a performance result.
