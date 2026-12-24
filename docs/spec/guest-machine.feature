# Sources: docs/ARCHITECTURE.md ("Supported cartridge boot variants", "Memory, code and execution",
#          "Graphics, restore and persistence"), docs/TESTING.md ("Evidence and independent expectations"),
#          docs/DECISIONS.md (D31)
@core @machine
Feature: Emulate one deterministic Nintendo 64
  As a player, a frontend or a developer
  I want the emulated console to depend only on its content, setup and input
  So that saves, states, rooms and replays mean the same thing everywhere

  Rule: Cartridges boot with their own boot code

    @implemented
    Scenario Outline: Boot a supported boot chip family
      Given a cartridge image whose boot code matches CIC <cic>
      When the console starts
      Then the cartridge's own IPL3 runs after the modeled handoff
      And no console firmware file is read

      Examples:
        | cic         |
        | 6101        |
        | 6102 / 7101 |
        | 6103 / 7103 |
        | 6105 / 7105 |
        | 6106 / 7106 |

    @unqualified
    Scenario: Boot a CIC 7102 cartridge
      Given an image that matches the published CIC 7102 checksum
      When the console starts
      Then it is accepted
      But no real image has been tested

    @implemented @edge
    Scenario Outline: Refuse what can't boot
      Given an image <image>
      When the console starts
      Then it is refused with a reason before any guest code runs

      Examples:
        | image                                         |
        | with an unknown first word                    |
        | with a partial swap unit                      |
        | whose boot code matches no supported checksum |

    @implemented
    Scenario Outline: Select the television standard
      Given a cartridge whose header says <header>
      When it boots
      Then the console is <console>

      Examples:
        | header                        | console |
        | a North American destination  | NTSC    |
        | a European destination        | PAL     |
        | a region-free homebrew header | NTSC    |

    @implemented @edge
    Scenario Outline: Hardware outside the present scope
      Then a <system> is not supported

      Examples:
        | system                 |
        | Brazilian MPAL console |
        | Aleck64 arcade board   |
        | iQue Player            |

  Rule: The same inputs give the same machine

    @implemented @nfr
    Scenario: Repeat a run
      Given the same image, setup, committed saves and controller input
      When the run is repeated on the same build
      Then guest time, traces, pictures and saves are identical

    @implemented @nfr
    Scenario: Host speed is not guest time
      Given a host that is slow, paused or fast-forwarding
      Then guest clocks advance only with guest work
      And no host clock changes a guest interrupt, DMA or timer

    @implemented @nfr
    Scenario Outline: Execution engines agree
      Given an image, setup and input that the engine's checks cover
      When it runs on <engine> and on the reference path
      Then the guest-visible state matches at every compared boundary

      Examples:
        | engine                      |
        | the native CPU, where built |
        | the native RSP              |
        | the integer IR              |

    @implemented @nfr
    Scenario: Native code falls back safely
      Given the native engine can't run a piece of guest code
      Then the reference engine runs it with the same result
      And diagnostics count generated and reference work separately

  Rule: A snapshot holds the whole machine

    @implemented
    Scenario: Restore in the middle of an operation
      Given a snapshot was taken while a DMA, a save write and an interrupt were pending
      When it is restored and run on with the same input
      Then it continues exactly as the uninterrupted run did

    @implemented @edge
    Scenario: Another build made the snapshot
      Given a snapshot from a core built from other sources
      When it is restored
      Then it is refused and the running machine is unchanged

    @implemented @edge
    Scenario: A failed restore changes nothing
      Given a damaged snapshot
      When it is restored
      Then the live session and its saves stay as they were

  Rule: Save hardware behaves like hardware

    @implemented
    Scenario: EEPROM is busy while it programs
      Given EEPROM in its default timed mode
      When the game writes a block and writes again at once
      Then the chip answers busy and rejects the second write
      And the player warns that the game should be checked after reopening

    @implemented @edge
    Scenario: The game declares no known save board
      Given an image whose header selects no save device
      When it runs
      Then it has no cartridge save and the unresolved board is reported

  Rule: Unknown behavior is not made up

    @implemented @nfr
    Scenario: The guest does something that isn't modeled
      When the guest uses an unsupported operation
      Then the machine stops with a report of that operation
      And it does not go on with an invented result
