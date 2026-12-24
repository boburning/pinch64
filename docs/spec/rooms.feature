# Sources: crates/pinch64-slint/README.md ("Play with another player"), docs/MULTIPLAYER.md,
#          crates/pinch64-player/README.md ("Rooms")
# Evidence scope: tried on Linux x86-64 only, with both players on one computer. Not yet tried on two computers,
# between two homes, on Windows or macOS, or at full speed with audible sound (docs/TESTING.md, "Network rooms").
@desktop @rooms
Feature: Play together from two computers
  As up to four players at two computers
  We want to play one game over our network
  So that we can play local multiplayer games apart, without an account or a server

  Background:
    Given two computers have the same Pinch64 download and the same game file
    And one is the host and the other is the guest

  Rule: The host decides who comes in

    @unqualified
    Scenario: Find a game nearby
      Given the host chose "Host a game…" and a game
      When the guest chooses "Find a game nearby…", the host's entry and the same game
      Then both screens show the same six-digit code
      When the host compares the codes and chooses "Let them in"
      Then the game starts on both computers
      And the guest sees the code for 20 more seconds and in the menu after that

    @unqualified @nfr @edge
    Scenario: Someone else asks to join
      Given a request shows a code that is not on the other player's screen
      When the host chooses "Turn them away"
      Then that computer does not join
      And the host still waits for a player

    @unqualified @nfr @edge
    Scenario: Too many requests
      Given the host was asked ten times, by one computer or several
      Then the host takes no more of them
      But the invitation still works

    @unqualified
    Scenario: Join with an invitation
      Given the host chose "Copy invitation" and sent it to the guest
      When the guest chooses "Paste invitation" and "Join a game…" with the same game
      Then the game starts without a code

    @unqualified @edge
    Scenario Outline: An invitation can't be used
      When the guest tries an invitation that <problem>
      Then the guest's message begins with "<advice>"

      Examples:
        | problem                                                                | advice                                                                            |
        | is only partly copied                                                  | That isn’t a complete invitation. Copy all of it from the other player’s message. |
        | is for an earlier game of a host that waits again on the same port     | This invitation is no longer open. Ask the other player for a new one.            |
        | names a host that no longer waits, or that waits again on another port | The other player’s computer didn’t answer.                                        |

    @unqualified @edge
    Scenario Outline: The computers don't match
      Given the guest has <difference>
      When the guest tries to join
      Then both players are told
      And the game does not start
      And the guest can try again

      Examples:
        | difference               |
        | another game file        |
        | another patch, or none   |
        | another Pinch64 download |

  Rule: Each player has a port

    @unqualified
    Scenario: Four players on two computers
      Given the host set two players on each computer
      When the game starts
      Then the host's computer has players 1 and 2 and the guest's has players 3 and 4
      And on each computer the first player can use the keyboard
      And each screen says which players are on that computer

    @unqualified @edge
    Scenario: A player has no gamepad
      Given the second player on a computer has no gamepad
      Then that player's controller rests and the game goes on

  Rule: The host keeps progress apart from everybody's own saves

    @unqualified
    Scenario Outline: Choose where the game starts
      Given the host set "Start from" to "<start>"
      When the game starts
      Then it begins with <progress>
      And nobody's own save changes
      But with "Your save" and "The beginning", new progress replaces the last game together as soon as the game saves

      Examples:
        | start                   | progress                                       |
        | Your last game together | what the last game together on this host saved |
        | Your save               | a copy of the host's save from playing alone   |
        | The beginning           | no progress                                    |

    @unqualified @edge
    Scenario: The host's save is on a Controller Pak
      Given the game saves only to a Controller Pak
      When the host chooses "Your save"
      Then the game can't start from it
      And the host is asked to choose another start

    @unqualified
    Scenario: Take the progress along
      Given the host pauses after the game finished saving
      When the host chooses "Copy progress…" and a folder
      Then a new folder "Pinch64-together-1", or the next free number, holds the progress
      And it can be imported in Game setup to play alone
      But the guest does not have this choice

    @unqualified @edge
    Scenario: The host's disk is full
      Given the host's computer can't write the progress
      Then the game and its menu say so and Pinch64 keeps trying
      And "End game" asks before progress would be lost

    @unqualified
    Scenario: The host adds cheats
      Given the host chose "Add cheats…" and turned on two cheats
      When the game starts
      Then the cheats act for everyone and the guest needs no file
      And both screens say that cheats are on
      And the progress is apart from games together without cheats

  Rule: Both computers run the same game in step

    @unqualified
    Scenario Outline: Share the session controls
      When either player chooses "<action>"
      Then it happens on both computers at the same point of the game

      Examples:
        | action        |
        | Menu          |
        | Resume        |
        | Restart game… |

    @unqualified @edge
    Scenario: Restart while the game saves to its card
      Given a game that is known to need its Controller Pak is writing to it
      When a player chooses "Restart game…"
      Then the game does not restart and says to try again in a moment

    @unqualified
    Scenario Outline: Some features are off in a game together
      When a player uses <feature>
      Then the game does not change and the players stay in step

      Examples:
        | feature              |
        | a save state         |
        | frame advance        |
        | fast-forward         |
        | slow motion          |
        | the GameShark button |

    @unqualified @nfr
    Scenario: The delay of the controls fits the connection
      Given the connection was measured before the game starts
      Then everyone's controls answer about 33 ms late on a fast connection
      And later on a slower one, up to a limit of 15 requests, each about one video field
      And the delay stays the same during the game and the pause menu shows it

    @unqualified @nfr
    Scenario: Say why the game is slow
      Given the game kept less than 95% of its speed in the last seconds
      When a player opens the menu
      Then it says whether this computer, the other one, both or the connection is too slow, if Pinch64 can tell

    @unqualified @nfr @edge
    Scenario: The two games no longer match
      When the two computers find that their games differ
      Then both stop at the same point and say so
      And the players can host the game again

  Rule: A lost connection is a pause, not an end

    @unqualified @edge
    Scenario: The connection comes back
      Given the connection has been lost for more than five seconds
      Then "Connection lost" shows on both computers and the game stands still
      When the computers reach each other again
      Then the game goes on by itself where it stopped

    @unqualified @edge
    Scenario Outline: Choose what to do meanwhile
      Given "Connection lost" is shown
      When a player chooses "<choice>"
      Then <result>

      Examples:
        | choice               | result                                                    |
        | Keep waiting         | the menu closes and the game still waits                  |
        | Play on without them | the game goes on alone with the other controllers at rest |
        | End game             | the game ends on this computer                            |

    @unqualified @edge
    Scenario: The other player leaves
      When the other player ends the game
      Then this player can keep playing
      And the missing players' controllers rest
      And the other player can't come back into this game

  Rule: Hosting over the internet is a deliberate choice

    @unqualified
    Scenario: Host through a router
      Given the host's router forwards a UDP port to the host's computer
      When the host enters the router's internet address and the port under "Host over the internet…"
      And chooses "Use for the next game" and then "Host a game…"
      Then the invitation names that address
      And players nearby need the invitation too

    @implemented @edge
    Scenario Outline: Check the address and the port
      When the host enters "<entry>"
      Then the panel's message begins with "<message>"

      Examples:
        | entry                           | message                                                        |
        | 192.168.1.20                    | That address only works inside a network.                      |
        | an address that providers share | Internet providers share addresses like that one between homes |
        | example                         | That isn’t a complete address.                                 |
        | port 80                         | Choose a port from 1024 to 65535.                              |

    @unqualified @nfr
    Scenario: No server sees the game
      When two computers play together
      Then they connect directly and encrypt the connection
      And no game file or patch is sent
      And Pinch64 can be found on the network only while it waits for a guest

    @unqualified @nfr
    Scenario: Know what the other player gets
      When a room is hosted and joined
      Then the guest's computer gets a copy of the progress that the game starts from and does not store it
      And the invitation shows up to eight network addresses of the host's computer
      And whoever has the invitation can join while the host waits
