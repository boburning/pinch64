# Sources: docs/PRODUCT_ROADMAP.md, docs/ENHANCEMENTS.md, docs/ARTWORK.md, docs/MULTIPLAYER.md ("Later features: dispositions"),
#          docs/IMPLEMENTATION_PLAN.md ("Release channels and updates"), docs/DECISIONS.md (D32)
# Nothing tagged @planned here is available today. The linked guides and their issues own scope, order and acceptance.
Feature: Reserve room for approved later work
  As a maintainer
  I want planned behavior written apart from what exists
  So that nobody tests, documents or promises it too early

  @planned
  Rule: Updates stay under the player's control

    Scenario: Learn about an update
      Given a qualified updater and a selected Preview or Stable channel
      When a newer build is published in that channel
      Then I can read its notes and install, skip or turn off checks
      And a failed check leaves offline play as it was

    Scenario: Install an update safely
      Given I agreed to an update
      When it is installed
      Then its signature is verified and every running game ended normally first
      And saves, cards and settings are kept
      And an interrupted update leaves a working player

    Scenario: Choose Stable
      Given a release was qualified for Stable
      Then Stable is the ordinary download and Preview is an explicit choice

  @planned
  Rule: Visual options never change the baseline by themselves

    Scenario: Render at a higher resolution
      Given a higher internal resolution was qualified for a backend
      When I turn it on
      Then the picture is sharper and the guest's behavior is the same
      And "Original" stays the default

    Scenario: Let Pinch64 choose the resolution
      Given automatic quality was qualified after the first beta
      When a game can't keep its speed because of rendering
      Then the scale changes within my limits and I can see and override it

    Scenario: Use a texture pack or a shader preset
      Given a qualified format and, for a pack, a matching game revision
      When I turn it on for one game
      Then I can turn it off again and get the original picture

    Scenario: Change a game with a widescreen or frame-rate patch
      Given a qualified recipe for the exact game revision
      When I turn it on for that game
      Then the game keeps separate progress by default
      And turning it off can need a clean restart, because it can't undo what the game already did

    Scenario: Show downloaded covers
      Given I allowed a qualified artwork source
      When a game is matched
      Then its cover is cached and shown offline
      And my own picture always comes first

  @planned
  Rule: Games together may grow

    Scenario Outline: Reopen a deferred room feature
      Given "<feature>" is deferred
      When its recorded condition is met
      Then it is designed and qualified before it is offered

      Examples:
        | feature                          |
        | Resync after a mismatch          |
        | Spectators                       |
        | Late join                        |
        | Host migration                   |
        | Sharing a confirmed replay       |

    Scenario Outline: Extend rooms later
      Given <feature> is left for a later slice
      Then it is designed and qualified before it is offered

      Examples:
        | feature                                                |
        | changing the delay during a game                       |
        | a room for more than two computers                     |
        | joining a running game after the guest's program ended |
        | a host whose address changed                           |
        | progress for a guest to keep                           |

  @planned
  Rule: Achievements and other platforms need their own evidence

    Scenario: Earn achievements
      Given achievements were qualified in a libretro frontend
      When I meet the condition of an achievement
      Then the frontend awards it

    Scenario: Play on Android
      Given a signed Android package with input, sound, saves and lifecycle qualified on real devices
      When I install it and open a game
      Then I can play, leave and return to my progress

  @implemented
  Rule: Some proposals are outside the product

    Scenario Outline: Keep a boundary
      Then Pinch64 does not offer <proposal>

      Examples:
        | proposal                                     |
        | hosting of games, firmware, mods or saves    |
        | a mandatory account, telemetry or cloud sync |
        | public matchmaking                           |
        | states shared with other emulators           |
        | silent fixes for single games                |
