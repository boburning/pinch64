# Sources: crates/pinch64-slint/README.md ("Report a problem"), crates/pinch64-player/README.md ("Reading a desktop report"),
#          tools/package/PLAYER.md, docs/ARCHITECTURE.md ("Untrusted inputs and recoverable failures")
@desktop @diagnostics
Feature: Understand and report a problem
  As a player with a problem
  I want a clear message and a report that I can check first
  So that I can fix it or get help without sharing private data

  Rule: The report holds only what I reviewed

    @implemented @nfr
    Scenario: Save a diagnostics report
      Given I choose "Diagnostics…" on Home or in the pause menu
      When I read the report and choose "Save report…" with a new name that ends in ".json"
      Then the file holds exactly the bytes that I reviewed
      And it is not sent anywhere

    @implemented @nfr
    Scenario Outline: Leave private data out
      When a report is prepared
      Then it does not contain <data>

      Examples:
        | data                  |
        | names of games        |
        | local file paths      |
        | save contents         |
        | graphics driver names |

    @implemented @edge
    Scenario Outline: Protect other files
      When I save the report as <name>
      Then nothing is written and the panel says why

      Examples:
        | name                                |
        | a file that already exists          |
        | a name that does not end in ".json" |

  Rule: A failure leaves the player usable

    @implemented @edge
    Scenario: No audio device
      Given the computer has no working playback device
      When I play a game
      Then "No sound. Check your system’s playback device." is shown and the game goes on
      And the player keeps trying to open a device

    @implemented @edge
    Scenario Outline: Graphics can't start
      Given <cause>
      When I open a game
      Then Home stays usable and says to <advice>

      Examples:
        | cause                                                  | advice                                                                |
        | no graphics driver with Vulkan is found                | install or update the driver for the graphics card                    |
        | the graphics card doesn't meet the renderer's needs    | update the driver and check that the graphics card supports Vulkan    |

    @implemented @edge
    Scenario: The graphics card isn't in use
      Given the only Vulkan driver that works draws with the processor
      When a game runs slowly
      Then a short notice says why and to install or update the graphics card's driver
      And it shows once until Pinch64 is opened again

    @implemented @edge
    Scenario: The game stops
      Given the game does something that Pinch64 can't run
      Then the last picture stays and "Game stopped" is shown
      And I can end the game, or copy its completed saves first
      But it can't be restarted without ending it

    @implemented @edge
    Scenario: The desktop has no working file chooser
      Given the Linux session has no working desktop portal
      When I choose "Open game" and no chooser opens
      Then the player stays usable
      And I can still open a game from the command line
