# Sources: crates/pinch64-slint/README.md ("Manage progress"), crates/pinch64-player/README.md ("Writes, copies and recovery"),
#          crates/pinch64-player/src/states.rs, docs/DECISIONS.md (D31)
@desktop @states
Feature: Save and load the exact point of a game
  As a player
  I want to return to any moment
  So that I can stop anywhere, without states ever replacing newer progress

  Background:
    Given a game is running

  Rule: Five slots per game

    @implemented
    Scenario: Quick save and quick load
      Given the current slot is 1
      When I press F2
      Then "State saved in slot 1" shows and the game keeps running
      When I play on and press F1
      Then the game continues from the saved point

    @implemented
    Scenario: Replace a state from the menu
      Given the current slot has a state
      When I choose "Replace state…" in "Game progress…"
      Then the player asks before it replaces that state
      But F2 replaces it without asking

    @implemented
    Scenario: States outlast the session
      Given I saved a state in slot 3
      When I end the game, close Pinch64 and open the game again
      Then the current slot is 3, the one saved last
      And I can load it

    @implemented
    Scenario: Go through the slots
      Given the current slot is 5
      When I press F3
      Then the current slot is 1

    @implemented
    Scenario: See what a slot has
      Given I saved states in slots 1 and 2
      When I open "Game progress…" and go through the slots
      Then each shows a picture of the game when its state was saved
      And the question before replacing a state shows that state's picture

    @implemented @edge
    Scenario: A state without a picture
      Given a state's picture is missing, damaged or of another state
      When I go to its slot in "Game progress…"
      Then the page says "No picture"
      And I can load the state

    @implemented @edge
    Scenario: Load an empty slot
      Given slot 2 is empty and current
      When I press F1
      Then the player says that slot 2 has no state
      And the game is unchanged

    @implemented @edge
    Scenario: A state can't be written
      Given the profile's "states" folder can't be written
      When I save a state
      Then the player says that it lasts until I end the game
      And I can load it until then

  Rule: A load never undoes newer progress or changes hardware

    @implemented @edge
    Scenario Outline: Refuse a state that doesn't fit
      Given a state was saved
      And since then <change>
      When I load the state
      Then it is refused with the reason
      And the game, its saves and the state stay as they are

      Examples:
        | change                                               |
        | the game saved to its cartridge                      |
        | the game saved to a Controller Pak                   |
        | another card or Pak is in a controller               |
        | the console memory is different                      |
        | the game was opened without the buffered mode it had |
        | Pinch64 was updated and has another emulation core   |
        | the state file was damaged                           |

    @implemented @edge
    Scenario Outline: Take the Pak out to go back to a point without one
      Given I saved a state and ended the game with no Pak in controller 1
      And controller 1 has a <pak> now
      When I choose <way>
      Then the player says to remove the Pak from controller 1
      And <way> works once I have removed it

      Examples:
        | pak            | way                         |
        | Rumble Pak     | "Load state"                |
        | Controller Pak | "Continue where you left off" |

    @implemented @edge
    Scenario: A refused quick load stays paused
      Given a quick load during play is refused
      Then "Game progress…" shows the reason
      And a screen reader hears it on "Back to pause menu"

    @implemented
    Scenario: Take back a load
      Given I loaded a state by mistake
      When I choose "Undo load state"
      Then the game is where it was just before the load
      And "Redo load state" takes that back

    @implemented @edge
    Scenario Outline: Undo is not available forever
      Given I loaded a state
      When <event>
      Then that load can't be undone

      Examples:
        | event                       |
        | I load another state        |
        | I restart the game          |
        | I end the game              |
        | the game saves its progress |

  Rule: Switch games

    @implemented
    Scenario: Switch to another recent game and back
      Given I played two games for more than a minute each
      When I choose "Switch games…" in the pause menu and then the other game
      Then the open game ends as "End game" does
      And the other game plays on from where I left it
      And I can switch back the same way

    @implemented
    Scenario: Go straight to the previous game with a gamepad
      Given I played two games for more than a minute each
      When I hold Back and press up on the D-pad during play
      Then it is as if I had chosen the first game in "Switch games…" whose file is there

    @implemented @edge
    Scenario: The shortcut leaves the choice to me
      Given the open game has played for less than a minute
      When I hold Back and press up on the D-pad during play
      Then the game pauses on "Switch games…", which says that I can't continue it later

    @implemented @edge
    Scenario: The open game can't end
      Given the open game's progress can't be written
      When I choose another game in "Switch games…"
      Then the open game stays open and the pause menu says why

    @implemented @edge
    Scenario: The open game's point can't be kept
      Given the profile's "states" folder can't be written
      And the open game has played for more than a minute
      When I choose another game in "Switch games…"
      Then the open game stays open and asks whether to end without keeping your place
      And "Cancel" returns to the pause menu
      And "End game anyway" opens the other game

  Rule: Continue where you left off

    @implemented
    Scenario: Return to the last ending
      Given I ended this game after ten minutes of play
      When I open it again
      Then a notice says that there is a point to go back to
      And "Continue where you left off" in the pause menu plays on from there

    @implemented @edge
    Scenario Outline: Some endings keep no new point
      When the game ends <way>
      Then the earlier point, if any, is kept instead

      Examples:
        | way                                 |
        | in its first minute                 |
        | because it stopped by itself        |
        | during a save                       |
        | with saves that couldn't be written |

    @implemented
    Scenario: Points are kept for the last eight games
      Given I ended nine different games without cheat files
      When I open another game
      Then the points of the last eight are kept

    @implemented @edge
    Scenario: The point can't be kept
      Given the profile's "states" folder can't be written
      When I choose "End game" after ten minutes of play
      Then the game stays open and asks whether to end without keeping your place
      And "Cancel" returns to the pause menu
      And "End game anyway" ends it, and the earlier point is kept

    @implemented @edge
    Scenario: The point can't be kept as the window closes
      Given the profile's "states" folder can't be written
      When I close the window after ten minutes of play
      Then the window stays and asks whether to close without keeping your place
      And "Cancel" returns to the pause menu
      And "Close anyway" closes Pinch64, and the earlier point is kept

  Rule: Quick keys don't act at the wrong time

    @implemented @edge
    Scenario Outline: Quick keys wait for ordinary play
      Given <mode>
      When I press F2
      Then the player shows "Couldn’t save a state now"

      Examples:
        | mode                                  |
        | frame advance is holding the game     |
        | the game runs only until a Pak change |
