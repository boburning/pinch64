# Sources: cases/README.md, docs/REFERENCE_DIAGNOSTICS.md, docs/TESTING.md ("Headless cartridge field runs"),
#          crates/pinch64-headless/src/main.rs, crates/pinch64-desktop/README.md
@developer
Feature: Reproduce, inspect and automate guest behavior
  As an emulator developer or a test agent
  I want scriptable tools with honest results
  So that a finding can be reproduced and a pass means that something was checked

  Rule: A diagnostic case has one explicit outcome

    @headless @implemented
    Scenario Outline: Report the outcome of a case
      When I run "pinch64 case run" on a case where <situation>
      Then the outcome is "<outcome>"

      Examples:
        | situation                                                  | outcome     |
        | it reaches its stop and every declared comparison is equal | pass        |
        | a declared comparison differs                              | fail        |
        | "--skip" names it                                          | skip        |
        | the requested backend is not available                     | unsupported |
        | the instruction budget runs out first                      | timed_out   |
        | the program does not match its content hash                | error       |
        | the manifest declares no expectations                      | error       |
        | the manifest is larger than 1 MiB                          | error       |

    @headless @implemented
    Scenario Outline: Report the run in the exit status
      When I run "pinch64 case run" and the outcomes are <outcomes>
      Then the exit status is <status>

      Examples:
        | outcomes          | status |
        | pass, pass        | 0      |
        | pass, skip        | 0      |
        | skip              | 1      |
        | pass, unsupported | 1      |
        | pass, timed_out   | 1      |

    @headless @implemented @edge
    Scenario: A wrong command line
      When I run "pinch64 case run --no-such-option"
      Then the exit status is 2

  Rule: Cartridge commands read their inputs and never change them

    @headless @implemented
    Scenario: Inspect an image
      Given the same dump in z64, v64 and n64 order
      When I run "pinch64 cartridge inspect" on each
      Then each has the same SHA-256
      And the report has the size, game code, version, boot chip, television rule and save board
      And no save or player setting is read

    @headless @implemented
    Scenario: Run a number of fields
      When I run "pinch64 cartridge run --fields 600 game.z64"
      Then the report has each request's outcome and guest time, and the save's digests at boot and at the end
      And the exit status is 0 only if every request ran, no halt occurred and every requested check passed

    @headless @implemented
    Scenario: Replay a recorded run
      Given a movie was written with "--movie-out"
      When I run the same image with "--movie" and the same starting save, Paks, memory and rendering options
      Then the recorded cheats and input are used
      And adding "--cheats" is refused, because the movie has its own

    @headless @implemented @edge
    Scenario: Native code was required and none ran
      Given a build with the native CPU
      When I run with "--engine native --require-native-retirement" and no generated instruction retires
      Then the run fails instead of passing on the reference CPU

    @headless @implemented
    Scenario: Apply several patches in order
      When I run "pinch64 cartridge run --patch a.bps --patch b.bps" on an image
      Then "b.bps" is checked against and applied to the result of "a.bps"
      And the report identifies the patched image

    @headless @implemented
    Scenario: Convert a save from another emulator
      Given a save from Mupen64Plus and its game
      When I run "pinch64 cartridge migrate-save" with that profile and "--save-out"
      Then the command previews what it found and writes a new file for Pinch64
      And the source is only read
      And no profile is guessed from the file

  Rule: A debugger does not disturb the guest

    @headless @implemented
    Scenario: Debug with GDB
      Given "pinch64 cartridge gdb --listen 127.0.0.1:2345 crash.z64" waits
      When GDB connects, sets a breakpoint and continues
      Then the guest stops before that instruction runs
      And stopping and stepping reach the same state and guest time as an uninterrupted run

    @headless @implemented @edge
    Scenario Outline: Refuse what the debugger can't do safely
      When <request>
      Then it is refused and the guest is unchanged

      Examples:
        | request                                             |
        | I listen on an address that is not loopback         |
        | the client writes to guest memory                   |
        | the client writes to a register                     |
        | the client reads memory outside KSEG0 and KSEG1 RAM |

  Rule: The SDL diagnostic can be driven by a program

    @sdl @implemented
    Scenario: Drive a session with virtual gamepads
      Given "pinch64-desktop --cartridge --control session.json" runs
      When a client reads the loopback address and token, sends "hello" and attaches a pad
      Then the pad is assigned a port as a physical one would be
      And fields run only in "step" and "step_at"

    @sdl @implemented @nfr @edge
    Scenario Outline: Refuse a wrong client
      When a client <behavior>
      Then <result>

      Examples:
        | behavior                                  | result                                         |
        | sends a wrong token                       | its connection is closed                       |
        | sends nothing for five seconds            | its connection is closed                       |
        | asks for more than 600 fields in one step | the request fails and the session is unchanged |

    @sdl @implemented @edge
    Scenario: Another program changes the save file
      Given the SDL diagnostic owns "game.sav"
      When another program replaces that file and the game saves
      Then "game.sav" is left as it is
      And the session writes to "game.sav.conflict" and reports it

  Rule: Android is a diagnostic so far

    @android @unqualified
    Scenario: Build for Android
      When the core and the diagnostic app are built with the pinned NDK
      Then the build succeeds
      But no program has run on Android, and the core was not loaded in RetroArch for Android
