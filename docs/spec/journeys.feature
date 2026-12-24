# Sources: docs/PRODUCT_ROADMAP.md ("PC beta priorities"), docs/SLINT_MIGRATION.md (A04 to A18),
#          docs/IMPLEMENTATION_PLAN.md ("Beta acceptance criteria"), crates/pinch64-slint/README.md
# Unless a scenario is tagged otherwise, its steps are implemented. Passing it from an installed package on a named host is
# separate evidence, which the TESTING.md host scope and the release record own.
@journey
Feature: Complete the journeys that players came for
  As a player
  I want whole tasks to work from start to finish
  So that single features add up to a product I can rely on

  @desktop @implemented
  Scenario: First game on a new computer
    Given I extracted the package into a new folder and have no account and no network
    When I start Pinch64 with a new profile and choose "Open game"
    And I pick a ZIP with one game
    Then it plays with keyboard, sound and picture without a question about hardware
    When I save in the game, wait for the write and choose "End game"
    Then Home lists the game under "Recent games"

  @desktop @implemented
  Scenario: Come back the next day
    Given I saved in a game yesterday and closed Pinch64
    When I start it with the same profile and choose the game under "Recent games"
    Then the game offers yesterday's save
    When I earn new progress, save, end and open the game again
    Then the new progress is there

  @desktop @implemented
  Scenario: Pick up exactly where I stopped
    Given I closed the window in the middle of a level, more than a minute into the game
    When I open the game, pause and choose "Continue where you left off"
    Then I am in the same place in the level

  @desktop @implemented
  Scenario: Four players on one computer
    Given four gamepads are connected
    When I open a game for four players and tilt each stick to identify it
    Then I can give each gamepad its own controller
    And each player's buttons, dead zone, Pak and rumble belong to that controller

  @desktop @implemented
  Scenario: Move progress from another emulator and back
    Given I have a ".srm" save from RetroArch
    When I import it for the matching game, play on and save
    And I choose "Export for RetroArch…" in "Game progress…"
    Then the new folder has a ".srm" with my new progress
    And my original file is unchanged

  @desktop @implemented
  Scenario: Recover from a full disk without leaving the application
    Given the profile's drive fills up while I play
    When the game saves
    Then I am told to pause, and the game stays open
    When I choose "Copy saves…" on another drive, free space and choose "Retry save and end"
    Then the game ends with its progress in the profile
    And I moved or renamed no profile file by hand

  @desktop @implemented
  Scenario: Restore a card that a game formatted
    Given a game formatted Card 1, which held saves of three games
    When I end it and choose "Restore previous card…" with the version from before
    Then all three games find their notes again

  @desktop @implemented
  Scenario: Play a translated game beside the original
    Given I play the original and have progress in it
    When I open it with a translation patch and save there
    Then "Recent games" starts either one with its own save

  # Rooms were not yet tried on two computers. See rooms.feature.
  @desktop @rooms @unqualified
  Scenario: An evening with a friend on the same network
    Given both of us installed the same download and have the same game
    When I host, my friend finds me, and we compare the code
    Then we play, pause and resume together
    When the connection drops for ten seconds and comes back
    Then the game goes on where it stopped
    When we end and I host the same game next week
    Then it starts from our last game together
    And our own saves never changed

  @desktop @launcher @implemented
  Scenario: Play from the sofa with a gamepad only
    Given a launcher starts Pinch64 with "--exit-after-game --fullscreen"
    When I play, press Back, use the D-pad to choose "End game" and press the bottom face button
    Then I am in the launcher again without touching a keyboard

  @desktop @implemented
  Scenario: Try a new version safely
    Given I keep the old player and copied my whole profile
    When I start the new version with "--profile" on the copy
    Then my cartridge saves and cards are there
    And a state from another emulation core is refused without harming them
    And the original profile is unchanged

  @desktop @implemented
  Scenario: Report a crash without giving away private data
    Given a game stopped with a problem
    When I open "Diagnostics…", read the report and save it
    Then I can attach a file that names no game, path or save

  @libretro @implemented
  Scenario: Save, close and return in RetroArch
    Given Pinch64 is installed as a core and save protection is enabled
    When I play, save in the game, close the content and open it by the same path
    Then the game finds the save
    And an older state can't replace it

  @headless @implemented
  Scenario: Turn a bug report into a repeatable check
    Given a developer has an image and an input script that show a wrong result
    When they run it headless twice, record a movie and break at the suspect address in GDB
    Then the two runs match each other
    And the first difference from an independent expectation can be named
