# Sources: crates/pinch64-slint/README.md ("Start and finish a session"), docs/TESTING.md ("Compressed cartridge qualification"),
#          docs/ARCHITECTURE.md ("Supported cartridge boot variants"), crates/pinch64-host/src/content.rs
@desktop @content
Feature: Open a game from a file or an archive
  As a player with my own game files
  I want to open them as they are
  So that I don't have to unpack, convert or register them first

  Background:
    Given the player is on Home

  Rule: Every supported way in leads to the same game

    @implemented
    Scenario Outline: Open a cartridge image in any byte order
      Given a cartridge image "game<extension>"
      When I choose "Open game" and pick it
      Then the game starts
      And the file is not changed

      Examples:
        | extension |
        | .z64      |
        | .v64      |
        | .n64      |

    @implemented
    Scenario: The same game shares its progress across containers
      Given I saved in "game.z64" and ended the game
      When I open the same dump as "game.v64", or from a ZIP or 7z archive
      Then the game continues from the same save, because its normalized image has the same SHA-256

    @implemented
    Scenario: Open a game from the command line
      When I start "pinch64 '/path/to/game.z64'"
      Then the game is prepared while the window opens
      And play starts once the window asks for its first redraw

    @implemented @edge
    Scenario: The window never asks for a redraw
      Given I start the player with a game and its window stays minimized
      When three seconds have passed after preparation
      Then play starts in the background

    @implemented
    Scenario: Drop a file on Home
      Given Home runs on Windows, X11 or XWayland
      When I drop one local game file and the file manager allows Copy
      Then the game opens
      And the file stays where it was

    @implemented
    Scenario Outline: Open a patch with its game
      Given a BPS patch and the game it is for
      When I <open it> on Home
      Then Pinch64 asks for the game this patch is for
      And the patched game starts once I choose it

      Examples:
        | open it                          |
        | drop the patch                   |
        | choose the patch in "Open game"  |

    @implemented
    Scenario: Open a cheat file with its game
      Given a cheat file that names its cheats
      When I drop it on Home or choose it in "Open game"
      Then Pinch64 lists its cheats
      And the game starts with those I turned on once I choose it

    @implemented @edge
    Scenario: Another kind of patch
      When I open an IPS, UPS or xdelta patch
      Then Home says that only BPS patches work
      And no game starts

    @implemented @edge
    Scenario Outline: Refuse an unsuitable drop
      When I drop <drop>
      Then nothing opens
      And the files stay where they were

      Examples:
        | drop                                    |
        | two files                               |
        | a file that the file manager only moves |

    @implemented @edge
    Scenario: Native Wayland has no file drop
      Given Home runs as a native Wayland window
      Then dropping a file is not offered
      And "Open game" and the command line still open games

  Rule: Archives open without being unpacked first

    @implemented
    Scenario Outline: Read a supported archive
      Given a <format> archive that uses <method> and holds one game
      When I open it
      Then the game starts without another question

      Examples:
        | format | method  |
        | ZIP    | Store   |
        | ZIP    | Deflate |
        | 7z     | LZMA2   |
        | 7z     | LZMA    |
        | 7z     | Copy    |

    @implemented
    Scenario: Choose from an archive with several games
      Given an archive with three games
      When I open it
      Then a list asks which game to play
      And I can move with Up and Down or the D-pad
      And Enter or the bottom face button opens the selection
      And Escape or Back cancels without starting anything

    @implemented @edge
    Scenario: Tell entries with the same name apart
      Given an archive holds two different games with the same file name
      When the list opens
      Then each of them shows its header version, the first eight SHA-256 digits and its row number

    @implemented @edge
    Scenario: Very long entry names stay readable
      Given an entry name is taller than the list
      When I keep pressing Down
      Then the rest of the name scrolls into view before the selection moves on

    @implemented @edge
    Scenario Outline: Refuse an unsupported archive
      Given an archive that is <kind>
      When I open it
      Then Home explains that Pinch64 can't use it
      And no game starts

      Examples:
        | kind                                            |
        | split into volumes                              |
        | a ZIP64 file                                    |
        | protected by a password                         |
        | a RAR file                                      |
        | a 7z file whose game uses an unsupported method |
        | damaged or incomplete                           |
        | without any supported cartridge image           |

    @implemented @edge
    Scenario: The archive changes while its list is open
      Given the list of games in an archive is open
      When another program changes the archive and I choose a game
      Then Home asks me to choose the archive again

  Rule: Opening is bounded and can be cancelled

    @implemented @nfr @edge
    Scenario Outline: Refuse content beyond the loading limits
      Given <content>
      When I open it
      Then Home says "<message>"
      And the player stays usable

      Examples:
        | content                                            | message                                                                                     |
        | a cartridge image smaller than 4 KiB               | Couldn’t start this cartridge. Try a supported N64 cartridge image, ZIP or 7z file.         |
        | a cartridge image larger than 252 MiB              | Couldn’t start this cartridge. Try a supported N64 cartridge image, ZIP or 7z file.         |
        | an archive whose games unpack to more than 504 MiB | The file exceeds the loading limits. Try the original cartridge image or a smaller archive. |
        | an archive with more than 4,096 entries            | The file exceeds the loading limits. Try the original cartridge image or a smaller archive. |

    @implemented @nfr @edge
    Scenario: Opening takes too long
      Given an archive that needs more than 15 seconds to unpack
      When I open it
      Then opening stops after 15 seconds
      And Home shows the reason

    @implemented
    Scenario Outline: Cancel while a game is opening
      Given a game is opening and its session has not started
      When the player receives my <request>
      Then loading stops and Home returns
      And the game is not added to "Recent games"

      Examples:
        | request            |
        | press of Escape    |
        | choice of "Cancel" |

    @implemented @edge
    Scenario: Escape arrives after the game has started
      Given "Opening game…" was still visible when I pressed Escape
      But the session started before the player received the key
      Then Home does not return
      And the game pauses, or plays on until I press Escape again
      And the game is the first entry of "Recent games"

    @implemented @nfr
    Scenario: A failed open explains itself
      Given a file that is not a game
      When I open it
      Then Home shows the reason
      And focus returns to "Open game"
      And "Open game" carries the reason for screen readers

    @implemented @edge
    Scenario: The game is open in another window
      Given a game that saves to its cartridge is open in another window with the same profile
      When I open the game here
      Then Home says that it is open in another window
      And the other session is not disturbed

    @implemented @edge
    Scenario: Another window uses the card
      Given another window plays a different game with Card 1
      When I open a game that is set to use Card 1
      Then it does not start
      And Home says to end the other session or choose "No accessory"

    @implemented @edge
    Scenario: The game was damaged or edited
      Given a game whose start doesn't match the checksum in its header
      When I open it
      Then its own boot code stops before the game's first instruction
      And the player says that the file may be damaged or changed
      And I can end the game and open another copy
      And "Recent games" does not list it, unless it was paused before that

    @implemented @edge
    Scenario: Open a save instead of a game
      Given a ".sav", ".eep", ".sra", ".fla", ".srm" or ".mpk" file from another emulator
      When I drop it on Home or open it with Pinch64
      Then nothing starts and nothing is imported
      And Home says that it is a save and where to import it

  Rule: No console firmware is needed for a cartridge

    @implemented
    Scenario: Start a cartridge on a clean computer
      Given no BIOS, PIF or other firmware file is present
      When I open a supported cartridge image
      Then its own boot code runs and the game starts
