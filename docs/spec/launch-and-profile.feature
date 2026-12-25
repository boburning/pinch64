# Sources: crates/pinch64-slint/README.md ("Build from source", "Try a profile beside the application"),
#          tools/package/PLAYER.md, crates/pinch64-slint/src/main.rs, docs/IMPLEMENTATION_PLAN.md ("Optional portable mode")
@desktop @launch
Feature: Start the desktop player and choose a profile
  As a player on Windows or Linux
  I want Pinch64 to find my saves and settings every time it starts
  So that I return to the same progress without an account or a network

  Rule: One profile holds saves, cards, history and settings

    @implemented
    Scenario Outline: Start without choosing a profile
      Given the player runs on <system>
      And no portable marker is beside the application
      When I start "pinch64" without options
      Then Home opens
      And the profile in use is "<profile>"

      Examples:
        | system                       | profile                |
        | Windows                      | %LOCALAPPDATA%\Pinch64 |
        | Linux with XDG_DATA_HOME set | $XDG_DATA_HOME/Pinch64 |
        | Linux without XDG_DATA_HOME  | ~/.local/share/Pinch64 |

    @implemented
    Scenario: Start with an isolated profile
      Given a writable folder "Pinch64 test"
      When I start "pinch64 --profile 'Pinch64 test'"
      Then saves, cards, history and settings are read from and written to that folder
      And the default profile is not changed

    @implemented
    Scenario: See which profile is in use
      Given Home is open
      When I choose "Game setup…"
      Then the location of the profile is shown
      And "Open profile folder" shows it in the file manager

    @implemented @edge
    Scenario: Some settings cannot be read
      Given a settings file in the profile is damaged
      When I start the player
      Then Home opens and says that some settings could not be read
      And the damaged file is left as it is
      And the message is available to a screen reader on "Open game"

  Rule: Portable mode keeps the profile beside the application

    @unqualified
    Scenario Outline: Select the portable profile
      Given <selection>
      And no "--profile" option is given
      When I start the player
      Then the profile is the folder "Pinch64-profile" beside the application

      Examples:
        | selection                                                               |
        | the option "--portable"                                                 |
        | a file "pinch64-portable.txt" beside the application, whatever it holds |

    @unqualified
    Scenario Outline: Find the portable location for each package
      Given the package is <package>
      When I start the player with "--portable"
      Then "Pinch64-profile" is <location>

      Examples:
        | package                     | location                                               |
        | the extracted Windows ZIP   | in the folder of "pinch64.exe"                         |
        | the Linux AppImage          | in the folder of the AppImage itself, not of its mount |
        | the extracted Linux archive | at the top of the archive, beside its "bin" folder     |

    @unqualified
    Scenario: An explicit profile comes before portable mode
      Given a file "pinch64-portable.txt" is beside the application
      When I start "pinch64 --portable --profile Other"
      Then the profile in use is "Other"

    @unqualified @edge
    Scenario: The portable location is not writable
      Given the folder of the application is read-only
      When I start the player with "--portable"
      Then Home says that Pinch64 can't write to its portable profile and names the path
      And no other profile is used
      And nothing is copied from another profile

    @unqualified
    Scenario: Move the application's folder
      Given a portable profile remembers a game, a patch, a cheat file and a games folder inside the application's folder
      And it remembers one game outside that folder
      And Pinch64 is closed
      When I rename the application's folder and start the player again
      Then the content inside the folder is found at its new place
      And the game outside the folder is still found by its full path

  Rule: The command line is checked before anything opens

    @implemented @edge
    Scenario Outline: Refuse an option that needs a game
      When I start "pinch64 <option>" without a game
      Then the process exits with status 2
      And no window opens

      Examples:
        | option                  |
        | --exit-after-game       |
        | --fullscreen            |
        | --patch translation.bps |
        | --cheats cheats.txt     |

    @implemented @edge
    Scenario: No display is available
      Given the session has no usable display
      When I start the player
      Then the process exits with status 1
      And the message explains the failure

  Rule: The window returns to the way it was left

    @implemented
    Scenario: Keep the window size
      Given I resize or maximize the window
      When I close it normally and start the player with the same profile
      Then the window has the same size and maximized state, fitted to the current display

    @implemented @edge
    Scenario Outline: Close from a temporary window state
      Given the window is <state>
      When I close it
      Then the last windowed size and maximized state are kept

      Examples:
        | state         |
        | minimized     |
        | in fullscreen |

    @implemented @edge
    Scenario: Use the software interface
      Given the graphics driver cannot draw the interface
      When I start the player with "SLINT_BACKEND=winit-software"
      Then Home is drawn in software
      But a game still needs a working Vulkan driver
