# Sources: AGENTS.md, CONTRIBUTING.md ("Files, privacy, costs, and license"), SECURITY.md,
#          docs/ARCHITECTURE.md ("Limits and change boundaries", "Untrusted inputs and recoverable failures"),
#          docs/TESTING.md ("Player experience measurement and release budgets"), docs/SLINT_MIGRATION.md (A16),
#          docs/IMPLEMENTATION_PLAN.md ("Beta acceptance criteria"), docs/DECISIONS.md (D23, D32)
# No numeric budget for latency, stutter, memory or start time has been accepted. These scenarios say
# what must be measured and must not be read as measured results. On installed Windows runs, three games
# slowed down and ran short of audio in demanding sections (docs/PRODUCT_ROADMAP.md, "PC beta priorities").
@nfr
Feature: Meet the qualities that every surface must keep
  As a player, maintainer or distributor
  I want speed, safety, privacy and access to be requirements
  So that new features can't trade them away unnoticed

  Rule: Performance

    @performance @target
    Scenario: Sustain full speed on a declared PC
      Given a workload and PC from the declared support scope
      When the game runs warmed up at native resolution for the qualified duration
      Then guest time advances at 1× of real time
      And hardware slowdown and uneven game cadence of the original are kept
      And unmet targets are reported, not hidden by changed guest timing

    @performance @target
    Scenario Outline: Measure what a player notices
      Given a release candidate and its recorded host, driver, settings and content
      When its budget is applied
      Then <measure> was measured with its distribution and method
      And a missing measurement leaves the claim open

      Examples:
        | measure                                                |
        | time from Open to the first usable picture and control |
        | frame intervals, missed deadlines and burst length     |
        | audio underruns and drift between sound and picture    |
        | delay from input to visible output                     |
        | peak and steady memory                                 |

    @performance @implemented
    Scenario Outline: Recover from a host stall without a runaway burst
      Given the player has fallen behind by <lag>
      When it runs again
      Then <result>

      Examples:
        | lag                                               | result                                                       |
        | up to 16 request periods, but no more than 267 ms | the next steps run without waiting until it is on time again |
        | more than that                                    | the schedule restarts at the current time without a burst    |

    @performance @implemented
    Scenario: Keep the audio queue bounded
      Given the desktop player aims for about 50 ms of queued sound
      When the game delivers more than the device takes
      Then the queue never holds more than 250 ms
      And the oldest sound is dropped first

    @performance @implemented
    Scenario: The interface doesn't stall the game
      Given a game is running
      When the window is slow to redraw
      Then the session and its sound go on, because they don't wait for a redraw

  Rule: Reliability

    @reliability @implemented
    Scenario Outline: Survive a failed write
      Given a committed save and its history
      When writing a new version fails because of <failure>
      Then the committed save and its history are complete and unchanged
      And no partial file is left behind
      And the same write succeeds after the cause is gone

      Examples:
        | failure                                     |
        | a full disk while staging the new version   |
        | a full disk while keeping the recovery copy |
        | a flush error before the replacement        |

    @reliability @unqualified
    Scenario: Survive a power loss
      When the computer loses power during a save write
      Then the save should be the previous or the new complete version
      But this depends on the storage and has not been qualified

    @reliability @implemented
    Scenario: Two windows share a profile
      Given a game is open in one window
      When another window would write the same save or card
      Then only one of them owns it and the other says so

    @reliability @implemented
    Scenario: The same game is open twice
      Given a game that has no cartridge save is open in two windows
      When both save a state in the same slot
      Then the last state stays, because state files are not locked

    @reliability @implemented
    Scenario: Close without leftovers
      When I close the player while a write is finishing
      Then it waits for the write
      And no worker or dialog stays behind

  Rule: Security

    @security @implemented
    Scenario Outline: Treat outside data as untrusted
      Given <input> that is malformed or oversized
      When Pinch64 reads it
      Then sizes are checked before memory is used
      And it is refused without a change to the running session or saved files

      Examples:
        | input               |
        | a cartridge image   |
        | an archive          |
        | a patch             |
        | a cheat file        |
        | a picture           |
        | a save or card      |
        | a message in a room |

    @security @implemented
    Scenario: Names in an archive grant no access
      Given an archive entry is called "../../outside.z64"
      When I open the archive
      Then nothing is written outside the profile

    @security @implemented
    Scenario: A state is trusted data
      Given a save state from somebody else
      Then the guide tells players not to load it, because a changed file can crash Pinch64

    @security @implemented
    Scenario: Diagnostic endpoints stay local
      When the GDB stub or the SDL control endpoint listens
      Then it accepts connections only on a loopback address

    @security @implemented
    Scenario: Report a vulnerability in private
      When someone finds a security problem
      Then the security policy leads to private reporting on GitHub
      And fixes go to the current "main" branch

  Rule: Privacy and cost

    @privacy @implemented
    Scenario: Play offline without an account
      Given the computer has no network
      When I open, play, save, reopen and recover a game
      Then every step works
      And nothing asks for an account

    @privacy @implemented
    Scenario: Send nothing by itself
      When I play alone
      Then Pinch64 sends no telemetry, report or game data

    @privacy @implemented
    Scenario: The network is used only for a game together
      Given I have not opened "Play with another player…"
      Then the player opens no network connection and announces nothing

    @privacy @implemented
    Scenario: Keep private inputs out of the repository
      When a change is proposed
      Then it holds no commercial game, firmware, personal save, credential or private diagnostic
      And public checks pass without private inputs

    @cost @implemented
    Scenario: Distribution costs nothing
      Then releases and services stay within $0 upfront and $0 recurring

  Rule: Accessibility and language

    @accessibility @implemented
    Scenario: Use the player with the keyboard only
      When I go through Home, the pause menu and its panels with the keyboard
      Then focus is always visible and I can open, pause, save, load and end a game

    @accessibility @implemented
    Scenario: Use a running game with the first gamepad only
      When I use the pause menu, its panels or the list of games in an archive with the first gamepad
      Then I can choose, go back, save, load and end the game
      But opening a game from Home needs a keyboard or a mouse

    @accessibility @implemented
    Scenario: Controls have names and results are spoken
      Given Orca is running on Linux
      When focus moves or a quick save, quick load or screenshot finishes
      Then the control or result has an accessible text
      And the text is announced once

    @accessibility @unqualified
    Scenario: Claim support for a screen reader
      Given a named screen reader on a named system
      When support for it is claimed
      Then a whole journey was tested with it and recorded

    @accessibility @implemented
    Scenario Outline: Adapt to the desktop
      Given the desktop uses <setting>
      When I use the player
      Then text stays readable and no action is cut off

      Examples:
        | setting             |
        | high contrast       |
        | a dark color scheme |
        | a larger text scale |
        | a small window      |

    @accessibility @implemented
    Scenario: Layouts hold long and right-to-left text
      Given test texts that are longer than English or run from right to left
      When the panels are shown in the normal and compact layouts
      Then no text overlaps or hides a control

    @planned
    Scenario: Use the player in another language
      Given a translation of the interface exists
      When I choose that language
      Then every panel and message uses it

  Rule: Portability and maintainability

    @portability @target
    Scenario Outline: Qualify a host before claiming it
      Given a claim that Pinch64 supports <host>
      Then the claim names the tested system, driver, build and scenario

      Examples:
        | host          |
        | Windows x64   |
        | Linux x64     |
        | Android       |
        | Apple Silicon |

    @maintainability @implemented
    Scenario: The reference machine stands alone
      When the core and reference diagnostics are built
      Then they need no compiler backend, Vulkan or user interface

    @maintainability @implemented
    Scenario: Diagnostics name the real engine
      Given the default desktop build
      When a report is prepared
      Then it names the reference CPU and the native RSP that actually ran

  Rule: Evidence

    @evidence @implemented
    Scenario Outline: A result that proves nothing is not a pass
      Given a check that ended with <result>
      Then the requirement stays open

      Examples:
        | result              |
        | no comparison       |
        | a skip              |
        | a timeout           |
        | only fallback work  |
        | an unsupported case |
