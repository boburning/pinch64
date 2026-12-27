# Sources: crates/pinch64-slint/README.md ("Controls"), crates/pinch64-player/README.md ("Cartridge stick range"),
#          docs/ENHANCEMENTS.md ("Speed, input and progress")
@desktop @input
Feature: Play and navigate with a keyboard or gamepads
  As a player
  I want sensible default controls that I can change
  So that I can play with the devices and abilities I have

  Background:
    Given a game is running

  Rule: Defaults work without setup

    @implemented
    Scenario Outline: Play with the keyboard on controller 1
      When I press "<key>"
      Then the game sees <input>

      Examples:
        | key        | input            |
        | Arrow keys | the analog stick |
        | X          | A                |
        | C          | B                |
        | Z          | Z                |
        | Enter      | Start            |

    @implemented
    Scenario: Learn the first keys
      Given "Recent games" is empty and no gamepad is connected
      When a game shows its picture
      Then a short notice names the keys for Start and A and how to open the menu
      And no later game shows it

    @implemented
    Scenario Outline: Use a hotkey
      When I press "<key>" during play
      Then the player performs "<action>"

      Examples:
        | key       | action                               |
        | Escape    | pause and open the pause menu        |
        | F1        | quick load from the current slot     |
        | F2        | quick save to the current slot       |
        | F3        | go to the next state slot            |
        | F7        | hold the GameShark button while held |
        | F8        | slow motion while held               |
        | Shift+F8  | slow motion on or off                |
        | F9        | frame advance                        |
        | F10       | save a screenshot                    |
        | F11       | fullscreen on or off                 |
        | Alt+Enter | fullscreen on or off                 |
        | Tab       | fast-forward while held              |
        | Shift+Tab | fast-forward on or off               |

    @implemented
    Scenario Outline: Use a shortcut on the first gamepad
      Given I hold Back
      When I press the <button>
      Then the player performs "<action>"
      And the press does not reach the game
      And releasing Back does not pause

      Examples:
        | button            | action           |
        | right trigger     | fast-forward     |
        | left trigger      | slow motion      |
        | right bumper      | quick save       |
        | left bumper       | quick load       |
        | left face button  | next state slot  |
        | top face button   | screenshot       |
        | right face button | GameShark button |
        | D-pad up          | previous game    |

    @implemented
    Scenario: Back alone pauses
      When I press and release Back on controller 1 without another button
      Then the game pauses

    @implemented @edge
    Scenario: A held game button is not taken by a shortcut
      Given I hold the left trigger as Z
      When I press and release Back
      Then the game pauses
      And no slow motion starts

  Rule: Controls can be changed and saved

    @implemented
    Scenario: Swap two keys
      Given A is on X and B is on C
      When I open "Keyboard…" and choose C for A
      Then A is on C and B is on X
      And the change is saved at once

    @implemented @edge
    Scenario: A hotkey can't take a menu key
      Given fast-forward is on Tab and quick save is on F2
      When I choose F2 for fast-forward
      Then the keys are not swapped, because a hotkey can only be F1 to F12
      And the panel says to change the hotkey first

    @implemented @edge
    Scenario Outline: Some keys stay fixed
      When I try to assign "<key>" to a game control
      Then it is not assigned

      Examples:
        | key       |
        | Escape    |
        | Alt+Enter |
        | F9        |

    @implemented
    Scenario Outline: Play with one hand
      When I choose "<layout>"
      Then the stick is on <stick>, A on Space and Start on <start>
      And I can still change each key

      Examples:
        | layout          | stick   | start |
        | Left-hand keys  | W A S D | R     |
        | Right-hand keys | I J K L | Enter |

    @implemented
    Scenario: Toggle a button instead of holding it
      Given I set Z as a toggle button on controller 1
      When I press and release Z
      Then the game sees Z held
      And the next press lets go of it
      And pausing or leaving the game picture lets go of every toggle

    @implemented
    Scenario: Hold a button instead of tapping it
      Given I set A as a button that repeats on controller 1
      When I hold A
      Then the game sees A pressed again and again
      And it sees the first press at once
      And letting go of A ends it

    @implemented @edge
    Scenario: A button that repeats while playing with another player
      Given I set A as a button that repeats on controller 1
      When I hold A in a game with another player
      Then the game sees A held

    @implemented
    Scenario: Restore the defaults
      Given I changed game keys, speed keys and hotkeys
      When I choose "Reset all keys"
      Then all of them have their defaults again

    @implemented @edge
    Scenario: A setting can't be saved
      Given the profile folder is not writable
      When I change a key
      Then the panel says that it couldn't save
      And my controls are unchanged

  Rule: Each gamepad belongs to a port

    @implemented
    Scenario: Move a gamepad to another player
      Given one gamepad is connected and the game is paused
      When I tilt its left stick, select it and move it to controller 2
      Then it plays controller 2
      And the keyboard stays on controller 1
      And each Pak stays in its original port

    @implemented
    Scenario: Move a gamepad before the first game
      Given Home is open and my gamepad is on controller 2
      When I select it in "Gamepads…" and move it to controller 1, or swap it with the one there
      Then the next game starts with it on controller 1

    @implemented
    Scenario: Connect a controller whose buttons are unknown
      Given I connected a controller that Pinch64 has no button layout for
      When I open "Gamepads…"
      Then it names the controller and says why it can't be used
      And it suggests another position of the controller's mode switch

    @implemented
    Scenario: Set up a controller whose buttons are unknown
      Given such a controller is connected and Home is open
      When I choose to set it up in "Gamepads…"
      Then Pinch64 asks for one N64 control after another
      And I can skip a control that the controller doesn't have
      And an input that another control already uses is refused with its name
      And the controller works after the last control and whenever I connect it again

    @implemented
    Scenario: Leave the setup of a controller
      Given I am setting up a controller
      When I cancel or disconnect the controller
      Then its buttons are as they were before

    @implemented
    Scenario: Change the controls before the first game
      Given Home is open
      When I change a connected gamepad's buttons in "Gamepads…" or a key in "Controls…"
      Then the next game uses the change without opening the pause menu

    @implemented
    Scenario: Swap two gamepads
      Given gamepads are connected on controllers 1 and 2 and the game is paused
      When I select gamepad 1 and choose to swap it with gamepad 2
      Then each plays the other's controller
      And button settings and Paks stay with their ports

    @implemented
    Scenario: Keep the order of two gamepads
      Given I swapped two different gamepads
      When Pinch64 starts again, or I connect both again on Home
      Then they are in the order I gave them
      And one of them connected alone plays controller 1
      And if the first one is disconnected on Home, the other one plays controller 1 until it returns

    @implemented @edge
    Scenario: A game keeps its gamepads where they are
      Given a gamepad that comes first is not connected
      When I connect it during a game
      Then the gamepads that were there keep their controllers

    @implemented
    Scenario: Change a gamepad's buttons
      Given the game is paused
      When I choose an input for an N64 button that another button already uses
      Then the two bindings swap for that controller only

    @implemented
    Scenario: Change a Back shortcut
      Given the game is paused
      When I give quick save the button of quick load under "Controller 1 controls"
      Then the two shortcuts swap

    @implemented
    Scenario: Correct a drifting stick
      Given the left stick rests off center
      When I release it and capture its center
      Then the game sees a resting stick
      And the correction lasts until the gamepad disconnects, its mapping changes or the game ends

    @implemented
    Scenario: Reach full tilt with a worn stick
      Given the stick does not reach full tilt
      When I measure its travel around the outside edge
      Then full physical travel gives full tilt in the game

    @implemented
    Scenario Outline: Scale the stick to the N64 range
      Given the default dead zone and full tilt
      When the stick reports <host>
      Then the game sees <guest>

      Examples:
        | host                       | guest                 |
        | a radius of 12 or less     | a resting stick       |
        | full travel along one axis | a radius of 85        |
        | full diagonal travel       | about 60 on each axis |

  Rule: A lost gamepad does not cost the game

    @implemented
    Scenario: Pause when the only player's gamepad disconnects
      Given "Pause on disconnect" is on
      And the other three ports are empty in the game
      When the gamepad on port 1 disconnects
      Then the game pauses and says that the gamepad is disconnected

    @implemented
    Scenario: Reconnect without the keyboard
      Given gamepad 1 is disconnected and the prompt is shown
      When I hold Back and press the bottom face button on the returning gamepad
      Then it plays controller 1 again

    @implemented @edge
    Scenario: A lost gamepad releases its input
      Given a toggle button is held for controller 2
      When the gamepad of controller 2 disconnects
      Then the game sees no held buttons on controller 2

  Rule: Input goes either to the game or to a menu

    @implemented @edge
    Scenario: A menu press does not leak into the game
      Given the pause menu is open
      When I choose "Resume" with the bottom face button
      Then the game does not see that press until I release and press it again

    @implemented @edge
    Scenario: The game loses keyboard focus
      Given I hold an arrow key
      When I switch to another window
      Then the game sees the stick at rest
      And fast-forward and slow motion end
