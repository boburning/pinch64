# Sources: crates/pinch64-libretro/README.md, crates/pinch64-libretro/pinch64_libretro.info, docs/PERIPHERALS.md
@libretro
Feature: Play in a libretro frontend
  As a RetroArch user
  I want an N64 core that respects my frontend
  So that video, input, saves and pacing work as for my other cores

  Rule: The frontend finds and loads the core

    @implemented
    Scenario: Install the core
      Given the core and "pinch64_libretro.info" are in the frontend's folders with their exact names
      When the frontend loads "Nintendo - Nintendo 64 (Pinch64)"
      Then cartridges in all three byte orders start

    @implemented @edge
    Scenario: Refuse damaged content
      When the frontend loads an image that the core refuses
      Then loading fails and the reason is in the frontend log

    @implemented
    Scenario Outline: Announce the console's timing
      When a <region> cartridge is loaded
      Then the core reports <region> and about <rate> fields a second with 48 kHz audio

      Examples:
        | region | rate |
        | NTSC   | 60   |
        | PAL    | 50   |

  Rule: The frontend owns pacing, presentation and files

    @implemented
    Scenario: Run one field at a time
      When the frontend calls "retro_run"
      Then the guest runs to its next video field start
      And the core delivers that field's audio and video and does no pacing of its own

    @implemented
    Scenario Outline: Draw with the available graphics path
      Given the frontend <frontend>
      When a cartridge draws
      Then the picture is <path>

      Examples:
        | frontend                                | path                                                          |
        | shares its Vulkan device by negotiation | an image on that device, without a copy through host memory   |
        | offers no Vulkan context                | drawn on the core's own device and passed as a software frame |

    @implemented @edge
    Scenario: The frontend rebuilds its video driver
      Given a game runs on the frontend's Vulkan device
      When I toggle fullscreen and the context is destroyed and reset
      Then the core rebuilds its renderer and the game goes on

  Rule: Progress lives in the frontend's save file

    @implemented
    Scenario: One save file for the cartridge and its cards
      Given a game that saves to its cartridge
      When the game saves and the frontend closes it
      Then the frontend's save file holds EEPROM, four Controller Paks, SRAM and FlashRAM in the Mupen64Plus-Next layout of 0x48800 bytes
      And the core writes no save file itself

    @implemented @edge
    Scenario: The way a ZIP is opened names the save
      Given "Alias.zip" holds only "Progress.v64"
      When RetroArch opens the ZIP itself
      Then the save is "Alias.srm"
      But when I select the file inside it, the save is "Progress.srm"

    @implemented @edge
    Scenario: A running cartridge clock and older states
      Given a game with a running cartridge clock, kept in an ".rtc" file, and save protection
      When I load a state from another moment
      Then the load is refused, because the state's clock differs from the running one

    @implemented
    Scenario: Feel the Rumble Pak
      Given controller 2 has a Rumble Pak and the frontend supports rumble
      When the game runs the motor
      Then the frontend's second pad vibrates
      And a reset, an unload or a stopped game asks it to stop

    @implemented @edge
    Scenario: Larger SRAM boards need separate folders
      Given a game with 96 KiB banked or 128 KiB linear SRAM
      When it loads
      Then the core warns once that other cores drop the data after the common layout

    @implemented @nfr
    Scenario: A state doesn't undo newer saves
      Given "Protect saves from state loads" is "enabled", which is the default
      And the game saved after a state was made
      When I load the state
      Then the load is refused with a "No load" notice that names the save
      And the game and the save are unchanged

    @implemented @edge
    Scenario Outline: Only one value allows a rollback
      Given the stored value of "Protect saves from state loads" is <value>
      Then protection is <protection>

      Examples:
        | value          | protection |
        | enabled        | on         |
        | disabled       | on         |
        | missing        | on         |
        | allow rollback | off        |

    @implemented @edge
    Scenario Outline: A state needs the same setup
      Given a state was made
      And <difference>
      When the frontend loads the state
      Then it is refused and the running game is unchanged

      Examples:
        | difference                                    |
        | another cartridge is loaded                   |
        | the core was built from other sources         |
        | other cheats are active                       |
        | another type of Pak is inserted               |
        | the Voice Recognition Unit is in another port |
        | the state is damaged or cut short             |

    @implemented
    Scenario: Rewind up to the last save
      Given rewind is on and protection is enabled
      When I hold rewind past the game's last save write
      Then the game goes no further back
      And the notice appears once

    @implemented
    Scenario Outline: Modes that need proven determinism stay off
      Given the supplied info file
      Then the frontend does not offer <mode> for this core

      Examples:
        | mode              |
        | run-ahead         |
        | preemptive frames |
        | netplay           |

  Rule: Core options choose hardware

    @implemented
    Scenario Outline: Use the default of an option
      Given the frontend uses the default that the core offers for "<option>"
      When a game loads
      Then its effective value is <default>

      Examples:
        | option                   | default                                        |
        | pinch64_expansion_pak    | Auto: 8 MiB unless homebrew declares it unused |
        | pinch64_pak1             | auto: a Pak the game is known to use or needs to save, or an empty slot |
        | pinch64_homebrew_eeprom  | timed                                          |
        | pinch64_stick_deadzone   | standard                                       |
        | pinch64_voice_unit       | off                                            |
        | pinch64_mouse            | off                                            |
        | pinch64_bio_sensor       | off                                            |
        | pinch64_debug_boards     | off                                            |
        | pinch64_gameshark_button | off                                            |
        | pinch64_protect_saves    | enabled                                        |
        | pinch64_engine           | fast on x86-64                                 |

    @implemented
    Scenario Outline: Choose the engine
      Given an x86-64 build of the core and "pinch64_engine" is <value>
      When a game loads
      Then the game's own code runs on the <engine> engine
      And a reset or a state load keeps that choice until the game is reloaded

      Examples:
        | value      | engine   |
        | "fast"     | fast     |
        | "accurate" | accurate |
        | missing    | fast     |
        | unknown    | fast     |

    @implemented
    Scenario Outline: States work with both engines
      Given a state was made with "pinch64_engine" at "<made>"
      When I load it with "pinch64_engine" at "<chosen>"
      Then the game goes on from it with the <chosen> engine

      Examples:
        | made     | chosen   |
        | accurate | fast     |
        | fast     | accurate |

    @implemented @edge
    Scenario: The frontend gives no usable Pak option
      Given the frontend answers a Pak option with nothing or an unknown value
      When a game loads
      Then controller 1 has a Controller Pak and controllers 2 to 4 have no Pak
      But for Free64Doom v0.23 and Doom 64 (US revision 0) that slot stays empty if the card fails its check

    @implemented
    Scenario: Swap a Pak during play
      Given controller 1 has a Rumble Pak
      When I set its option to "none", let the game run and then choose "memory"
      Then the game finds controller 1's Controller Pak

    @implemented @edge
    Scenario: Change directly between two Paks
      Given controller 1 has a Rumble Pak
      When I choose "memory" without "none" in between
      Then the old Pak stays and a warning asks for the empty step

    @implemented
    Scenario Outline: Press the C buttons
      When I press <button> on the RetroPad, or tilt the right stick that way
      Then the game sees <c>

      Examples:
        | button | c       |
        | X      | C-Left  |
        | A      | C-Right |
        | R2     | C-Down  |
        | R3     | C-Up    |

    @unqualified @edge
    Scenario: Two devices want one port
      Given the Voice Recognition Unit and the N64 Mouse are both set to controller 2
      When a game loads
      Then the Voice Recognition Unit is there and the mouse is not plugged in
      And the log has a warning

    @implemented
    Scenario: Say a word to the Voice Recognition Unit
      Given a voice game runs with the unit in controller 4 and is listening
      When I choose a word with Select and say it with L3
      Then the unit reports that word to the game
      And a message says whether the unit took it

    @unqualified
    Scenario: A synthetic pulse for the Bio Sensor
      Given "pinch64_bio_sensor" is "90 bpm"
      When a Bio Sensor game loads
      Then controller 1 reports a pulse of 90 beats a minute in guest time

    @implemented
    Scenario: Cheats from the frontend
      Given the frontend applies a cheat with a code that starts with 80 or 81
      Then the core applies it before each field while the game has video on
      But codes that start with F0 or F1 act once per start or reset
      And codes that start with 88, 89, A8 or A9 act only while the GameShark button is held
      And an entry with an unsupported code applies none of its codes and the log names it

  Rule: Subsystems add cartridges, disks and cards

    @implemented
    Scenario Outline: Load content with an extra medium
      When I load the subsystem "<subsystem>" with <content>
      Then <result>

      Examples:
        | subsystem   | content                       | result                                              |
        | transferpak | a game and a Game Boy ROM     | controller 1 has a Transfer Pak with that cartridge |
        | sc64        | homebrew and an SD card image | the homebrew can read and write the card            |

    @implemented @edge
    Scenario: Two Game Boy ROMs with the same name
      When I load two Game Boy ROMs called "red.gb" from different folders
      Then the core refuses, because the frontend names their saves after them

    @unqualified
    Scenario Outline: Load content that no real frontend has checked yet
      When I load the subsystem "<subsystem>" with <content>
      Then <result>

      Examples:
        | subsystem    | content                       | result                                            |
        | transferpak4 | a game and four Game Boy ROMs | each controller has its own Transfer Pak and save |
        | ndd          | a cartridge and a 64DD disk   | the cartridge finds the drive and the disk        |

    @unqualified
    Scenario: Swap 64DD disks
      Given a game runs from a playlist of two disks
      When I eject the disk, choose the other one and close the tray in the frontend's disk control
      Then the game finds the other disk
      And the first one keeps what the game wrote to it

    @unqualified
    Scenario: Boot a 64DD disk
      Given the drive IPL for the disk's region is in the frontend's system folder
      When I load an ".ndd" or ".d64" disk
      Then the drive boots it

    @unqualified @edge
    Scenario: The drive IPL is missing
      Given the system folder has no IPL for the disk's region
      When I load a disk
      Then it is not loaded and the log names the file that is needed

    @implemented @nfr
    Scenario: Never write to an SD card image
      Given homebrew writes to the card "Name.img"
      Then the image file is unchanged
      And the writes are in "Name.pinch64-sd" in the save folder and return at the next load

    @unqualified @nfr
    Scenario: Never write to a disk image
      Given a game writes to the disk "Name.ndd"
      Then the image file is unchanged
      And the writes are in "Name.pinch64-disk" in the save folder and return at the next load

    @implemented @edge
    Scenario: A write file belongs to another image
      Given "Name.pinch64-sd" was made for another version of "Name.img"
      When I load the card
      Then that file is left as it is
      And a message says that the card's writes are not saved

  Rule: External tools can read memory

    @implemented
    Scenario: Read system memory for achievements
      Given a tool in the frontend reads system memory
      Then it sees the console's memory as the CPU would load it
      And it can't change the game through it
