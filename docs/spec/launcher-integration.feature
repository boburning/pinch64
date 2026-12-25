# Sources: crates/pinch64-slint/README.md ("Launch from another program", "ES-DE"), crates/pinch64-slint/src/app/launch.rs
@desktop @launcher
Feature: Start one game from another program
  As a player who uses a game launcher
  I want Pinch64 to play one game and then close
  So that my launcher gets control back

  Rule: The exit status says how the game went

    @implemented
    Scenario Outline: Return to the launcher
      Given a launcher started "pinch64 --exit-after-game game.z64"
      When <ending>
      Then the process exits with status <status>

      Examples:
        | ending                                       | status |
        | I choose "End game"                          | 0      |
        | I confirm "End session"                      | 0      |
        | I close the window during play               | 0      |
        | the game stopped with a problem and I end it | 3      |

    @implemented @edge
    Scenario Outline: Stay on Home to show a problem
      Given a launcher started "pinch64 --exit-after-game" with a game
      When <problem>
      Then Pinch64 stays on Home with the message
      And it exits with status 3 when I <leave>

      Examples:
        | problem                                     | leave                                     |
        | the game can't be opened                    | close the window                          |
        | the game can't be opened                    | press the bottom face button on a gamepad |
        | I cancel the choice of a game in an archive | close the window                          |
        | I copy the saves elsewhere and end          | close the window                          |
        | the player's worker fails                   | close the window                          |

    @implemented
    Scenario: Paths with spaces and other scripts
      Given a game in a folder with spaces and non-ASCII letters
      When a launcher passes its full path as one argument
      Then the game starts

    @implemented
    Scenario: A launched game is the same game
      Given I play a game from Home and from a launcher without "--profile"
      Then both use the same profile, saves and settings

  Rule: Fullscreen belongs to the launched game

    @implemented
    Scenario: Start in fullscreen
      When a launcher starts "pinch64 --exit-after-game --fullscreen game.z64"
      Then the window is in fullscreen once the session starts
      And F11, Alt+Enter or "Exit fullscreen" returns to a window

    @implemented @edge
    Scenario: The launched game doesn't open
      Given "--fullscreen" is used
      When the game can't be opened
      Then the window stays as it is, also for the next game

  Rule: ES-DE can use Pinch64

    @implemented
    Scenario: Play from ES-DE on Linux
      Given ES-DE 3.5 has the documented find rule and command for Pinch64
      When I start an N64 game there
      Then it plays in fullscreen
      And ending it returns to ES-DE

    @implemented @edge
    Scenario: ES-DE does not see a failure
      Given ES-DE runs the command in the background on Linux
      When the game can't be opened
      Then Pinch64 shows why and ES-DE waits until I leave
      But ES-DE does not see the exit status
