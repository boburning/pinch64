// SPDX-License-Identifier: GPL-3.0-or-later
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
    readonly property bool canSwap: connected >= 2
        && player.phase === PlayerModel.Paused && !window.busy
    property int selected: -1
    property real selectedRevision: 0
    property string feedback: ""
    property int lastMovedSticks: 0
    readonly property string selectLabel: qsTr("Select")
    readonly property string selectedLabel: qsTr("Selected")
    readonly property string swapLabel: qsTr("Swap here")

    function actions() {
        const result = []
        for (let i = 0; i < controllerPorts.count; ++i)
            result.push(controllerPorts.itemAt(i).action)
        result.push(closeControllerDialog)
        return result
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
            selected = -1
            feedback = player.swapGamepads(first, port, selectedRevision)
                ? qsTr("Controllers %1 and %2 swapped.").arg(first + 1).arg(port + 1)
                : qsTr("Controllers changed. Select again.")
        }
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
                text: controllerDialog.canSwap ? qsTr("Tilt a left stick to find its gamepad. Select two to swap their ports.")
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
                    property alias action: assignmentButton
                    Layout.fillWidth: true
                    onYChanged: if (assignmentButton.activeFocus) Qt.callLater(controllerDialog.revealFocusedAssignment)
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0
                        Label {
                            Layout.fillWidth: true
                            text: qsTr("Controller %1").arg(portRow.index + 1)
                            color: Theme.text
                            font.weight: Font.DemiBold
                            wrapMode: Text.Wrap
                        }
                        Label {
                            Layout.fillWidth: true
                            color: Theme.secondary
                            text: portRow.index === 0
                                ? portRow.gamepadName.length ? qsTr("Keyboard + %1").arg(portRow.gamepadName)
                                    : qsTr("Keyboard")
                                : portRow.gamepadName || qsTr("No gamepad")
                            textFormat: Text.PlainText
                            elide: Text.ElideRight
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
                        Layout.preferredWidth: leftPadding + rightPadding + Math.ceil(Math.max(
                            buttonMetrics.advanceWidth(controllerDialog.selectLabel),
                            buttonMetrics.advanceWidth(controllerDialog.selectedLabel),
                            buttonMetrics.advanceWidth(controllerDialog.swapLabel)))
                        visible: controllerDialog.canSwap && portRow.gamepadName.length > 0
                        primary: controllerDialog.selected === portRow.index
                        text: primary ? controllerDialog.selectedLabel
                            : controllerDialog.selected < 0 ? controllerDialog.selectLabel : controllerDialog.swapLabel
                        Accessible.name: qsTr("%1, controller %2").arg(text).arg(portRow.index + 1)
                        onClicked: controllerDialog.choose(portRow.index)
                        onActiveFocusChanged: if (activeFocus) Qt.callLater(controllerDialog.revealFocusedAssignment)
                        FontMetrics { id: buttonMetrics; font: assignmentButton.font }
                    }
                }
            }
            Label {
                id: assignmentFeedback
                Layout.fillWidth: true
                visible: controllerDialog.canSwap || text.length > 0
                text: controllerDialog.feedback
                Layout.minimumHeight: feedbackMetrics.height
                color: Theme.secondary
                wrapMode: Text.WordWrap
                onTextChanged: if (visible) Accessible.announce(text, Accessible.Polite)
                FontMetrics { id: feedbackMetrics; font: assignmentFeedback.font }
            }
        }
    }

    footer: Item {
        implicitHeight: closeControllerDialog.implicitHeight + controllerDialog.bottomPadding
        PlayerButton {
            id: closeControllerDialog
            objectName: "closeControllerDialog"
            anchors.right: parent.right
            anchors.rightMargin: controllerDialog.rightPadding
            text: qsTr("Close")
            onClicked: controllerDialog.close()
        }
    }
}
