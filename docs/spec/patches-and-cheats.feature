# Sources: crates/pinch64-slint/README.md ("Play a game with a patch", "Play a game with cheats"),
#          docs/TESTING.md ("Cheat pilot", "Exact-base patches")
@desktop @modifications
Feature: Play with a patch or with cheats
  As a player
  I want translations, hacks and GameShark codes
  So that I can play a game differently without risking the original or its saves

  Rule: A patch is applied in memory to its exact base

    @implemented
    Scenario: Play a translation
      Given a BPS patch and the game it was made for
      When I choose "Open with a patch…", the patch and the game
      Then the patched game starts
      And neither file is changed

    @implemented
    Scenario: The container of the base doesn't matter
      Given the base game is a ".v64" file inside a ZIP
      When I open it with its patch
      Then the patched game starts

    @implemented @edge
    Scenario Outline: Refuse a patch that doesn't fit
      When I open a game with <patch>
      Then Home explains the problem
      And nothing starts

      Examples:
        | patch                             |
        | a patch made for another game     |
        | a patch made for another revision |
        | an incomplete BPS file            |
        | an IPS file                       |

    @implemented
    Scenario: A patched game has its own progress
      Given the original game has a save
      When I play it with a patch and save
      Then the original's save is unchanged
      And "Recent games" lists both, each with its own save and Game setup
      But numbered Controller Paks are shared between all games

  Rule: Cheats are chosen from a file and act on their own copy of the saves

    @implemented
    Scenario: Choose cheats from a file
      Given a text file with the cheats "Infinite lives" and "Jump higher with L"
      When I choose "Open with cheats…" and the file
      Then a list lets me turn each cheat on or off
      When I choose the game
      Then it starts with the cheats that are on

    @implemented
    Scenario Outline: Read both file forms
      Given a <file> that I have not used before
      Then <default> when the list opens

      Examples:
        | file                | default                        |
        | GameShark text file | its named cheats are on        |
        | RetroArch .cht file | each cheat is as the file says |

    @implemented
    Scenario Outline: Support a code type
      Given a cheat uses a code that starts with <prefix>
      When the game plays with it
      Then it acts as <effect>

      Examples:
        | prefix         | effect                                               |
        | 80 or 81       | a cached 8-bit or 16-bit store                       |
        | A0 or A1       | an uncached 8-bit or 16-bit store                    |
        | D0 to D3       | a condition for the code after it                    |
        | 50             | a repeat of the code after it                        |
        | F0 or F1       | a store made once when the game starts or restarts   |
        | 88, 89, A8, A9 | a store made only while the GameShark button is held |

    @implemented @edge
    Scenario Outline: A line can't be used
      Given a named cheat has <line>
      When the list opens
      Then the cheat stays off and the list names the line

      Examples:
        | line                                    |
        | a code of another type, such as D8      |
        | text that is not two hexadecimal fields |
        | an odd address for a 16-bit store       |
        | an address outside the console's memory |

    @implemented @edge
    Scenario: No cheat is on
      Given a cheat file with named cheats only
      When I turn all of them off
      Then "Choose the game…" is not available
      And its description for screen readers says "Turn on a cheat first."

    @implemented @edge
    Scenario: A cheat comes from RetroArch's memory search
      Given a cheat was found with RetroArch's own memory search
      Then it does not work in Pinch64

    @implemented @edge
    Scenario: A long list of cheats
      Given a cheat file names more than 50 cheats
      When the list opens
      Then it shows 50 of them, with those that are on first
      And "Search cheats" finds the others

    @implemented @edge
    Scenario: An unnamed code can't be used
      Given a cheat file has a bad line among codes without a name
      When I open a game with it
      Then nothing starts and the message names the line

    @implemented @edge
    Scenario: Cheats are for another game version
      Given a cheat file names its game version with a "cartridge" line
      When I open another version with it
      Then nothing starts
      And Home says that the cheats are for a different game or version

    @implemented
    Scenario: Cheats never change ordinary saves
      Given I have ordinary progress in a game
      When I open the game with a cheat file for the first time and save
      Then its saves and cards are in "cheats/<SHA-256>" in the profile and started as copies of the ordinary ones
      And its save states are there too, but ordinary states are not copied
      And the ordinary ones are unchanged, even with every cheat off

    @implemented
    Scenario: Change cheats during a game
      Given a game with cheats is paused
      When I turn a cheat off in "Cheats…" and resume
      Then its codes stop
      But what they already changed stays changed
      And codes that start with F0 or F1 wait for "Restart game…"

    @implemented
    Scenario: Hold the GameShark button
      Given a cheat that acts only with the GameShark button is on
      When I hold F7, or Back and the right face button
      Then the cheat acts until I let go

    @implemented
    Scenario: Open cheats from a launcher
      Given I last played the game with two of a file's cheats
      When I start "pinch64 --cheats cheats.txt game.z64"
      Then the game starts with those two cheats and without a list

    @implemented
    Scenario: Combine a patch and cheats
      When I start "pinch64 --patch hack.bps --cheats hack.txt game.z64"
      Then the codes act on the patched game
      And its saves start as a copy of the patched game's saves

    @implemented @nfr
    Scenario: Pinch64 supplies no patches or cheats
      Then Pinch64 neither finds, downloads nor recommends patches or cheats
