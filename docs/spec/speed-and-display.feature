# Sources: crates/pinch64-slint/README.md ("Controls"), crates/pinch64-player/README.md ("Fast-forward and slow motion"),
#          docs/ENHANCEMENTS.md, docs/DECISIONS.md (D32)
@desktop @presentation
Feature: Change speed, picture and capture without changing the game
  As a player
  I want to skip slow parts, study fast ones and fit the picture to my screen
  So that the game suits me while its own behavior stays the same

  Background:
    Given a game is running at normal speed

  Rule: Speed controls change host time only

    @implemented
    Scenario: Hold fast-forward
      When I hold Tab
      Then the game runs as fast as this computer allows
      And a notice shows the measured speed, such as "Fast forward 3.2×"
      And releasing Tab returns to normal speed at once without a catch-up burst

    @implemented @nfr
    Scenario: The game can't tell that time runs faster
      Given the same game, state and inputs for each video field
      When it runs once at normal speed and once in fast-forward
      Then every field, timer and save is the same in both runs

    @implemented
    Scenario Outline: Choose the speeds
      When I step through "<setting>" under "Speed and rewind…" in the pause menu
      Then it offers <choices>
      And the default is <default>
      And the choice is saved at once for every game

      Examples:
        | setting            | choices                                | default   |
        | Fast-forward limit | Unlimited, 150, 200, 300, 400 and 500% | Unlimited |
        | Slow-motion speed  | 25, 50 and 75%                         | 50%       |
        | Fast-forward sound | Muted and On                           | Muted     |

    @implemented @edge
    Scenario: A limit is not a promise
      Given the fast-forward limit is 500%
      And this computer can run the game at twice its speed
      When I fast-forward
      Then the game runs at about twice its speed

    @implemented
    Scenario: Hear the game in fast-forward
      Given "Fast-forward sound" is on
      When I fast-forward up to about five times normal speed
      Then the sound is shortened at its usual pitch
      But beyond that speed it plays in short pieces

    @implemented @edge
    Scenario: Both speeds are on
      Given slow motion is on
      When I hold fast-forward
      Then fast-forward wins

    @implemented @edge
    Scenario Outline: Leaving play ends both speeds
      Given fast-forward is on
      When <event>
      Then the game is no longer in fast-forward
      And it starts again only when I press the key again

      Examples:
        | event                      |
        | I pause                    |
        | I start frame advance      |
        | I switch to another window |

    @implemented @edge
    Scenario: Another modifier does nothing
      When I press Ctrl+Tab during play
      Then the speed does not change

  Rule: Frame advance moves one video field at a time

    @implemented
    Scenario: Step through the game
      When I press F9
      Then the game holds and its picture stays without a menu
      When I hold Right and press F9 again
      Then the game runs one N64 video field with the stick to the right and holds again
      And the header counts the fields

    @implemented
    Scenario: Stepping is quiet but real
      Given frame advance is holding the game
      When I step over a field in which the game saves
      Then there is no sound and no rumble
      But the save is written as in play

    @implemented @edge
    Scenario: A step reaches no field
      Given the game has its video off
      When I press F9
      Then the step ends at its limit
      And the notice says that it reached no field

    @implemented
    Scenario: Leave frame advance
      Given frame advance is holding the game
      When I press Escape and choose "Resume"
      Then the game plays normally

  Rule: Picture choices never change the game

    @implemented
    Scenario Outline: Choose a picture size
      When I set "Picture size" to "<size>"
      Then the window shows <picture>

      Examples:
        | size           | picture                                                                |
        | Fit            | the largest 4:3 picture that fits, or 16:9 with "Wider 3D view"         |
        | Whole multiple | the largest one whose height is a multiple of the game's lines         |
        | Stretch        | a picture that fills the window with changed proportions               |

    @implemented @edge
    Scenario: The window is too small for one whole multiple
      Given "Picture size" is "Whole multiple"
      When the window is lower than the game's lines
      Then the picture uses "Fit"

    @implemented
    Scenario: Crop unfinished edges
      Given "Crop edges" is "Off" by default
      When I choose 4%
      Then 4% is left out at every edge and the rest is enlarged in the same proportions

    @implemented
    Scenario Outline: Choose how pixels are scaled
      When I set "Picture scaling" to "<scaling>"
      Then neighboring pixels are <result>

      Examples:
        | scaling | result               |
        | Smooth  | blended              |
        | Sharp   | kept with hard edges |

    @implemented
    Scenario: Show the lines of a television
      Given "Television lines" is "Off" by default
      When I choose "Light" or "Strong"
      Then the gaps between the game's lines are darker

    @implemented @edge
    Scenario: The picture is too small for television lines
      Given "Television lines" is "Strong"
      When a line of the game has fewer than two and a half screen pixels, and not exactly two
      Then the picture has no gaps and is not darker

    @implemented @edge
    Scenario: Understand the limits of softer flashing
      Given I open the picture settings
      Then the "Soften flashing" row visibly and accessibly explains that first flashes, small flashes and alternating patterns can remain
      And it warns not to rely on the option if flashing can harm me
      When I toggle the option on or off
      Then the same explanation remains available

    @implemented
    Scenario: Soften fast flashing
      Given "Soften flashing" is "Off" by default
      And I set it to "On"
      When a large part of the picture flashes about three times a second or faster
      Then the picture is dimmed until the flashing ends
      And it brightens again within about two seconds after that, unless slower blinking follows at once

    @implemented @edge
    Scenario: Take back softer flashing while the picture is dimmed
      Given "Soften flashing" is "On" and the paused picture is dimmed
      When I set it to "Off"
      Then the picture has its own brightness again

    @implemented
    Scenario: Keep picture choices for one game
      Given I set "Picture settings" to "This game"
      When I choose "Stretch"
      Then only this game is stretched
      And choosing "Every game" returns it to the shared choices
      And choosing "This game" again brings "Stretch" back

    @implemented @edge
    Scenario: This game's picture settings can't be read
      Given the "display-….bin" file of this game is damaged
      When I open "Picture…" in the pause menu
      Then "Picture settings" says that this game's settings are damaged and offers to repair them
      And the rows below it change nothing until then

    @implemented
    Scenario: Draw a game at double resolution
      Given "Game resolution" is "Original" by default
      When I choose "Double"
      Then the open game keeps its resolution and the row says "Double when reopened"
      And the next time I open the game it is drawn with twice the pixels across, and down unless it is interlaced
      And the guest's memory and timing are the same

    @implemented @edge
    Scenario: Double resolution can't start
      Given "Game resolution" is "Double"
      When I open a game and the graphics card can't start double resolution
      Then the game opens at its original resolution and a message says so

    @implemented @nfr
    Scenario: Render at the console's resolution
      When I change size, crop, scaling, television lines or softer flashing
      Then the game still renders at the same resolution
      And its guest-visible memory, timing and screenshots are unchanged

  Rule: A wider 3D view changes what one game draws

    @implemented
    Scenario: Show more at the sides of a game's 3D scenes
      Given "Wider 3D view" is "Off" by default
      When I choose it while I play alone
      Then this game's picture is 16:9 when play goes on, with more at the sides of its 3D scenes
      And the row says that scores, menus and other flat pictures look stretched
      And other games stay as they are, and "Play with another player" never uses it
      And the next time I open this game it is on again

    @implemented @edge
    Scenario: The game's wider view setting can't be read
      Given the "wider-view-….bin" file of this game is damaged
      When I open "Picture…" in the pause menu
      Then "Wider 3D view" offers to reset it, and the game plays without a wider view

  Rule: These choices have their own pages in the pause menu

    @implemented
    Scenario Outline: Open and leave a page of choices
      Given the game is paused
      When I choose "<page>"
      Then the first choice I can change on that page has the focus
      And Escape or the gamepad's Back returns to "<page>" in the pause menu

      Examples:
        | page                  |
        | Picture…              |
        | Speed and rewind…     |
        | Starting and pausing… |

    @implemented @edge
    Scenario: A choice can't be saved
      Given I opened a page of choices
      When the player can't save a change
      Then the pause menu shows the reason at its top

    @implemented @edge
    Scenario: The game stops while a page is open
      Given I opened a page of choices
      When the game stops with an error
      Then its first page shows why

  Rule: Screenshots keep the game picture

    @implemented
    Scenario: Take a screenshot
      Given the game shows a 640×240 picture
      When I press F10
      Then "Screenshot saved" appears
      And the profile's "screenshots" folder has a 640×480 PNG named after the game and the local time
      And it shows neither the window nor a menu

    @implemented @edge
    Scenario: Two screenshots in the same second
      When I take two screenshots within one second
      Then the second gets a number
      And no file is replaced

    @implemented @edge
    Scenario Outline: A screenshot isn't possible
      Given <condition>
      When I press F10
      Then the player says "<message>"

      Examples:
        | condition                               | message                      |
        | the game has not shown a picture yet    | No picture to save yet       |
        | the screenshots folder can't be written | Couldn’t save the screenshot |

  Rule: The settings for every game need no open game

    @implemented
    Scenario: Set the player up before the first game
      Given no game is open
      When I choose "Settings…" on Home and change the picture size
      Then the choice is saved at once
      And the next game that I open uses it, unless it has its own picture settings

    @implemented @edge
    Scenario: A setting can't be saved
      Given the profile folder can't be written
      When I change a setting on Home
      Then the page says that it couldn't be saved
      And the setting keeps its value
