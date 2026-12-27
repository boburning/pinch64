# Sources: crates/pinch64-slint/README.md ("Start and finish a session"), crates/pinch64-player/README.md ("Local profile"),
#          docs/ARTWORK.md, crates/pinch64-host/src/library.rs, crates/pinch64-player/src/artwork.rs
@desktop @library
Feature: Find games again on Home
  As a returning player
  I want recent games, a games folder, favorites and pictures
  So that I can start a game without looking for its file

  Rule: Recent games lists what really started

    @implemented
    Scenario: A started game joins the list
      Given Home is open
      When a game shows its first picture, runs for ten seconds without one or pauses sooner
      Then it is the first entry of "Recent games"
      And the list keeps at most eight games, newest first

    @implemented @edge
    Scenario Outline: Some opens add nothing
      When <event>
      Then "Recent games" is unchanged

      Examples:
        | event                                             |
        | opening a game fails                              |
        | I cancel opening a game before its session starts |
        | I use "Open paused…" in Game setup                |
        | I use "Open buffered…" in Game setup              |
        | I open a game with an imported save               |

    @implemented
    Scenario: Two games share a file name
      Given two recent games are both called "game.z64"
      Then the list adds the folder name to tell them apart

    @implemented @edge
    Scenario: A recent game's file is missing
      Given the drive with a recent game is unplugged
      When Home checks its files
      Then the game stays in the list as not found
      And I can choose it again when the drive is back
      And "Forget" removes it from the list

    @implemented
    Scenario: A recent game moved within the games folder
      Given a recent game was renamed inside the games folder
      When Home looks for missing games
      Then the entry points to the renamed file and keeps its place

    @implemented
    Scenario: See where a recent game was left
      Given I ended two recent games after ten minutes of play each
      When Home opens in a window with room beside the list
      Then the latest game as it was when it ended shows there, as "Where you left off"
      And pointing at the other game, or moving to it, shows that one instead
      And the list stays where it is

    @implemented @nfr
    Scenario: A slow drive does not block Home
      Given one recent game is on a network drive that does not answer
      When Home opens
      Then Home and the other games can be used at once
      And the game counts as there until its check says otherwise

    @implemented @edge
    Scenario: Delete the list
      Given Pinch64 is closed
      When I delete "recent.bin" from the profile
      Then the next start has no recent games
      But saves and settings are unchanged

  Rule: A games folder is read and never changed

    @implemented
    Scenario: List the games in a folder
      Given I choose "Games folder…" and pick a folder
      Then its ".z64", ".n64", ".v64", ".zip" and ".7z" games are listed by content
      And copies of the same game are one entry
      And the files stay as they are

    @implemented
    Scenario: Drop the first games folder on Home
      Given no games folder is set
      When I drop a folder on Home
      Then it becomes the games folder and its games are listed

    @implemented @edge
    Scenario: Drop another folder on Home
      Given a games folder is set
      When I drop another folder on Home
      Then the games folder stays the same
      And Home says how to choose the other one

    @implemented @nfr @edge
    Scenario Outline: Bound the search
      Given a games folder that <shape>
      When Pinch64 checks it
      Then <result>

      Examples:
        | shape                             | result                                                        |
        | holds more than 20,000 files      | 20,000 files are checked and the panel says some are left out |
        | nests more than eight levels deep | eight levels are checked and the panel says some are left out |
        | links to another folder           | the link is not followed                                      |

    @implemented
    Scenario: Check again without reading everything
      Given a folder was checked before
      When I open the panel again
      Then files with the same size and time are not read again

    @implemented @edge
    Scenario: The folder can't be reached
      Given the games folder is on a drive that is gone
      When I open the panel
      Then the panel says so
      And the known games stay listed as not found

    @implemented
    Scenario Outline: Search by name
      Given the folder holds "Racing Demo (USA).z64" and "Puzzle 64.v64"
      When I type "<search>" in "Search games"
      Then the list shows <result>

      Examples:
        | search      | result                  |
        | demo racing | "Racing Demo (USA).z64" |
        | PUZZLE      | "Puzzle 64.v64"         |
        | 64          | "Puzzle 64.v64"         |
        | .v64        | "Puzzle 64.v64"         |
        | golf        | no games                |

    @implemented
    Scenario: Search from the keyboard
      Given the games folder panel is open
      When I press Ctrl+F
      Then the search has focus
      And Down moves to the list without opening a game
      And Escape clears the search, and pressed again leaves the panel

  Rule: Favorites and pictures follow the game's content

    @implemented
    Scenario: Mark a favorite
      Given a game is selected in the games folder
      When I choose "Add favorite"
      Then it moves to the top of the list
      And it stays a favorite after I rename or move its file

    @implemented
    Scenario: Give a game a picture
      Given a game is selected and I have a JPEG file
      When I choose "Add picture…" and pick it
      Then the picture shows beside the list when the window is wide enough
      And the profile keeps its own copy of at most 512 pixels a side
      And my file is only read

    @implemented
    Scenario: Remove a picture
      Given a game has a picture
      When I choose "Remove picture"
      Then the profile's copy is deleted
      And my original file is still there

    @implemented
    Scenario: Use another picture
      Given a game has a picture
      Then I have to remove it before I can add another one

    @implemented
    Scenario: See where a game was left
      Given I ended a game after ten minutes of play
      And I gave it no picture
      When I select it in the games folder
      Then the game as it was when it ended shows beside the list, as "Where you left off"
      And I can still choose "Add picture…", and my picture then shows instead

    @implemented @nfr @edge
    Scenario Outline: Refuse an unsuitable picture
      When I pick <file> as a picture
      Then the panel says that it can't use the picture
      And the game still has no picture

      Examples:
        | file                                            |
        | a file larger than 32 MB                        |
        | a PNG that is more than 8192 pixels wide        |
        | a picture that needs more than 256 MB of memory |
        | an unfinished JPEG                              |
        | a GIF                                           |

    @implemented @edge
    Scenario Outline: An archive with several games stands for no single game
      Given an archive with several games is selected
      Then <choice> is not available
      And its description for screen readers says why

      Examples:
        | choice         |
        | "Add favorite" |
        | "Add picture…" |

    @implemented @nfr
    Scenario: No pictures come from the network
      When I use the games folder
      Then Pinch64 downloads no pictures and includes none
