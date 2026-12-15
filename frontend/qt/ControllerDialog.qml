// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Dialog {
    id: controllerDialog
    required property PlayerModel player
    padding: 2 * Theme.space
    height: Math.min(implicitHeight, window.height - 4 * Theme.space)
    focus: true
    modal: true
    title: qsTr("Controllers")
    readonly property var names: player.gamepadNames
    readonly property int connected: names.filter(name => name.length > 0).length
    readonly property bool canAssign: player.phase === PlayerModel.Paused && !window.busy
    readonly property bool canReassign: canAssign && (connected >= 2
        || (connected === 1 && names.some((name, port) => canMoveHere(port))))
    property int selected: -1
    property real selectedRevision: 0
    property string feedback: ""
    readonly property bool unavailable: player.gamePorts[0] === 4
    property int lastMovedSticks: 0
    readonly property string selectLabel: qsTr("Select")
    readonly property string selectedLabel: qsTr("Selected")
    readonly property string moveLabel: qsTr("Move here")
    readonly property string swapLabel: qsTr("Swap here")
    readonly property string reconnectLabel: qsTr("Reconnect")
    readonly property string replaceLabel: qsTr("Replace")
    readonly property string cancelLabel: qsTr("Cancel")

    function actions() {
        const result = []
        for (let i = 0; i < controllerPorts.count; ++i)
            result.push(controllerPorts.itemAt(i).action)
        for (let i = 0; i < gameChoices.count; ++i)
            result.push(gameChoices.itemAt(i))
        result.push(closeControllerDialog)
        return result
    }

    function canMoveHere(port) {
        return names[port].length === 0
            && player.presence[port] !== PlayerModel.Empty
    }

    function choose(port) {
        if (selected === port) {
            selected = -1
        } else if (selected < 0) {
            selected = port
            selectedRevision = player.gamepadRevision
            feedback = ""
        } else {
            const first = selected
            const moving = canMoveHere(port)
            const replacing = !!(player.missingGamepads & (1 << port))
            selected = -1
            if (!player.swapGamepads(first, port, selectedRevision, replacing)) {
                feedback = qsTr("Controllers changed. Select again.")
                return
            }
            feedback = moving
                ? qsTr("Gamepad moved to controller %1.").arg(port + 1)
                : qsTr("Controllers %1 and %2 swapped.").arg(first + 1).arg(port + 1)
        }
    }

    function restoreActionFocus() {
        if (opened && !actions().some(action => action.activeFocus))
            closeControllerDialog.forceActiveFocus(Qt.TabFocusReason)
    }

    function identifySticks(announce) {
        const moving = player.movingGamepadSticks
        if (!opened || !moving)
            return
        lastMovedSticks = moving
        Qt.callLater(controllerDialog.revealFocusedAssignment)
        if (!announce)
            return
        const activePorts = []
        for (let i = 0; i < names.length; ++i) {
            if (moving & (1 << i))
                activePorts.push(i + 1)
        }
        stickHint.Accessible.announce(activePorts.length === 1
            ? qsTr("Left stick moved on controller %1.").arg(activePorts[0])
            : qsTr("Left sticks moved on controllers %1.").arg(activePorts.join(", ")),
            Accessible.Polite)
    }

    function revealFocusedAssignment() {
        if (!opened)
            return
        for (let i = 0; i < gameChoices.count; ++i) {
            const button = gameChoices.itemAt(i)
            if (button.activeFocus) {
                window.revealScrollItem(portsScroll.contentItem, button)
                return
            }
        }
        let marked = null
        for (let i = 0; i < controllerPorts.count; ++i) {
            const row = controllerPorts.itemAt(i)
            if (row.action.activeFocus) {
                window.revealScrollItem(portsScroll.contentItem, row.height + 8 <= portsScroll.availableHeight ? row : row.action)
                return
            }
            if (!marked && (lastMovedSticks & (1 << i)))
                marked = row
        }
        if (closeControllerDialog.activeFocus && marked)
            window.revealScrollItem(portsScroll.contentItem, marked)
    }

    onOpened: {
        portsScroll.contentItem.contentY = 0
        closeControllerDialog.forceActiveFocus(Qt.TabFocusReason)
        identifySticks(true)
    }
    onClosed: {
        if (player.reconnectPort >= 0)
            player.reconnectGamepad(-1, player.gamepadRevision)
        selected = -1
        feedback = ""
        lastMovedSticks = 0
    }

    Connections {
        target: player
        function onGamepadActivityChanged() { controllerDialog.identifySticks(true) }
        function onGamepadsChanged() {
            controllerDialog.lastMovedSticks = 0
            controllerDialog.identifySticks(false)
            if (controllerDialog.selected >= 0) {
                controllerDialog.selected = -1
                controllerDialog.feedback = qsTr("Controllers changed. Select again.")
            }
            Qt.callLater(controllerDialog.restoreActionFocus)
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
        implicitHeight: contentHeight
        contentWidth: availableWidth
        contentHeight: ports.implicitHeight + 2 * ports.y
        ScrollBar.horizontal.policy: ScrollBar.AlwaysOff
        onAvailableHeightChanged: if (controllerDialog.opened) Qt.callLater(controllerDialog.revealFocusedAssignment)
        onContentHeightChanged: if (controllerDialog.opened) Qt.callLater(controllerDialog.revealFocusedAssignment)

        ColumnLayout {
            id: ports
            x: 4
            y: x
            width: portsScroll.contentWidth - 2 * x
            spacing: Theme.space
            Label {
                id: stickHint
                Layout.fillWidth: true
                text: controllerDialog.selected === 0
                    ? qsTr("Moving this gamepad leaves the keyboard on controller 1. Use the keyboard or mouse for menus and Esc to pause.")
                    : player.missingGamepads && controllerDialog.canReassign
                    ? qsTr("Choose Reconnect for a new gamepad. To use an assigned gamepad, select it and choose Replace. Paks stay in place.")
                    : player.missingGamepads ? qsTr("Choose Reconnect for a disconnected controller.")
                    : controllerDialog.canReassign ? qsTr("Tilt a left stick to find its gamepad. Select it to move or swap. Paks stay in place.")
                    : controllerDialog.connected > 0 ? qsTr("Tilt a left stick to find its gamepad.")
                    : qsTr("Connect a gamepad to see its assignment.")
                color: Theme.secondary
                wrapMode: Text.WordWrap
            }
            Repeater {
                id: controllerPorts
                model: controllerDialog.names.length
                RowLayout {
                    id: portRow
                    required property int index
                    readonly property string gamepadName: controllerDialog.names[index]
                    readonly property bool missing: (player.missingGamepads & (1 << index)) !== 0
                    readonly property bool reconnecting: player.reconnectPort === index
                    property alias action: assignmentButton
                    Layout.fillWidth: true
                    onYChanged: if (assignmentButton.activeFocus) Qt.callLater(controllerDialog.revealFocusedAssignment)
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0
                        Label {
                            Layout.fillWidth: true
                            text: qsTr("Controller %1").arg(portRow.index + 1)
                                + (player.presence[portRow.index] === PlayerModel.Empty ? qsTr(" · Empty in game")
                                    : player.presence[portRow.index] === PlayerModel.Connected ? qsTr(" · Connected in game") : "")
                            color: Theme.text
                            font.weight: Font.DemiBold
                            wrapMode: Text.Wrap
                        }
                        Label {
                            Layout.fillWidth: true
                            color: Theme.secondary
                            text: portRow.missing
                                ? portRow.index === 0 ? qsTr("Gamepad disconnected · Keyboard available")
                                    : qsTr("Gamepad disconnected")
                                : portRow.index === 0
                                ? portRow.gamepadName.length ? qsTr("Keyboard + %1").arg(portRow.gamepadName)
                                    : qsTr("Keyboard")
                                : portRow.gamepadName || qsTr("No gamepad")
                            textFormat: Text.PlainText
                            elide: portRow.missing ? Text.ElideNone : Text.ElideRight
                            wrapMode: portRow.missing ? Text.Wrap : Text.NoWrap
                        }
                        Label {
                            Layout.fillWidth: true
                            visible: portRow.reconnecting
                            text: qsTr("Connect a gamepad, then press its bottom face button.")
                            color: Theme.secondary
                            wrapMode: Text.Wrap
                            onVisibleChanged: if (visible) Accessible.announce(text, Accessible.Polite)
                        }
                        Label {
                            Layout.fillWidth: true
                            visible: (controllerDialog.lastMovedSticks & (1 << portRow.index)) !== 0
                            text: qsTr("Stick moved")
                            Accessible.name: qsTr("Left stick moved on controller %1").arg(portRow.index + 1)
                            color: Theme.action
                            wrapMode: Text.Wrap
                        }
                    }
                    PlayerButton {
                        id: assignmentButton
                        objectName: "controllerAssignment" + portRow.index
                        Layout.preferredWidth: leftPadding + rightPadding + Math.ceil(Math.max(
                            buttonMetrics.advanceWidth(controllerDialog.selectLabel),
                            buttonMetrics.advanceWidth(controllerDialog.selectedLabel),
                            buttonMetrics.advanceWidth(controllerDialog.swapLabel),
                            buttonMetrics.advanceWidth(controllerDialog.moveLabel),
                            buttonMetrics.advanceWidth(controllerDialog.reconnectLabel),
                            buttonMetrics.advanceWidth(controllerDialog.replaceLabel),
                            buttonMetrics.advanceWidth(controllerDialog.cancelLabel)))
                        readonly property bool replacing: portRow.missing && controllerDialog.selected >= 0
                            && controllerDialog.canMoveHere(portRow.index)
                        visible: portRow.missing ? controllerDialog.canAssign
                            : controllerDialog.canReassign && (portRow.gamepadName.length > 0
                                || (controllerDialog.selected >= 0 && controllerDialog.canMoveHere(portRow.index)))
                        primary: portRow.reconnecting || controllerDialog.selected === portRow.index
                        text: replacing ? controllerDialog.replaceLabel
                            : portRow.missing
                            ? portRow.reconnecting ? controllerDialog.cancelLabel : controllerDialog.reconnectLabel
                            : primary ? controllerDialog.selectedLabel
                            : controllerDialog.selected < 0 ? controllerDialog.selectLabel
                            : portRow.gamepadName.length ? controllerDialog.swapLabel : controllerDialog.moveLabel
                        Accessible.name: qsTr("%1, controller %2").arg(text).arg(portRow.index + 1)
                        onClicked: {
                            if (portRow.missing && !replacing) {
                                controllerDialog.selected = -1
                                controllerDialog.feedback = player.reconnectGamepad(
                                    portRow.reconnecting ? -1 : portRow.index, player.gamepadRevision)
                                    ? "" : qsTr("Controllers changed. Select again.")
                            } else {
                                if (player.reconnectPort >= 0)
                                    player.reconnectGamepad(-1, player.gamepadRevision)
                                controllerDialog.choose(portRow.index)
                            }
                        }
                        onActiveFocusChanged: if (activeFocus) Qt.callLater(controllerDialog.revealFocusedAssignment)
                        FontMetrics { id: buttonMetrics; font: assignmentButton.font }
                    }
                }
            }
            Label {
                Layout.fillWidth: true
                text: qsTr("Next launch of this game")
                font.weight: Font.DemiBold
                color: Theme.text
                Accessible.role: Accessible.Heading
                wrapMode: Text.Wrap
            }
            Label {
                Layout.fillWidth: true
                visible: !controllerDialog.unavailable
                text: qsTr("Auto uses a verified Pak for this game or leaves the slot empty. Empty ports use no Pak. Home changes take priority in this window.")
                color: Theme.secondary
                wrapMode: Text.Wrap
            }
            Repeater {
                id: gameChoices
                model: 2 * controllerDialog.player.gamePorts.length
                PlayerButton {
                    id: choice
                    required property int index
                    readonly property int port: Math.floor(index / 2)
                    readonly property bool pak: index % 2 === 1
                    readonly property int mode: pak ? controllerDialog.player.gamePaks[port]
                        : controllerDialog.player.gamePorts[port]
                    readonly property int autoPak: controllerDialog.player.autoPaks[port]
                    readonly property var labels: pak
                        ? [qsTr("No Pak"), qsTr("Controller Pak"), qsTr("Rumble Pak"), qsTr("Use profile"),
                           autoPak === PlayerModel.ControllerPak ? qsTr("Auto (this game’s card)")
                               : autoPak === PlayerModel.RumblePak ? qsTr("Auto (Rumble Pak)") : qsTr("Auto (No Pak)"),
                           qsTr("Unavailable")]
                        : [qsTr("Auto"), qsTr("Connected"), qsTr("Empty"), qsTr("Use profile"), qsTr("Unavailable")]
                    readonly property string selection: pak && mode >= 6
                        ? qsTr("Card %1").arg(mode - 5) : labels[mode]
                    objectName: (pak ? "gamePak" : "gamePort") + (port + 1)
                    Layout.fillWidth: true
                    enabled: controllerDialog.canAssign && mode !== labels.length - 1
                    text: pak ? qsTr("Pak %1 · %2").arg(port + 1).arg(selection)
                        : qsTr("Controller %1 · %2").arg(port + 1).arg(selection)
                    Accessible.name: pak ? qsTr("Next launch, controller %1 accessory, %2").arg(port + 1).arg(selection)
                        : qsTr("Next launch, controller %1, %2").arg(port + 1).arg(selection)
                    onActiveFocusChanged: if (activeFocus) Qt.callLater(controllerDialog.revealFocusedAssignment)
                    onClicked: {
                        // The file stores Use profile as 3. Keep it last in the cycle.
                        const order = pak ? [0, 1, 2, 4, 3] : [0, 1, 2, 3]
                        const next = mode >= 6 ? 3 : order[(order.indexOf(mode) + 1) % order.length]
                        const error = controllerDialog.player.saveGamePort(port, next, pak)
                        const overrides = pak ? controllerDialog.player.sessionPaks : controllerDialog.player.sessionPorts
                        controllerDialog.feedback = error || controllerDialog.player.nextCardConflict || ((overrides & (1 << port)) !== 0
                            ? qsTr("Saved. To use this choice, return Home and choose Game setup → Clear port overrides.")
                            : qsTr("Saved for the next launch of this game."))
                    }
                }
            }
        }
    }

    footer: Item {
        implicitHeight: closeControllerDialog.implicitHeight + controllerDialog.bottomPadding
            + (assignmentFeedback.visible ? assignmentFeedback.implicitHeight + Theme.space : 0)
        Label {
            id: assignmentFeedback
            objectName: "controllerFeedback"
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.leftMargin: controllerDialog.leftPadding
            anchors.rightMargin: controllerDialog.rightPadding
            visible: text.length > 0
            text: controllerDialog.feedback || controllerDialog.player.nextCardConflict || (controllerDialog.unavailable
                ? qsTr("Couldn’t read this game’s controller settings. Using Home setup. Check your profile folder.")
                : "")
            color: Theme.secondary
            wrapMode: Text.Wrap
            onTextChanged: if (text && controllerDialog.opened) Accessible.announce(text, Accessible.Polite)
        }
        PlayerButton {
            id: closeControllerDialog
            objectName: "closeControllerDialog"
            anchors.bottom: parent.bottom
            anchors.bottomMargin: controllerDialog.bottomPadding
            anchors.right: parent.right
            anchors.rightMargin: controllerDialog.rightPadding
            text: qsTr("Close")
            onClicked: controllerDialog.close()
        }
    }
}
