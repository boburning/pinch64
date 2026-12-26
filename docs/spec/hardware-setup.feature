# Sources: crates/pinch64-slint/README.md ("Choose the hardware", "Change a Pak during play"),
#          crates/pinch64-player/README.md ("Resolving settings"), docs/HARDWARE_RESEARCH.md,
#          docs/ARCHITECTURE.md ("Automatic hardware configuration")
@desktop @hardware
Feature: Choose the console memory, controllers and accessories
  As a player
  I want the right hardware without setup, and control when I need it
  So that games find the memory, controllers and Paks they expect

  Rule: Auto works offline and is explained

    @implemented
    Scenario: Open a game with automatic hardware
      Given the built-in setup is in use
      When I open a game
      Then the console has 8 MiB of memory
      And the keyboard and assigned gamepads are connected
      And a known recommendation for this exact game and port is inserted

    @implemented
    Scenario Outline: Open a game that has no exact recommendation
      Given <game>
      When I open it with accessories on Auto
      Then controller 1 has <accessory>
      And every other port has no accessory

      Examples:
        | game                                                             | accessory             |
        | a game with no save on its cartridge                             | the game's own card   |
        | a game known to keep its progress on a Controller Pak            | the game's own card   |
        | a game that saves on its cartridge and is known to use rumble    | a Rumble Pak          |
        | any other game that saves on its cartridge                       | no accessory          |

    @implemented @edge
    Scenario: Homebrew declares the Expansion Pak unused
      Given a homebrew header says that the game does not use the Expansion Pak
      When I open it with memory on Auto
      Then the console has 4 MiB of memory

    @implemented @edge
    Scenario: A game needs the Expansion Pak that I turned off
      Given "Console memory" is "Standard (4 MB)"
      And the game requires the Expansion Pak
      When I open it
      Then the player says to end the game and choose Auto in Game setup

    @implemented @edge
    Scenario: A patched game goes by its header
      Given the original game has a recommendation for its exact file only
      When I open it with a patch and accessories on Auto
      Then that recommendation does not apply
      And controller 1 has what its save and header ID call for

  Rule: The closest choice wins

    @implemented
    Scenario Outline: Resolve a port choice
      Given the profile default for port 2 is <default>
      And this game's saved choice is <game>
      And the choice on Home in this window is <window>
      When I open the game
      Then port 2 has <result>

      Examples:
        | default        | game       | window       | result         |
        | Controller Pak | none       | none         | Controller Pak |
        | Controller Pak | Rumble Pak | none         | Rumble Pak     |
        | Controller Pak | Rumble Pak | No accessory | No accessory   |

    @implemented
    Scenario: Keep the window's choices for next time
      Given I changed memory and ports in "Game setup…" on Home
      When I choose "Save as defaults"
      Then later starts of this profile use them, including games from the command line

    @implemented
    Scenario: Save a choice for one game
      Given a game is paused
      When I change its next-launch choices in "Game setup…"
      Then the running game stays as it is
      And the choices apply after I end and reopen it

    @implemented
    Scenario: Give up the window's port choices
      Given Home choices override the saved ones
      When I choose "Clear port overrides"
      Then the game's choices and then the profile's apply again
      And memory and "Pause on disconnect" stay as set

    @implemented
    Scenario: Return to the built-in setup
      When I choose "Use built-in setup"
      Then memory, connections and accessories are on Auto and "Pause on disconnect" is off
      And this lasts for the window unless I save it as defaults

    @implemented @edge
    Scenario: Memory can't change in a running game
      Given a game runs with 8 MiB
      When I restart the game
      Then it still has 8 MiB
      When I end it, choose "Standard (4 MB)" on Home and open it again
      Then it has 4 MiB

    @implemented @edge
    Scenario: Two ports ask for the same card
      Given controllers 1 and 2 are both set to Card 1
      When I open the game
      Then it does not start
      And the player says to choose "No accessory" on one port

    @implemented @edge
    Scenario: A game's own card is missing
      Given a game uses "This game’s card" on controller 1 and that card's file is gone
      When I open the game
      Then it does not start with a blank card
      And Home points to "Restore previous card…" or "No accessory"

  Rule: Look before the game runs

    @implemented
    Scenario: Open a game paused
      When I choose "Open paused…" and pick a game
      Then its hardware can be inspected before any guest code runs

    @implemented
    Scenario: Open homebrew with buffered EEPROM
      Given homebrew that declares 4 or 16 Kbit EEPROM
      When I open it with "Open buffered…"
      Then it starts paused and skips the EEPROM programming delay for this session
      And it uses the same save file

    @implemented @edge
    Scenario: Buffered EEPROM on another game
      Given a game that declares no EEPROM
      When I open it with "Open buffered…"
      Then the player refuses and says how to open it normally

  Rule: Paks change during play as on a console

    @implemented
    Scenario: Swap a Pak
      Given a game runs with a Rumble Pak in controller 1
      When I pause, open "Paks…" and remove it
      And I resume so the game sees the empty slot, and pause again
      And I insert Card 1
      Then the game finds Card 1 after I resume
      And the swap lasts for this session only

    @implemented
    Scenario: Look at a card
      Given a Controller Pak is inserted and the game is paused
      When I open "Paks…"
      Then I see its free blocks and free note slots
      And "Next note" steps through each note's game code and size

    @implemented @edge
    Scenario: One card can't be in two controllers
      Given Card 1 is in controller 1
      Then Card 1 can't be inserted in controller 2

    @implemented @edge
    Scenario: The game is using the controller
      Given the controller is busy when I ask to change its Pak
      When I choose "Resume until idle"
      Then the game runs briefly and pauses by itself
      And I can ask for the change again

    @implemented @edge
    Scenario: A game could format or overwrite a card
      Given the player can't verify a card that the game may write to
      When I try to resume
      Then "Review card warning…" explains the risk
      And I can choose "Stay paused", copy the saves or remove the card first
      And the game resumes only when I accept the risk

  Rule: A Transfer Pak holds a Game Boy cartridge

    @implemented
    Scenario Outline: Insert a Game Boy cartridge
      When I choose "Transfer Pak with a Game Boy cartridge…" on Home and pick <file>
      Then the next game finds that cartridge in the Transfer Pak
      And its save is kept as "gameboy/<ROM SHA-256>.sav" in the profile

      Examples:
        | file                                |
        | a ".gb" ROM                         |
        | a ".gbc" ROM                        |
        | a ZIP with exactly one Game Boy ROM |

    @implemented @edge
    Scenario: A ZIP holds several Game Boy ROMs
      Given I chose a ZIP with two Game Boy ROMs
      When I start the game
      Then the player reports it and asks for one extracted ROM

    @implemented
    Scenario: A Transfer Pak is a choice for this window
      Given a Transfer Pak is chosen for controller 1
      When I choose "Save as defaults"
      Then the saved default keeps the port's earlier accessory
      And the Transfer Pak stays inserted until a started game ends
