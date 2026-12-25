# Sources: crates/pinch64-slint/README.md ("Manage progress"), crates/pinch64-player/README.md ("Writes, copies and recovery"),
#          docs/TESTING.md ("Ordinary-save recovery journey"), crates/pinch64-host/src/storage.rs
@desktop @progress
Feature: Keep, copy and recover in-game progress
  As a player
  I want my cartridge saves and memory cards to survive mistakes and failures
  So that I never lose progress that the game had saved

  Rule: The game's own saves are kept without a menu

    @implemented
    Scenario Outline: Keep each kind of save
      Given a game that saves to <media>
      When I save in the game, wait for the write and choose "End game"
      And I open the same game with the same profile
      Then the game loads that save

      Examples:
        | media               |
        | 4 Kbit EEPROM       |
        | 16 Kbit EEPROM      |
        | 32 KiB SRAM         |
        | 96 KiB banked SRAM  |
        | 128 KiB linear SRAM |
        | 128 KiB FlashRAM    |
        | a Controller Pak    |

    @implemented @nfr
    Scenario: A write replaces the whole file or nothing
      Given a save exists in the profile
      When a new version is written and the write fails before replacement
      Then the previous save is still complete
      And the player reports the failure

    @implemented
    Scenario: Keep earlier versions
      Given a cartridge save or Controller Pak changes several times in one session of play alone
      Then the two latest replaced versions and the version from the start are kept in its ".previous" folder
      And so is the last version that the game had left alone for about ten seconds before it changed
      And so are the four latest versions from before the session, until a later session changes it

  Rule: A save problem is shown, and the game stays open

    @implemented @edge
    Scenario Outline: Report what went wrong
      Given a game is running
      When its save can't be published because <cause>
      Then a notice says to pause for recovery steps
      And "Review save problem…" names the file and gives <advice>
      And ending the game does not silently drop the progress

      Examples:
        | cause                                    | advice                                |
        | another program changed the file         | how to keep both versions             |
        | the drive is full                        | to free space on the profile drive    |
        | the folder can't be written              | to check the profile folder and drive |
        | storage couldn't confirm the replacement | to keep the drive connected           |

    @implemented
    Scenario: Retry after fixing the cause
      Given ending failed because the drive was full
      When I free space and choose "Retry save and end"
      Then the save is written and the game ends

    @implemented @edge
    Scenario: End while the cartridge is still saving
      Given the game has an unfinished write
      When I choose "End session…"
      Then the player says that ending now loses the unfinished write
      And "Cancel" keeps the game open so that saving can finish

    @implemented @edge
    Scenario: Close the window when a save can't be written
      Given the profile can't be written and the game has new progress
      When I close the window
      Then it stays open
      And the player says "Progress still needs attention. The game is open."

    @implemented @edge
    Scenario: Only the cartridge clock can't be saved
      Given the clock file can't be written and the save can
      When I end the game
      Then the game ends
      And "Check clock" had warned that clock changes may be lost

    @implemented @edge
    Scenario: The clock file has the wrong size
      Given the profile's ".rtc" file for the game has a wrong length
      When I open the game
      Then the file stays untouched and unused
      And the clock starts at local time and runs without saving

    @implemented @edge
    Scenario: A save file has the wrong size
      Given the cartridge save in the profile is shorter than the game's save hardware
      When I open the game
      Then it does not start and the file is left in place
      And Home points to "Import cartridge save…"

    @implemented @edge
    Scenario: A save is missing but its history is there
      Given a cartridge save is gone and its ".sav.previous" folder is not
      When I open the game
      Then Pinch64 does not start with a blank save in its place
      And it says how to restore a copy

  Rule: Copies and exports leave the profile alone

    @implemented
    Scenario: Copy the saves of a running game
      Given a game is paused
      When I choose "Copy saves…" and a folder
      Then a new folder "Pinch64-copy-1", or the next free number, holds the cartridge save and mounted cards
      And "complete.sha256" lists each file's SHA-256
      But states, the clock and Game Boy saves are not in the copy

    @implemented
    Scenario: End with a copy when the profile can't be written
      Given an attempt to end failed
      When I choose "Copy saves and end…" and the copy succeeds
      Then the session ends
      And reopening the game uses the profile's files, not the copy

    @implemented @edge
    Scenario: Keep both halves of a transfer
      Given I moved data between a Game Boy cartridge and the N64 cartridge
      When I choose "Copy saves and end…"
      Then the profile holds only the Game Boy half
      And restoring the copy's cartridge save keeps the transfer whole

    @implemented @edge
    Scenario: A Game Boy save can't be written
      Given a Transfer Pak cartridge's save can't be written to the profile
      Then "Copy saves and end…" is not offered

    @implemented
    Scenario Outline: Export for another emulator
      Given a game is paused with two cards inserted
      When I export its saves for <destination>
      Then the new folder has the cartridge save and <cards>

      Examples:
        | destination        | cards                                |
        | Mupen64Plus or RMG | both cards in one ".mpk" file        |
        | Project64          | a separate ".mpk" file for each card |
        | RetroArch          | everything in a single ".srm" file   |

  Rule: Imports are reviewed before anything is replaced

    @implemented
    Scenario: Import a save that the profile doesn't have
      Given the profile has no save for a game
      When I choose "Import cartridge save…", the save and then the matching game
      Then the save is created at once

    @implemented
    Scenario: Import over an existing save
      Given the profile has a save for the game
      When I import another one
      Then I review the selected copy and the stored save first
      And "Cancel" changes nothing
      And replacing keeps the displaced save in history

    @implemented @edge
    Scenario: The files change during the review
      Given the review of an import is open
      When another program changes the stored save
      Then my earlier confirmation does not replace the new version

    @implemented @edge
    Scenario: A save for a patched game
      Given I play a game with a patch
      When I import a save and choose the patch and then the original game
      Then the save goes to the patched game
      And the original's save is unchanged

    @implemented
    Scenario Outline: Bring in Controller Paks
      When I choose "Import cards…" and pick <file>
      Then its cards go to unused slots, without the empty ones of a ".mpk" or ".srm" file
      And a receipt names each card, and for a set the port that it came from

      Examples:
        | file                      |
        | a 32 KiB card             |
        | a Mupen64Plus ".mpk" file |
        | a RetroArch ".srm" file   |

    @implemented
    Scenario: Restore a previous card
      Given a card was damaged by a game
      When I choose "Restore previous card…" and a version from its history
      Then I see the original slot and both paths
      And "Restore whole card" replaces the card for every game on it

    @implemented @edge
    Scenario: The cards to import are empty
      When I pick a ".mpk" or ".srm" file whose Controller Paks hold no saves
      Then nothing is copied and the panel says so

    @implemented @edge
    Scenario: A cartridge save is chosen as a card
      When I pick a 32 KiB cartridge save of a Pinch64 profile, still under its SHA-256 name, under "Import cards…"
      Then nothing is imported
      And the panel points to "Import cartridge save…"
