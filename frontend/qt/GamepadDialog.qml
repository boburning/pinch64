// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Dialog {
    id: editor
    required property PlayerModel player
    required property var navigateActions
    required property var revealScrollItem

    // Action and source indices match PlayerModel's mapping interface.
    readonly property var actionNames: [qsTr("A"), qsTr("B"), qsTr("Z"), qsTr("Start"),
        qsTr("D-pad up"), qsTr("D-pad down"), qsTr("D-pad left"), qsTr("D-pad right"), qsTr("L"), qsTr("R"),
        qsTr("C up"), qsTr("C down"), qsTr("C left"), qsTr("C right")]
    readonly property var sourceNames: [qsTr("Bottom face button"), qsTr("Left face button"), qsTr("Left trigger"),
        qsTr("Start button"), qsTr("D-pad up"), qsTr("D-pad down"), qsTr("D-pad left"), qsTr("D-pad right"),
        qsTr("Left shoulder"), qsTr("Right shoulder"), qsTr("Right stick up"), qsTr("Right stick down"),
        qsTr("Right stick left"), qsTr("Right stick right"), qsTr("Right face button"), qsTr("Top face button"),
        qsTr("Right trigger")]
    property int selectedPort: -1
    property int selectedAction: -1
    property bool confirmingReset: false
    property var currentSources: []
    property string feedback: ""
    readonly property bool choosingPort: selectedPort < 0
    readonly property bool choosingSource: selectedAction >= 0
    readonly property bool choosingAction: !choosingPort && !choosingSource && !confirmingReset
    readonly property bool canEdit: player.phase === PlayerModel.Paused && player.pending === PlayerModel.None

    objectName: "gamepadDialog"
    title: qsTr("Gamepad buttons")
    padding: 2 * Theme.space
    modal: true
    focus: true
    closePolicy: Popup.NoAutoClose

    onOpened: {
        feedback = player.padWarning
        backButton.forceActiveFocus(Qt.TabFocusReason)
    }
    onClosed: {
        selectedPort = -1
        selectedAction = -1
        confirmingReset = false
        currentSources = []
        feedback = ""
        scroll.viewport.contentY = 0
    }

    function actions() {
        const buttons = []
        for (let i = 0; i < choices.count; ++i) {
            const button = choices.itemAt(i)
            if (button)
                buttons.push(button)
        }
        return buttons.concat([resetButton, confirmResetButton, backButton])
    }

    function revealFocusedChoice() {
        if (!opened || !scroll.viewport)
            return
        const button = actions().find(action => action !== backButton && action.activeFocus)
        if (button)
            revealScrollItem(scroll.viewport, button)
    }

    function focusChoice(index) {
        const button = choices.itemAt(index)
        if (button)
            button.forceActiveFocus(Qt.TabFocusReason)
        else
            backButton.forceActiveFocus(Qt.TabFocusReason)
    }

    function refreshSources() {
        currentSources = actionNames.map((name, action) => player.padSource(selectedPort, action))
    }

    function choose(index) {
        if (!canEdit)
            return
        if (choosingPort) {
            selectedPort = index
            refreshSources()
            Qt.callLater(focusChoice, 0)
        } else if (choosingAction) {
            selectedAction = index
            Qt.callLater(focusChoice, currentSources[index])
        } else if (choosingSource) {
            const action = selectedAction
            const error = player.bindPad(selectedPort, action, index)
            feedback = error || qsTr("Saved %1 to %2.").arg(actionNames[action]).arg(sourceNames[index])
            refreshSources()
            if (error)
                return
            selectedAction = -1
            Qt.callLater(focusChoice, action)
        }
    }

    function goBack() {
        if (choosingPort) {
            close()
        } else if (confirmingReset) {
            confirmingReset = false
            resetButton.forceActiveFocus(Qt.TabFocusReason)
        } else if (choosingSource) {
            const action = selectedAction
            selectedAction = -1
            Qt.callLater(focusChoice, action)
        } else {
            const port = selectedPort
            feedback = ""
            selectedPort = -1
            Qt.callLater(focusChoice, port)
        }
    }

    component MenuButton: PlayerButton {
        onActiveFocusChanged: if (activeFocus) Qt.callLater(editor.revealFocusedChoice)
        Keys.onPressed: event => {
            if (event.modifiers & ~Qt.KeypadModifier)
                return
            switch (event.key) {
            case Qt.Key_Escape:
                if (!event.isAutoRepeat)
                    editor.goBack()
                break
            case Qt.Key_Return:
            case Qt.Key_Enter:
                if (!event.isAutoRepeat)
                    click()
                break
            case Qt.Key_Up:
            case Qt.Key_Left:
                editor.navigateActions(PlayerModel.PreviousControl, editor.actions())
                break
            case Qt.Key_Down:
            case Qt.Key_Right:
                editor.navigateActions(PlayerModel.NextControl, editor.actions())
                break
            default:
                return
            }
            event.accepted = true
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
            text: editor.choosingPort ? qsTr("Choose a controller") : qsTr("Controller %1").arg(editor.selectedPort + 1)
            color: Theme.text
            font.weight: Font.DemiBold
            wrapMode: Text.Wrap
            Accessible.role: Accessible.Heading
        }
        ScrollView {
            id: scroll
            readonly property Flickable viewport: contentItem as Flickable
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            contentWidth: availableWidth
            contentHeight: list.implicitHeight + 2 * list.y
            ScrollBar.horizontal.policy: ScrollBar.AlwaysOff
            onAvailableHeightChanged: Qt.callLater(editor.revealFocusedChoice)
            onContentHeightChanged: Qt.callLater(editor.revealFocusedChoice)

            ColumnLayout {
                id: list
                x: 4
                y: x
                width: scroll.contentWidth - 2 * x
                spacing: Theme.space

                Label {
                    Layout.fillWidth: true
                    text: editor.choosingPort ? qsTr("Gamepad bindings are saved per controller seat.")
                        : editor.confirmingReset ? qsTr("Restore all gamepad buttons for this controller to their defaults?")
                        : editor.choosingSource ? qsTr("Choose a gamepad control for N64 %1. Choosing one in use swaps the bindings.")
                            .arg(editor.actionNames[editor.selectedAction])
                        : qsTr("Choose an N64 button to change its gamepad binding.")
                    color: Theme.secondary
                    wrapMode: Text.Wrap
                    Accessible.role: Accessible.Paragraph
                }
                Repeater {
                    id: choices
                    model: editor.confirmingReset ? 0 : editor.choosingPort ? editor.player.presence.length
                        : editor.choosingSource ? editor.sourceNames.length : editor.actionNames.length

                    MenuButton {
                        id: choice
                        required property int index
                        readonly property int usedBy: editor.currentSources.indexOf(index)
                        readonly property string sourceName: editor.sourceNames[editor.currentSources[index]] || ""
                        objectName: editor.choosingPort ? "gamepadPort" + (index + 1)
                            : editor.choosingSource ? "gamepadSource" + index : "gamepadBinding" + index
                        Layout.fillWidth: true
                        enabled: editor.canEdit
                        primary: editor.choosingSource && usedBy === editor.selectedAction
                        text: editor.choosingPort ? qsTr("Controller %1").arg(index + 1)
                            : editor.choosingSource ? (usedBy < 0 ? editor.sourceNames[index]
                                : qsTr("%1 · %2").arg(editor.sourceNames[index]).arg(editor.actionNames[usedBy]))
                            : qsTr("%1 · %2").arg(editor.actionNames[index]).arg(sourceName)
                        Accessible.name: editor.choosingPort ? text
                            : editor.choosingSource ? (usedBy < 0 ? text
                                : qsTr("%1, assigned to N64 %2").arg(editor.sourceNames[index]).arg(editor.actionNames[usedBy]))
                            : qsTr("N64 %1, assigned to %2").arg(editor.actionNames[index]).arg(sourceName)
                        Accessible.description: primary ? qsTr("Current assignment") : ""
                        onClicked: editor.choose(index)
                    }
                }
                MenuButton {
                    id: resetButton
                    objectName: "resetGamepadButtons"
                    Layout.fillWidth: true
                    visible: editor.choosingAction
                    enabled: editor.canEdit
                    text: qsTr("Restore default buttons…")
                    onClicked: {
                        editor.confirmingReset = true
                        editor.feedback = ""
                        scroll.viewport.contentY = 0
                        backButton.forceActiveFocus(Qt.TabFocusReason)
                    }
                }
                MenuButton {
                    id: confirmResetButton
                    objectName: "confirmResetGamepadButtons"
                    Layout.fillWidth: true
                    visible: editor.confirmingReset
                    enabled: editor.canEdit
                    text: qsTr("Restore defaults")
                    onClicked: {
                        const error = editor.player.resetPad(editor.selectedPort)
                        editor.feedback = error || qsTr("Default buttons restored for controller %1.")
                            .arg(editor.selectedPort + 1)
                        editor.refreshSources()
                        if (error)
                            return
                        editor.goBack()
                    }
                }
            }
        }
        Label {
            objectName: "gamepadFeedback"
            Layout.fillWidth: true
            visible: text.length > 0
            text: editor.feedback
            textFormat: Text.PlainText
            color: Theme.text
            wrapMode: Text.Wrap
            Accessible.role: Accessible.Paragraph
            onTextChanged: if (visible && editor.opened) Accessible.announce(text, Accessible.Polite)
        }
        MenuButton {
            id: backButton
            objectName: editor.choosingPort ? "closeGamepadDialog" : "gamepadBackButton"
            Layout.alignment: Qt.AlignRight
            text: editor.choosingPort ? qsTr("Close") : editor.confirmingReset ? qsTr("Cancel") : qsTr("Back")
            primary: true
            onClicked: editor.goBack()
        }
    }
}
