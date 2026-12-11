// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Dialog {
    id: controllerDialog
    required property PlayerModel player
    padding: 2 * Theme.space
    focus: true
    modal: true
    title: qsTr("Controllers")
    readonly property var names: player.gamepadNames
    readonly property bool canSwap: names.filter(name => name.length > 0).length >= 2
        && player.phase === PlayerModel.Paused && !window.busy
    property int selected: -1
    property real selectedRevision: 0
    property string feedback: ""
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

    onOpened: closeControllerDialog.forceActiveFocus(Qt.TabFocusReason)
    onClosed: {
        selected = -1
        feedback = ""
    }

    Connections {
        target: player
        function onGamepadsChanged() {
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

    contentItem: ColumnLayout {
        spacing: Theme.space
        Label {
            Layout.fillWidth: true
            visible: text.length > 0
            text: controllerDialog.canSwap ? qsTr("Select two gamepads to swap their ports.")
                : player.phase === PlayerModel.Paused ? qsTr("Connect two gamepads to swap their ports.") : ""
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
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    Label {
                        text: qsTr("Controller %1").arg(portRow.index + 1)
                        color: Theme.text
                        font.weight: Font.DemiBold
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
        PlayerButton {
            id: closeControllerDialog
            objectName: "closeControllerDialog"
            Layout.alignment: Qt.AlignRight
            text: qsTr("Close")
            onClicked: controllerDialog.close()
        }
    }
}
