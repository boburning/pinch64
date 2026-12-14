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
    property real selectedRevision: 0
    property int selectedAction: -1
    property bool confirmingReset: false
    property bool measuringTravel: false
    property bool centerCaptured: false
    property bool travelMeasured: false
    property int deadZone: 12
    property int fullTravel: 127
    property var currentSources: []
    property string feedback: ""
    readonly property bool choosingPort: selectedPort < 0
    readonly property bool choosingSource: selectedAction >= 0
    readonly property bool choosingAction: !choosingPort && !choosingSource && !confirmingReset && !measuringTravel
    readonly property bool canEdit: player.phase === PlayerModel.Paused && player.pending === PlayerModel.None
    readonly property string connectedPad: choosingPort ? "" : player.gamepadNames[selectedPort]
    readonly property bool hasSelectedStick: connectedPad.length > 0 && player.hasLeftStick(selectedPort)
    readonly property bool showCalibration: choosingAction && hasSelectedStick
    readonly property bool canCalibrate: canEdit && hasSelectedStick && selectedRevision === player.gamepadRevision

    objectName: "gamepadDialog"
    title: qsTr("Gamepad controls")
    padding: 2 * Theme.space
    modal: true
    focus: true
    closePolicy: Popup.NoAutoClose

    onOpened: {
        feedback = player.padWarning
        backButton.forceActiveFocus(Qt.TabFocusReason)
    }
    onAboutToHide: cancelTravel()
    onClosed: {
        selectedPort = -1
        selectedAction = -1
        confirmingReset = false
        centerCaptured = false
        travelMeasured = false
        currentSources = []
        feedback = ""
        scroll.viewport.contentY = 0
    }

    function actions() {
        const buttons = [captureCenterButton, clearCenterButton, measureTravelButton, clearTravelButton,
            applyTravelButton, deadButton, travelButton, resetStickButton]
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

    function leavePort() {
        const port = selectedPort
        selectedPort = -1
        cancelTravel()
        selectedAction = -1
        confirmingReset = false
        centerCaptured = false
        travelMeasured = false
        currentSources = []
        Qt.callLater(focusChoice, port)
    }

    function refreshCalibration() {
        const clearCenterFocused = clearCenterButton.activeFocus
        const clearTravelFocused = clearTravelButton.activeFocus
        centerCaptured = hasSelectedStick && player.hasStickCenter(selectedPort)
        travelMeasured = hasSelectedStick && player.hasStickTravel(selectedPort)
        if (clearCenterFocused && !centerCaptured && captureCenterButton.enabled)
            captureCenterButton.forceActiveFocus(Qt.TabFocusReason)
        else if (clearTravelFocused && !travelMeasured && measureTravelButton.enabled)
            measureTravelButton.forceActiveFocus(Qt.TabFocusReason)
    }

    function changeCenter(reset: bool) {
        if (!showCalibration || !canCalibrate || (reset && !centerCaptured))
            return
        const error = player.centerStick(selectedPort, selectedRevision, reset)
        // Polling during the request can invalidate this selection.
        if (choosingPort)
            return
        refreshCalibration()
        feedback = error || (reset ? qsTr("Left stick center correction cleared.")
            : qsTr("Left stick center captured."))
        Qt.callLater(revealFocusedChoice)
    }

    function beginTravel() {
        if (!showCalibration || !canCalibrate)
            return
        const port = selectedPort
        const revision = selectedRevision
        const error = player.beginStickTravel(port, revision)
        // The request can poll a disconnect or close the dialog before it returns.
        if (!opened || selectedPort !== port || selectedRevision !== revision) {
            if (!error)
                player.cancelStickTravel()
            return
        }
        feedback = error
        if (error)
            return
        measuringTravel = true
        scroll.viewport.contentY = 0
        applyTravelButton.forceActiveFocus(Qt.TabFocusReason)
    }

    function applyTravel() {
        if (!measuringTravel || !canCalibrate)
            return
        const error = player.applyStickTravel(selectedPort, selectedRevision)
        if (!measuringTravel)
            return
        feedback = error || qsTr("Left stick travel measured.")
        if (!error) {
            measuringTravel = false
            refreshCalibration()
            measureTravelButton.forceActiveFocus(Qt.TabFocusReason)
        }
        Qt.callLater(revealFocusedChoice)
    }

    function clearTravel() {
        if (!showCalibration || !canCalibrate || !travelMeasured)
            return
        const error = player.clearStickTravel(selectedPort, selectedRevision)
        if (choosingPort)
            return
        refreshCalibration()
        feedback = error || qsTr("Left stick travel correction cleared.")
        Qt.callLater(revealFocusedChoice)
    }

    function cancelTravel() {
        if (!measuringTravel)
            return
        measuringTravel = false
        player.cancelStickTravel()
    }

    function refreshStick() {
        deadZone = player.stickValue(selectedPort, false)
        fullTravel = player.stickValue(selectedPort, true)
    }

    function changeStick(dead: int, full: int) {
        feedback = player.changeStick(selectedPort, dead, full)
            || qsTr("Stick settings saved for controller %1.").arg(selectedPort + 1)
        refreshStick()
        Qt.callLater(revealFocusedChoice)
    }

    function refreshSources() {
        currentSources = actionNames.map((name, action) => player.padSource(selectedPort, action))
    }

    function choose(index) {
        if (!canEdit)
            return
        if (choosingPort) {
            selectedRevision = player.gamepadRevision
            selectedPort = index
            feedback = player.padWarning
            refreshCalibration()
            refreshStick()
            refreshSources()
            const first = showCalibration ? captureCenterButton : deadButton
            first.forceActiveFocus(Qt.TabFocusReason)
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
        } else if (measuringTravel) {
            cancelTravel()
            if (choosingPort)
                return
            feedback = qsTr("Left stick travel measurement canceled.")
            measureTravelButton.forceActiveFocus(Qt.TabFocusReason)
        } else if (confirmingReset) {
            confirmingReset = false
            resetButton.forceActiveFocus(Qt.TabFocusReason)
        } else if (choosingSource) {
            const action = selectedAction
            selectedAction = -1
            Qt.callLater(focusChoice, action)
        } else {
            feedback = ""
            leavePort()
        }
    }

    Connections {
        target: editor.player
        function onGamepadsChanged() {
            if (!editor.opened || editor.choosingPort)
                return
            if (editor.selectedRevision !== editor.player.gamepadRevision) {
                editor.leavePort()
                editor.feedback = qsTr("Gamepad assignments changed. Choose a controller again.")
            }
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
                    id: centerHint
                    Layout.fillWidth: true
                    visible: editor.choosingAction && editor.connectedPad.length > 0
                    text: !editor.hasSelectedStick ? qsTr("This gamepad does not report both left stick axes.")
                        : qsTr("Release the left stick before capturing its center. Center and travel corrections follow %1 until it disconnects or the game ends.")
                        .arg(editor.connectedPad)
                    textFormat: Text.PlainText
                    color: Theme.secondary
                    wrapMode: Text.Wrap
                    Accessible.role: Accessible.Paragraph
                }
                MenuButton {
                    id: captureCenterButton
                    objectName: "captureStickCenter"
                    Layout.fillWidth: true
                    visible: editor.showCalibration
                    enabled: editor.canCalibrate
                    text: editor.centerCaptured ? qsTr("Recapture left stick center") : qsTr("Capture left stick center")
                    wrapMode: Text.Wrap
                    Accessible.description: centerHint.text
                    onClicked: editor.changeCenter(false)
                }
                MenuButton {
                    id: clearCenterButton
                    objectName: "clearStickCenter"
                    Layout.fillWidth: true
                    visible: editor.showCalibration
                    enabled: editor.canCalibrate && editor.centerCaptured
                    text: qsTr("Clear left stick center correction")
                    wrapMode: Text.Wrap
                    onClicked: editor.changeCenter(true)
                }
                MenuButton {
                    id: measureTravelButton
                    objectName: "measureStickTravel"
                    Layout.fillWidth: true
                    visible: editor.showCalibration
                    enabled: editor.canCalibrate
                    text: editor.travelMeasured ? qsTr("Measure left stick travel again…") : qsTr("Measure left stick travel…")
                    wrapMode: Text.Wrap
                    onClicked: editor.beginTravel()
                }
                MenuButton {
                    id: clearTravelButton
                    objectName: "clearStickTravel"
                    Layout.fillWidth: true
                    visible: editor.showCalibration
                    enabled: editor.canCalibrate && editor.travelMeasured
                    text: qsTr("Clear left stick travel correction")
                    wrapMode: Text.Wrap
                    onClicked: editor.clearTravel()
                }
                Label {
                    id: measureHint
                    Layout.fillWidth: true
                    visible: editor.measuringTravel
                    text: qsTr("Slowly move the left stick on %1 in a full circle along the outside edge, then apply the measurement.")
                        .arg(editor.connectedPad)
                    textFormat: Text.PlainText
                    color: Theme.secondary
                    wrapMode: Text.Wrap
                    Accessible.role: Accessible.Paragraph
                }
                MenuButton {
                    id: applyTravelButton
                    objectName: "applyStickTravel"
                    Layout.fillWidth: true
                    visible: editor.measuringTravel
                    enabled: editor.canCalibrate
                    primary: true
                    text: qsTr("Apply measurement")
                    Accessible.description: measureHint.text
                    onClicked: editor.applyTravel()
                }
                Label {
                    Layout.fillWidth: true
                    visible: !editor.measuringTravel
                    text: editor.choosingPort ? qsTr("Dead zone, full-tilt travel, and buttons are saved per controller seat.")
                        : editor.confirmingReset ? qsTr("Restore all gamepad buttons for this controller to their defaults?")
                        : editor.choosingSource ? qsTr("Choose a gamepad control for N64 %1. Choosing one in use swaps the bindings.")
                            .arg(editor.actionNames[editor.selectedAction])
                        : qsTr("Dead zone and full-tilt travel are saved for this controller seat. Increase the dead zone for drift. Reduce the travel needed for full tilt if your stick falls short.")
                    color: Theme.secondary
                    wrapMode: Text.Wrap
                    Accessible.role: Accessible.Paragraph
                }
                MenuButton {
                    id: deadButton
                    objectName: "stickDeadZone"
                    Layout.fillWidth: true
                    visible: editor.choosingAction
                    enabled: editor.canEdit
                    text: qsTr("Left stick dead zone · %1%").arg(Math.round(editor.deadZone * 100 / 127))
                    Accessible.description: qsTr("Press to cycle through 0%, 9% and 19%.")
                    onClicked: editor.changeStick(editor.deadZone === 24 ? 0 : editor.deadZone + 12, editor.fullTravel)
                }
                MenuButton {
                    id: travelButton
                    objectName: "stickFullTravel"
                    Layout.fillWidth: true
                    visible: editor.choosingAction
                    enabled: editor.canEdit
                    text: qsTr("Full tilt at %1% travel").arg(Math.round(editor.fullTravel * 100 / 127))
                    Accessible.description: qsTr("Press to cycle through 100%, 87% and 75%.")
                    onClicked: editor.changeStick(editor.deadZone, editor.fullTravel === 95 ? 127 : editor.fullTravel - 16)
                }
                MenuButton {
                    id: resetStickButton
                    objectName: "resetStick"
                    Layout.fillWidth: true
                    visible: editor.choosingAction
                    enabled: editor.canEdit
                    text: qsTr("Restore dead zone and travel defaults")
                    wrapMode: Text.Wrap
                    onClicked: editor.changeStick(12, 127)
                }
                Repeater {
                    id: choices
                    model: editor.confirmingReset || editor.measuringTravel ? 0 : editor.choosingPort ? editor.player.presence.length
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
            objectName: editor.measuringTravel ? "cancelStickTravel"
                : editor.choosingPort ? "closeGamepadDialog" : "gamepadBackButton"
            Layout.alignment: Qt.AlignRight
            text: editor.choosingPort ? qsTr("Close")
                : (editor.confirmingReset || editor.measuringTravel) ? qsTr("Cancel") : qsTr("Back")
            primary: !editor.measuringTravel
            onClicked: editor.goBack()
        }
    }
}
