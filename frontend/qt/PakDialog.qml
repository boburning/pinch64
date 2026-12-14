// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Dialog {
    id: pakDialog
    required property PlayerModel player
    required property var revealScrollItem
    readonly property bool canChange: player.phase === PlayerModel.Paused
        && player.pending === PlayerModel.None && !player.saveBlocked

    property string assignmentFeedback: ""
    objectName: "pakDialog"
    title: qsTr("Paks")
    padding: 2 * Theme.space
    modal: true
    focus: true
    closePolicy: Popup.CloseOnEscape

    function actions() {
        const buttons = []
        for (let i = 0; i < pakPorts.count; ++i) {
            const port = pakPorts.itemAt(i) as PortSection
            if (port)
                buttons.push(...port.buttons)
        }
        buttons.push(createButton)
        if (waitButton.visible)
            buttons.push(waitButton)
        buttons.push(closeButton)
        return buttons
    }

    function revealFocusedAction() {
        if (!opened)
            return
        for (let i = 0; i < pakPorts.count; ++i) {
            const port = pakPorts.itemAt(i) as PortSection
            if (port)
                port.revealAction()
        }
    }

    onOpened: {
        assignmentFeedback = ""
        portsScroll.viewport.contentY = 0
        closeButton.forceActiveFocus(Qt.TabFocusReason)
    }
    onCanChangeChanged: {
        if (opened && !canChange)
            closeButton.forceActiveFocus(Qt.TabFocusReason)
    }

    component PakAction: PlayerButton {
        required property int port
        required property int choice
        property int card: port
        enabled: pakDialog.canChange
        Accessible.name: qsTr("%1, controller %2").arg(text).arg(port + 1)
        onClicked: {
            closeButton.forceActiveFocus(Qt.TabFocusReason)
            pakDialog.assignmentFeedback = ""
            pakDialog.player.changePak(port, choice, card)
        }
        onActiveFocusChanged: if (activeFocus) Qt.callLater(pakDialog.revealFocusedAction)
    }

    component CardAction: PakAction {
        objectName: "insertCard" + (card + 1) + "Port" + (port + 1)
        choice: PlayerModel.ControllerPak
        visible: pakDialog.player.installedPaks[port] === PlayerModel.NoPak
            && !pakDialog.player.cards.includes(card + 1)
        text: qsTr("Insert card %1").arg(card + 1)
    }

    component PortSection: ColumnLayout {
        id: portSection
        required property int index
        readonly property bool empty: pakDialog.player.presence[index] === PlayerModel.Empty
        readonly property int installed: pakDialog.player.installedPaks[index]
        readonly property int cardNumber: pakDialog.player.cards[index]
        readonly property bool gameCard: cardNumber === PlayerModel.GameCard
        readonly property bool canInsertGameCard: index === 0 && !empty
            && installed === PlayerModel.NoPak && pakDialog.player.gameCardAvailable
        readonly property list<string> notes: pakDialog.player.cardNotes[index]
        property int currentNote: 0
        onNotesChanged: currentNote = 0
        function revealAction() {
            const button = buttons.find(action => action.activeFocus)
            if (button) {
                if (note.visible)
                    pakDialog.revealScrollItem(portsScroll.viewport, note)
                pakDialog.revealScrollItem(portsScroll.viewport, button)
            }
        }
        readonly property var buttons: [nextNote, removeButton, rememberCard, insertGameCard, firstCard, secondCard, thirdCard, fourthCard, rumblePakButton]
        Layout.fillWidth: true
        spacing: Theme.space

        Label {
            Layout.fillWidth: true
            text: qsTr("Controller %1 · %2").arg(portSection.index + 1)
                .arg(portSection.empty ? qsTr("Empty in game")
                    : portSection.gameCard ? qsTr("This game’s card")
                    : portSection.installed === PlayerModel.ControllerPak ? qsTr("Card %1").arg(portSection.cardNumber)
                    : portSection.installed === PlayerModel.RumblePak ? qsTr("Rumble Pak") : qsTr("No Pak"))
            color: Theme.text
            font.weight: Font.DemiBold
            wrapMode: Text.Wrap
            Accessible.role: Accessible.Heading
        }
        Label {
            Layout.fillWidth: true
            visible: !portSection.empty && (portSection.gameCard
                || (portSection.installed === PlayerModel.NoPak && !portSection.canInsertGameCard
                    && pakDialog.player.autoPaks[portSection.index] === PlayerModel.ControllerPak))
            text: portSection.gameCard
                ? qsTr("To use saves from a numbered card, remove this Pak and insert that card.")
                : qsTr("Reopen the game with this Pak slot set to Auto to use this game’s card.")
            color: Theme.secondary
            wrapMode: Text.Wrap
            Accessible.role: Accessible.Paragraph
        }
        Label {
            objectName: "cardSpace" + (portSection.index + 1)
            Layout.fillWidth: true
            visible: !portSection.empty && text.length > 0
            text: pakDialog.player.cardSpace[portSection.index]
            color: Theme.secondary
            wrapMode: Text.Wrap
            Accessible.role: Accessible.Paragraph
            Accessible.name: text
        }
        Label {
            id: note
            objectName: "cardNote" + (portSection.index + 1)
            Layout.fillWidth: true
            visible: !portSection.empty && text.length > 0
            text: portSection.notes.length > portSection.currentNote
                ? qsTr("Note %1 of %2 · %3").arg(portSection.currentNote + 1)
                    .arg(portSection.notes.length).arg(portSection.notes[portSection.currentNote]) : ""
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            color: Theme.text
            Accessible.role: Accessible.Paragraph
            Accessible.name: text
        }
        Flow {
            Layout.fillWidth: true
            visible: !portSection.empty
            spacing: Theme.space

            PlayerButton {
                id: nextNote
                objectName: "nextNote" + (portSection.index + 1)
                visible: portSection.notes.length > 1
                text: qsTr("Next note")
                Accessible.name: qsTr("Next note, controller %1").arg(portSection.index + 1)
                Accessible.description: note.text
                onActiveFocusChanged: if (activeFocus) Qt.callLater(pakDialog.revealFocusedAction)
                onClicked: {
                    portSection.currentNote = (portSection.currentNote + 1) % portSection.notes.length
                    note.Accessible.announce(note.text, Accessible.Polite)
                }
            }
            PakAction {
                id: removeButton
                objectName: "removePak" + (port + 1)
                port: portSection.index
                choice: PlayerModel.NoPak
                visible: portSection.installed !== PlayerModel.NoPak
                text: qsTr("Remove Pak")
            }
            PlayerButton {
                id: rememberCard
                objectName: "rememberCardPort" + (portSection.index + 1)
                readonly property int number: portSection.cardNumber
                readonly property int code: 5 + number
                readonly property bool saved: pakDialog.player.gamePaks[portSection.index] === code
                visible: number > 0 && !portSection.gameCard && number !== portSection.index + 1
                enabled: visible && pakDialog.canChange && !saved && pakDialog.player.gamePaks[portSection.index] !== 5
                text: saved ? qsTr("Card %1 saved for this game").arg(number)
                    : qsTr("Use card %1 next launch").arg(number)
                Accessible.name: qsTr("%1, controller %2").arg(text).arg(portSection.index + 1)
                onActiveFocusChanged: if (activeFocus) Qt.callLater(pakDialog.revealFocusedAction)
                onClicked: {
                    closeButton.forceActiveFocus(Qt.TabFocusReason)
                    const error = pakDialog.player.saveGamePort(portSection.index, code, true)
                    pakDialog.assignmentFeedback = error || pakDialog.player.nextCardConflict || ((pakDialog.player.sessionPaks & (1 << portSection.index)) !== 0
                        ? qsTr("Saved. Choose Game setup → Clear port overrides on Home to use this choice.")
                        : qsTr("Saved for the next launch of this game."))
                }
            }
            PakAction {
                id: insertGameCard
                objectName: "insertGameCardPort" + (port + 1)
                port: portSection.index
                choice: PlayerModel.ControllerPak
                card: PlayerModel.GameCard - 1
                visible: portSection.canInsertGameCard
                enabled: visible && pakDialog.canChange
                text: qsTr("Insert this game’s card")
            }
            CardAction { id: firstCard; port: portSection.index; card: 0 }
            CardAction { id: secondCard; port: portSection.index; card: 1 }
            CardAction { id: thirdCard; port: portSection.index; card: 2 }
            CardAction { id: fourthCard; port: portSection.index; card: 3 }
            PakAction {
                id: rumblePakButton
                objectName: "insertRumblePak" + (port + 1)
                port: portSection.index
                choice: PlayerModel.RumblePak
                visible: portSection.installed === PlayerModel.NoPak
                text: qsTr("Insert Rumble Pak")
            }
        }
    }

    background: Rectangle {
        color: Theme.surface
        border.color: Theme.controlLine
        radius: 2 * Theme.corner
    }
    Overlay.modal: Rectangle { color: "#9e100d15" }

    contentItem: ScrollView {
        id: portsScroll
        readonly property Flickable viewport: contentItem as Flickable
        clip: true
        implicitHeight: contentHeight
        contentWidth: availableWidth
        contentHeight: ports.implicitHeight + 2 * ports.y
        ScrollBar.horizontal.policy: ScrollBar.AlwaysOff
        onAvailableHeightChanged: Qt.callLater(pakDialog.revealFocusedAction)
        onContentHeightChanged: Qt.callLater(pakDialog.revealFocusedAction)

        ColumnLayout {
            id: ports
            x: 4
            y: x
            width: portsScroll.contentWidth - 2 * x
            spacing: 2 * Theme.space

            Label {
                Layout.fillWidth: true
                text: pakDialog.player.guestTicks === 0
                    ? qsTr("The game hasn’t started. Remove a Pak and insert another before resuming. Each card can be in one controller at a time. Swaps last for this session unless you save a choice.")
                    : qsTr("Swaps last for this session unless you save a choice. Each card can be in one controller at a time. To swap Paks, remove the current Pak and resume so the game can detect its removal. Pause again to insert the new Pak.")
                color: Theme.secondary
                wrapMode: Text.Wrap
                Accessible.role: Accessible.Paragraph
            }
            Label {
                Layout.fillWidth: true
                visible: pakDialog.player.hasState
                text: qsTr("To load a temporary state, match the Paks that were installed when it was saved.")
                color: Theme.secondary
                wrapMode: Text.Wrap
                Accessible.role: Accessible.Paragraph
            }
            Label {
                Layout.fillWidth: true
                visible: pakDialog.player.saveBlocked
                text: qsTr("Resolve the save problem shown in the pause menu before changing Paks.")
                color: Theme.error
                wrapMode: Text.Wrap
                onVisibleChanged: if (visible && pakDialog.opened) Accessible.announce(text, Accessible.Polite)
            }

            Repeater {
                id: pakPorts
                model: pakDialog.player.installedPaks.length

                PortSection {}
            }
        }
    }

    footer: ColumnLayout {
        spacing: Theme.space
        Label {
            objectName: "pakFeedback"
            Layout.fillWidth: true
            Layout.leftMargin: pakDialog.leftPadding
            Layout.rightMargin: pakDialog.rightPadding
            visible: text.length > 0
            text: pakDialog.player.pending === PlayerModel.ChangingPak ? qsTr("Changing Pak…")
                : pakDialog.assignmentFeedback || [pakDialog.player.pakFeedback, pakDialog.player.nextCardConflict]
                    .filter(message => message.length > 0).join("\n")
            textFormat: Text.PlainText
            color: Theme.text
            wrapMode: Text.Wrap
            onTextChanged: function() {
                if (text.length > 0 && pakDialog.opened)
                    Accessible.announce(text, Accessible.Polite)
            }
        }
        Flow {
            Layout.fillWidth: true
            Layout.leftMargin: pakDialog.leftPadding
            Layout.rightMargin: pakDialog.rightPadding
            Layout.bottomMargin: pakDialog.bottomPadding
            Layout.alignment: Qt.AlignRight
            Layout.maximumWidth: createButton.implicitWidth + closeButton.implicitWidth + spacing
                + (waitButton.visible ? waitButton.implicitWidth + spacing : 0)
            spacing: Theme.space

            PlayerButton {
                id: createButton
                objectName: "createPausedCard"
                enabled: pakDialog.canChange
                text: qsTr("Create card")
                onClicked: {
                    closeButton.forceActiveFocus(Qt.TabFocusReason)
                    pakDialog.assignmentFeedback = pakDialog.player.createCard()
                }
            }
            PlayerButton {
                id: waitButton
                objectName: "resumeForPaks"
                visible: pakDialog.player.pakBusy && !pakDialog.player.cardFormatRisk
                enabled: visible && pakDialog.canChange
                text: qsTr("Resume until idle")
                onClicked: {
                    pakDialog.close()
                    pakDialog.player.resumeForPaks()
                }
            }
            PlayerButton {
                id: closeButton
                objectName: "closePakDialog"
                text: qsTr("Close")
                onClicked: pakDialog.close()
            }
        }
    }
}
