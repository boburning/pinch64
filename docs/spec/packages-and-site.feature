# Sources: tools/package/README.md, tools/package/PLAYER.md, tools/site/README.md, docs/DEVELOPMENT.md ("Preview releases"),
#          docs/TESTING.md ("Compatibility evidence levels")
@delivery
Feature: Deliver packages and compatibility answers that can be checked
  As a player who downloads Pinch64, or a person who rebuilds it
  I want clear downloads, honest results and matching source
  So that I can trust what I run and know what to expect

  Rule: A package is complete and reproducible

    @package @implemented
    Scenario Outline: Choose a download
      Given a published preview on GitHub Releases
      When I look for the player for <target>
      Then I find <package>

      Examples:
        | target    | package                                                        |
        | Windows   | a ZIP that runs after "Extract All" without an installer       |
        | Linux     | an AppImage, and a tar archive for systems without FUSE mounts |
        | RetroArch | a core ZIP for Windows and one for Linux                       |

    @package @implemented
    Scenario: Check a download
      Given I downloaded a file and "SHA256SUMS" from the same release
      When I compare the SHA-256
      Then it matches the listed value

    @package @implemented
    Scenario: Know what is inside
      When I extract a player package
      Then "MANIFEST.json" names the commit, toolchain, features and each file's SHA-256
      And the licenses, third-party notices and a bill of materials are included

    @package @implemented @nfr
    Scenario: Build the same bytes again
      Given the released source archive and the same toolchain and host
      When the package is rebuilt offline under another path
      Then the player archive is identical

    @package @implemented
    Scenario: A package passes its own start check
      When the Linux package is checked on a private display
      Then the installed player starts from another folder, shows a public test guest's picture and writes its save
      And it closes normally and the save is still there

    @package @implemented
    Scenario: The Windows package check is smaller
      When the Windows package is checked
      Then the player starts Home from another folder and closes normally
      But that check shows no guest picture and writes no save

    @package @implemented @edge
    Scenario: Previews are unsigned
      Given Windows blocks the unsigned preview
      Then the guide tells me to leave the protection in place

    @package @implemented @edge
    Scenario: The release run finds a mismatch
      Given an input that doesn't match the release's commit, source or digest
      When the release is assembled
      Then assembly fails and nothing is published

  Rule: The site shows evidence with its limits

    @site @implemented
    Scenario Outline: Answer whether a game works
      Given the reviewed evidence for an edition and platform is <evidence>
      When I look the game up
      Then its answer is "<answer>"

      Examples:
        | evidence                                                                       | answer                  |
        | a full session on default settings at full speed with sound, saved and resumed | Playable                |
        | the same, but only with a changed setting                                      | Playable with a setting |
        | a completed game with no Playable result                                       | Played to the end       |
        | an unattended survey that booted                                               | Early test only         |
        | a confirmed failure                                                            | Known problem           |

    @site @implemented @edge
    Scenario: Filters must match one tested setup
      Given only the PAL edition was tested in the libretro core
      When I filter the title for NTSC and libretro
      Then there is no match

    @site @implemented
    Scenario: Contradicting results stay visible
      Given a game passed once and failed in a later test
      Then its history keeps both, with their dates and builds

    @site @implemented @edge
    Scenario: A release alone is no approval
      Given a published preview whose files have no approval label
      Then the site does not offer them as downloads

    @site @implemented @edge
    Scenario: No package is approved for a platform
      Given a release has no approved package for my platform
      Then the site says so
      And it does not offer another release's file in its place

    @site @target @nfr
    Scenario Outline: Read the site anywhere
      Given I use the site <way>
      Then results, links and downloads can still be read and used

      Examples:
        | way                      |
        | with the keyboard only   |
        | without JavaScript       |
        | on a 320 px wide screen  |
        | with a dark color scheme |
