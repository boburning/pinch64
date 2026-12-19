// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Controls.Basic as Basic
import QtQuick.Dialogs
import QtQuick.Layouts
import QtQuick.Window

ApplicationWindow {
    id: window
    required property PlayerModel player

    objectName: "pinch64Window"
    title: player.phase === PlayerModel.Home ? "Pinch64" : qsTr("%1 — Pinch64").arg(player.gameName)
    visible: true
    width: 1060
    height: 690
    minimumWidth: 420
    minimumHeight: 400
    color: Theme.background
    // A right-to-left translation reverses the application layout direction.
    LayoutMirroring.enabled: Application.layoutDirection === Qt.RightToLeft
    LayoutMirroring.childrenInherit: true
    // Keep player colors out of Qt’s separate file and folder dialog windows.
    contentItem.palette.window: Theme.surface
    contentItem.palette.windowText: Theme.text
    contentItem.palette.base: Theme.background
    contentItem.palette.text: Theme.text
    contentItem.palette.highlight: Theme.action
    contentItem.palette.highlightedText: Theme.actionText

    readonly property bool home: player.phase === PlayerModel.Home
    readonly property bool busy: player.pending !== PlayerModel.None
    readonly property bool pickingFile: gamePicker.visible || cardPicker.visible || restoreCardPicker.visible
        || recoveryPicker.visible || recoveryGamePicker.visible
    readonly property bool canOpen: home && !busy && !pickingFile && !reportDialog.visible
    readonly property bool paused: player.phase === PlayerModel.Paused || player.phase === PlayerModel.Interrupted
    readonly property bool pauseCovered: saveCopyPicker.visible || reportDialog.visible || controllerDialog.visible
        || pakDialog.visible || progressDialog.visible || keyboardDialog.visible || gamepadDialog.visible
        || toggleDialog.visible
        || cardFormatDialog.visible
    readonly property string cardFormatWarning: player.cardRiskPort > 0
        ? (player.cardNoteRisk
           ? qsTr("Saving may replace another note whose name starts with FREEDOOM on Card %1 on controller %2.")
           : qsTr("Can’t verify Card %1 on controller %2. The game may erase saves or format the card."))
            .arg(player.cards[player.cardRiskPort - 1]).arg(player.cardRiskPort)
        : ""
    readonly property bool primaryMissing: (player.missingGamepads & 1) !== 0
    readonly property string reconnectHint: qsTr("To reconnect gamepad 1, hold Back and press the bottom face button on the returning gamepad.")
    readonly property bool fullscreen: visibility === Window.FullScreen
    readonly property real inset: width < 640 ? 2 * Theme.space : 4 * Theme.space
    property int windowedVisibility: Window.Windowed
    property bool closeAfterReturn: false
    property bool focusRestorePending: false
    property Item focusRestoreTarget: null
    property bool gameSetupOpen: false
    property string setupFeedback: ""
    readonly property string setupValues: JSON.stringify([player.pauseOnDisconnect, player.requestedMemoryMiB, player.presence, player.requestedPaks,
                                                         player.sessionPorts, player.sessionPaks])
    onSetupValuesChanged: setupFeedback = ""

    // Activate on release, like Space. Opening a picker on press could
    // send held-key repeats to its default action.
    // A pause action in a Flow, which never narrows its items: a label
    // wider than the row wraps instead of leaving the window.
    component FlowAction: ActionButton {
        width: parent ? Math.min(implicitWidth, parent.width) : implicitWidth
    }

    component ActionButton: PlayerButton {
        id: actionButton
        property int heldEnter: 0
        down: pressed || heldEnter !== 0
        onActiveFocusChanged: if (!activeFocus) heldEnter = 0
        onEnabledChanged: if (!enabled) heldEnter = 0
        function releaseEnter(key: int) {
            if (heldEnter === key) {
                heldEnter = 0
                click()
            }
        }
        Keys.onPressed: event => {
            if (event.key !== Qt.Key_Return && event.key !== Qt.Key_Enter)
                return
            event.accepted = true
            if (!event.isAutoRepeat && actionButton.activeFocus
                    && (event.modifiers === Qt.NoModifier || event.modifiers === Qt.KeypadModifier))
                actionButton.heldEnter = event.key
        }
        Keys.onReleased: event => {
            if (event.key !== Qt.Key_Return && event.key !== Qt.Key_Enter)
                return
            event.accepted = true
            if (!event.isAutoRepeat)
                actionButton.releaseEnter(event.key)
        }
    }

    component SetupToggle: Basic.CheckBox {
        id: toggle
        Layout.fillWidth: true
        Layout.minimumWidth: 0
        enabled: window.canOpen
        contentItem: Basic.Label {
            leftPadding: toggle.mirrored ? 0 : toggle.indicator.width + toggle.spacing
            rightPadding: toggle.mirrored ? toggle.indicator.width + toggle.spacing : 0
            text: toggle.text
            font: toggle.font
            color: Theme.text
            verticalAlignment: Text.AlignVCenter
            wrapMode: Text.Wrap
        }
    }

    component SetupChoice: Basic.ComboBox {
        id: field
        Layout.fillWidth: true
        Layout.minimumWidth: 0
        palette.light: Theme.selection
        // Basic paints a pressed popup row with midlight but keeps its
        // highlightedText, so high contrast presses on the selection color.
        palette.midlight: Theme.highContrast ? Theme.selection : Theme.hover
        palette.button: Theme.raised
        palette.buttonText: Theme.text
        palette.dark: Theme.secondary
        palette.mid: Theme.controlLine
        palette.highlight: Theme.selection
        palette.highlightedText: Theme.selectionText
        textRole: "label"
        valueRole: "choice"
        background: Rectangle {
            implicitHeight: 42
            color: field.down ? Theme.hover : Theme.raised
            border.color: field.visualFocus ? Theme.focusRing : Theme.controlLine
            border.width: field.visualFocus ? 2 : 1
            radius: Theme.corner
        }
    }

    component PortSetup: ColumnLayout {
        id: selector
        required property int port
        required property PlayerModel player
        property alias mode: presenceChoice
        property alias control: pakChoice
        Layout.fillWidth: true
        Layout.minimumWidth: 0
        Layout.bottomMargin: Theme.space
        spacing: Theme.space
        Basic.Label {
            Layout.fillWidth: true
            color: Theme.text
            text: qsTr("Controller %1").arg(selector.port + 1)
            wrapMode: Text.WordWrap
        }
        GridLayout {
            Layout.fillWidth: true
            columns: width >= 32 * selectorFont.height ? 2 : 1
            columnSpacing: Theme.space
            rowSpacing: Theme.space
            FontMetrics { id: selectorFont; font: presenceChoice.font }
            SetupChoice {
                id: presenceChoice
                objectName: "controllerPresence" + (selector.port + 1)
                Accessible.name: qsTr("Controller %1 connection").arg(selector.port + 1)
                model: [
                    {label: qsTr("Auto"), choice: PlayerModel.Auto},
                    {label: qsTr("Connected"), choice: PlayerModel.Connected},
                    {label: qsTr("Empty"), choice: PlayerModel.Empty}
                ]
                currentValue: selector.player.presence[selector.port]
                onActivated: index => selector.player.setPresence(selector.port, valueAt(index))
            }
            SetupChoice {
                id: pakChoice
                objectName: "controllerPakChoice" + (selector.port + 1)
                Accessible.name: qsTr("Controller %1 accessory").arg(selector.port + 1)
                enabled: presenceChoice.currentValue !== PlayerModel.Empty
                model: [
                    {label: qsTr("Auto"), choice: PlayerModel.AutoPak},
                    {label: qsTr("No accessory"), choice: PlayerModel.NoPak},
                    {label: qsTr("Controller Pak"), choice: PlayerModel.ControllerPak},
                    {label: qsTr("Rumble Pak"), choice: PlayerModel.RumblePak}
                ]
                currentValue: presenceChoice.currentValue === PlayerModel.Empty ? PlayerModel.NoPak : selector.player.requestedPaks[selector.port]
                onActivated: index => selector.player.setRequestedPak(selector.port, valueAt(index))
            }
        }
    }

    function toggleFullscreen() {
        if (fullscreen) {
            window.visibility = windowedVisibility
        } else {
            windowedVisibility = window.visibility
            showFullScreen()
        }
    }

    function requestFocusRestore() {
        focusRestorePending = true
        Qt.callLater(window.restoreFocus)
    }

    function restoreFocus() {
        if (!focusRestorePending || !gameView.windowFocused || pickingFile || pauseCovered
            || archiveDialog.visible || recoveryConfirmDialog.visible || busy)
            return
        const preferred = focusRestoreTarget
        const target = preferred && preferred.visible && preferred.enabled ? preferred
            : home ? openButton : !paused ? gameView
            : resumeButton.visible ? resumeButton : returnButton
        if (!target.visible || !target.enabled)
            return
        target.forceActiveFocus(Qt.ShortcutFocusReason)
        if (target.activeFocus) {
            focusRestorePending = false
            focusRestoreTarget = null
            if (openError.announcementPending)
                Qt.callLater(openError.announceProblem)
        }
    }

    function navigateActions(command, buttons) {
        const actions = buttons.filter(button => button.visible && button.enabled)
        const index = actions.indexOf(window.activeFocusItem)
        if (command === PlayerModel.ActivateControl) {
            if (index >= 0)
                actions[index].click()
        } else if (actions.length > 0) {
            const next = command === PlayerModel.NextControl ? index + 1
                : index < 0 ? actions.length - 1 : index - 1
            actions[(next + actions.length) % actions.length].forceActiveFocus(Qt.TabFocusReason)
        }
    }

    function revealScrollItem(viewport, item) {
        const top = item.mapToItem(viewport.contentItem, 0, 0).y - 4
        const bottom = top + item.height + 8
        if (top < viewport.contentY)
            viewport.contentY = Math.max(0, top)
        else if (bottom > viewport.contentY + viewport.height)
            viewport.contentY = Math.max(0, Math.min(viewport.contentHeight - viewport.height, bottom - viewport.height))
    }

    onActiveFocusItemChanged: {
        if (focusRestorePending)
            Qt.callLater(window.restoreFocus)
        if (pauseDialog.opened)
            Qt.callLater(pauseDialog.revealFocusedAction)
        if (home)
            Qt.callLater(homeView.revealFocusedAction)
    }
    Component.onCompleted: requestFocusRestore()

    function completeClose() {
        if (!closeAfterReturn || busy)
            return
        if (home) {
            closeAfterReturn = false
            // Keep a failed or unconfirmed publication visible, even if
            // close was requested while the worker held the writer.
            if (!player.recoveryFailed)
                close()
        } else if (player.returnFailed || player.saveProgramming) {
            closeAfterReturn = false
        } else {
            player.endSession()
        }
    }

    onClosing: function(event) {
        if (home && !busy)
            return
        event.accepted = false
        if (saveCopyPicker.visible) {
            saveCopyPicker.reject()
            return
        }
        closeAfterReturn = true
        if (player.pending === PlayerModel.Opening || player.pending === PlayerModel.Choosing
            || player.pending === PlayerModel.ConfirmingRecovery) {
            player.cancelOpen()
        } else if (!busy) {
            player.endSession()
            Qt.callLater(window.completeClose)
        }
    }

    Connections {
        target: player
        function onQuitRequested() { window.close() }
        function onOpenRequested() {
            openError.scheduleAnnouncement()
        }
        function onPhaseChanged() {
            if (!window.paused && saveCopyPicker.visible)
                saveCopyPicker.reject()
            copyButton.invalidFolder = false
            if (pakDialog.visible && player.phase !== PlayerModel.Paused)
                pakDialog.close()
            if (gamepadDialog.visible && player.phase !== PlayerModel.Paused)
                gamepadDialog.close()
            if (toggleDialog.visible && player.phase !== PlayerModel.Paused)
                toggleDialog.close()
            if (window.home && window.fullscreen)
                window.toggleFullscreen()
            // A target chosen in the previous phase is no longer the next
            // control, even if restoreFocus() couldn't use it yet.
            window.focusRestoreTarget = null
            window.requestFocusRestore()
            Qt.callLater(window.completeClose)
        }
        function onPendingChanged() {
            // When the pause dialog closes, Qt focuses the item last focused
            // in the window content. Park that focus while the session ends,
            // so screen readers don't announce Gameplay on the way Home.
            if (player.pending === PlayerModel.Returning && window.paused)
                focusParking.focus = true
            if (player.pending === PlayerModel.Choosing)
                archiveDialog.open()
            else if (archiveDialog.visible)
                archiveDialog.close()
            if (player.pending === PlayerModel.ConfirmingRecovery) {
                // Close may have been requested while the worker checked
                // the save. A newly available choice is still cancellable.
                if (window.closeAfterReturn)
                    Qt.callLater(player.cancelOpen)
                else
                    Qt.callLater(recoveryConfirmDialog.openIfPending)
            } else if (recoveryConfirmDialog.visible)
                recoveryConfirmDialog.close()
            if (!window.busy) {
                // A cancelled game open returns Home without an error. Let
                // the worker decide whether Cancel beat a failure or launch.
                if (gamePicker.opener && window.home && !window.player.problem)
                    window.focusRestoreTarget = gamePicker.opener
                gamePicker.opener = null
                window.requestFocusRestore()
                Qt.callLater(window.completeClose)
            }
        }
        function onStatusChanged() {
            Qt.callLater(window.completeClose)
        }
        function onControllerCommand(command) {
            if (!gameView.windowFocused || saveCopyPicker.visible)
                return
            if (player.pending === PlayerModel.Choosing && archiveDialog.opened) {
                archiveDialog.controllerCommand(command)
                return
            }
            if (player.pending === PlayerModel.ConfirmingRecovery && recoveryConfirmDialog.opened) {
                recoveryConfirmDialog.controllerCommand(command)
                return
            }
            if (window.busy)
                return
            if (cardFormatDialog.visible) {
                if (command === PlayerModel.TogglePause)
                    cardFormatDialog.close()
                else
                    window.navigateActions(command, [stayPausedButton, resumeAtCardRiskButton])
                return
            }
            if (gamepadDialog.visible) {
                if (command === PlayerModel.TogglePause)
                    gamepadDialog.goBack()
                else
                    window.navigateActions(command, gamepadDialog.actions())
                return
            }
            const menu = keyboardDialog.visible ? keyboardDialog : toggleDialog.visible ? toggleDialog
                : controllerDialog.visible ? controllerDialog
                : pakDialog.visible ? pakDialog : progressDialog.visible ? progressDialog : null
            if (menu) {
                if (command === PlayerModel.TogglePause) {
                    if (menu === progressDialog)
                        progressDialog.goBack()
                    else
                        menu.close()
                } else {
                    window.navigateActions(command, menu === keyboardDialog ? keyboardDialog.actions()
                        : menu === toggleDialog ? toggleDialog.actions()
                        : menu === controllerDialog ? controllerDialog.actions()
                        : menu === pakDialog ? pakDialog.actions() : progressDialog.actions())
                }
                return
            }
            if (reportDialog.visible) {
                if (reportPicker.visible)
                    return
                if (command === PlayerModel.TogglePause)
                    reportDialog.close()
                else
                    window.navigateActions(command, [reportCloseButton, reportSaveButton])
                return
            }
            if (command === PlayerModel.TogglePause) {
                if (player.phase === PlayerModel.Playing)
                    player.pause()
                else if (player.phase === PlayerModel.Paused && !player.cardRiskPort)
                    player.resume()
                return
            }
            if (!window.paused || !pauseDialog.opened)
                return
            window.navigateActions(command, pauseDialog.actions())
            if (command === PlayerModel.ActivateControl && reportDialog.opened)
                reportCloseButton.forceActiveFocus(Qt.TabFocusReason)
        }

    }

    FileDialog {
        id: cardPicker
        objectName: "cardPicker"
        title: qsTr("Copy a Controller Pak, or the cards in a Mupen64Plus .mpk or RetroArch .srm, to free slots")
        acceptLabel: qsTr("Copy to free slot")
        nameFilters: [qsTr("Controller Paks and previous cards") + " (*.mpk *.MPK *.srm *.SRM pinch64-*.raw)", qsTr("All files") + " (*)"]
        onAccepted: window.setupFeedback = window.player.importCard(selectedFile)
        onVisibleChanged: if (!visible) {
            window.focusRestoreTarget = importCardButton
            window.requestFocusRestore()
        }
    }

    FileDialog {
        id: restoreCardPicker
        objectName: "restoreCardPicker"
        title: qsTr("Choose a Controller Pak from Copy saves or this profile’s history")
        currentFolder: window.player.profileCardFolder
        nameFilters: [qsTr("Controller Pak copies") + " (*.mpk pinch64-*.raw)"]
        acceptLabel: qsTr("Review restore")
        onAccepted: {
            if (!window.player.recoverCard(selectedFile)) {
                window.setupFeedback = qsTr("Choose a local card from Copy saves or this profile’s history.")
                window.focusRestoreTarget = restoreCardButton
            }
            window.requestFocusRestore()
        }
        onRejected: {
            window.focusRestoreTarget = restoreCardButton
            window.requestFocusRestore()
        }
    }

    FileDialog {
        id: recoveryPicker
        objectName: "recoveryPicker"
        title: qsTr("Choose a copied .sav, a previous .raw, or a save from Mupen64Plus, Project64 or RetroArch")
        // Keep the extensions in step with foreign_profile in progress.rs.
        nameFilters: [qsTr("Cartridge saves") + " (*.sav *.raw *.eep *.sra *.fla *.srm *.EEP *.SRA *.FLA *.SRM)"]
        onAccepted: recoveryGamePicker.open()
        onRejected: {
            window.focusRestoreTarget = importSaveButton
            window.requestFocusRestore()
        }
    }

    FileDialog {
        id: recoveryGamePicker
        objectName: "recoveryGamePicker"
        title: qsTr("Choose the matching game for the save")
        nameFilters: gamePicker.nameFilters
        acceptLabel: qsTr("Import save")
        onAccepted: {
            if (!window.player.recoverSave(selectedFile, recoveryPicker.selectedFile))
                window.setupFeedback = qsTr("Choose a local save copy and game.")
            window.requestFocusRestore()
        }
        onRejected: {
            window.focusRestoreTarget = importSaveButton
            window.requestFocusRestore()
        }
    }

    FileDialog {
        id: gamePicker
        objectName: "gamePicker"
        // The invoking button also identifies the requested mode. Keep it
        // through ZIP selection, but never reuse it for a drop or startup open.
        property Item opener: null
        function choose(button) {
            opener = button
            open()
        }
        title: opener === openBufferedButton ? qsTr("Open homebrew with buffered EEPROM")
            : opener === openPausedButton ? qsTr("Open a game paused") : qsTr("Open an N64 game")
        nameFilters: [qsTr("N64 games") + " (*.z64 *.v64 *.n64 *.zip *.Z64 *.V64 *.N64 *.ZIP)", qsTr("All files") + " (*)"]
        onAccepted: {
            if (opener === openBufferedButton)
                window.player.openBuffered(selectedFile)
            else if (opener === openPausedButton)
                window.player.openPaused(selectedFile)
            else if (opener === openButton)
                window.player.openGame(selectedFile)
            if (!window.busy)
                opener = null
            window.requestFocusRestore()
        }
        onRejected: {
            window.focusRestoreTarget = opener
            opener = null
            window.requestFocusRestore()
        }
        onVisibleChanged: if (!visible) window.requestFocusRestore()
    }

    Basic.Dialog {
        id: archiveDialog
        objectName: "archiveDialog"
        parent: Overlay.overlay
        palette: window.contentItem.palette
        anchors.centerIn: parent
        width: Math.min(window.width - 2 * window.inset, 580)
        height: Math.min(implicitHeight, window.height - 2 * window.inset)
        modal: true
        focus: true
        title: window.player.selectingSave ? qsTr("Choose the matching game for the save") : qsTr("Choose a game from the ZIP")
        closePolicy: Popup.CloseOnEscape
        onOpened: {
            archiveList.currentIndex = -1
            archiveList.forceActiveFocus()
        }
        onRejected: {
            if (window.player.selectingSave)
                window.focusRestoreTarget = importSaveButton
            player.cancelOpen()
        }
        onClosed: {
            if (player.pending === PlayerModel.Choosing)
                player.cancelOpen()
            window.requestFocusRestore()
        }
        background: Rectangle {
            color: Theme.surface
            border.color: Theme.controlLine
            radius: 2 * Theme.corner
        }

        function controllerCommand(command) {
            if (command === PlayerModel.TogglePause) {
                reject()
            } else if (command === PlayerModel.ActivateControl) {
                if (archiveList.currentIndex >= 0)
                    player.selectGame(archiveList.currentIndex)
            } else if (command === PlayerModel.NextControl || command === PlayerModel.PreviousControl) {
                archiveList.navigate(command === PlayerModel.NextControl)
            }
        }

        contentItem: ListView {
            id: archiveList
            readonly property real rowWidth: width - archiveScroll.width
            objectName: "archiveGames"
            implicitHeight: Math.min(window.height * 0.45, contentHeight)
            clip: true
            model: player.archiveGames
            keyNavigationEnabled: true
            boundsBehavior: Flickable.StopAtBounds
            ScrollBar.vertical: ScrollBar { id: archiveScroll }
            Accessible.name: qsTr("Games in the ZIP")
            highlightMoveDuration: 0
            Keys.onDownPressed: navigate(true)
            Keys.onUpPressed: navigate(false)

            function selectRow(row: int) {
                const first = currentIndex < 0 && row === 0
                currentIndex = row
                // Qt can focus the first delegate before it is selected.
                // In that case a screen reader receives no new focus event.
                if (first && currentItem)
                    Accessible.announce(qsTr("Selected %1").arg(currentItem.Accessible.name), Accessible.Polite)
            }

            function navigate(forward: bool) {
                if (!count)
                    return
                // Read a tall selected name to its end before leaving it.
                // Half a viewport of overlap keeps wrapped lines in context.
                if (currentItem && currentItem.height > height) {
                    const top = currentItem.y
                    const bottom = top + currentItem.height - height
                    if (forward && contentY < bottom - 0.5) {
                        contentY = Math.max(top, Math.min(bottom, contentY + height / 2))
                        return
                    }
                    if (!forward && contentY > top + 0.5) {
                        contentY = Math.min(bottom, Math.max(top, contentY - height / 2))
                        return
                    }
                }
                if (currentIndex === (forward ? count - 1 : 0))
                    return
                if (currentIndex < 0)
                    selectRow(forward ? 0 : count - 1)
                else if (forward)
                    incrementCurrentIndex()
                else
                    decrementCurrentIndex()
                if (currentItem && currentItem.height > height)
                    positionViewAtIndex(currentIndex, forward ? ListView.Beginning : ListView.End)
                else
                    positionViewAtIndex(currentIndex, ListView.Contain)
            }

            delegate: ItemDelegate {
                id: archiveRow
                required property int index
                required property string modelData
                width: archiveList.rowWidth
                implicitHeight: Math.max(42, implicitContentHeight + topPadding + bottomPadding)
                text: qsTr("%1. %2").arg(index + 1).arg(modelData)
                highlighted: ListView.isCurrentItem
                // Only visible delegates may exist. Use the whole model for position.
                Accessible.name: qsTr("%1 of %2. %3").arg(index + 1).arg(archiveRow.ListView.view.count).arg(modelData)
                Accessible.selectable: true
                Accessible.selected: highlighted
                onClicked: archiveList.selectRow(index)
                onDoubleClicked: player.selectGame(index)
                // Some platform themes consume Return in the focused delegate
                // before the list can handle it.
                Keys.onReturnPressed: event => { if (!event.isAutoRepeat && highlighted) player.selectGame(index) }
                Keys.onEnterPressed: event => { if (!event.isAutoRepeat && highlighted) player.selectGame(index) }
                contentItem: Label {
                    // The delegate already names the choice. Exposing this label
                    // also makes screen readers read unrelated rows as dialog text.
                    Accessible.ignored: true
                    text: archiveRow.text
                    color: archiveRow.highlighted ? Theme.selectionText : Theme.text
                    font.weight: Font.Medium
                    textFormat: Text.PlainText
                    // Revisions can differ only in the middle of the path.
                    wrapMode: Text.Wrap
                    verticalAlignment: Text.AlignVCenter
                }
                background: Rectangle {
                    radius: Theme.corner
                    color: archiveRow.highlighted ? Theme.selection : archiveRow.hovered ? Theme.hover : "transparent"
                    border.color: archiveRow.highlighted ? Theme.controlLine : "transparent"
                }
            }
        }

        footer: ColumnLayout {
            spacing: 0
            Label {
                Layout.fillWidth: true
                Layout.leftMargin: Theme.space
                Layout.rightMargin: Theme.space
                visible: player.controllerPauseAvailable
                text: qsTr("D-pad to choose · Bottom face button to confirm · Back to cancel")
                color: Theme.secondary
                wrapMode: Text.WordWrap
            }
            DialogButtonBox {
                Layout.fillWidth: true
                alignment: Qt.AlignRight
                PlayerButton {
                    text: qsTr("Cancel")
                    DialogButtonBox.buttonRole: DialogButtonBox.ActionRole
                    onClicked: archiveDialog.reject()
                }
                PlayerButton {
                    objectName: "openArchiveGame"
                    text: window.player.selectingSave ? qsTr("Import save") : qsTr("Open game")
                    primary: true
                    enabled: archiveList.currentIndex >= 0
                    DialogButtonBox.buttonRole: DialogButtonBox.ActionRole
                    onClicked: player.selectGame(archiveList.currentIndex)
                }
            }
        }
    }

    Basic.Dialog {
        id: recoveryConfirmDialog
        objectName: "recoveryConfirmDialog"
        readonly property bool restoringCard: window.player.recoveringCard
        readonly property string decisionDescription: recoveryTarget.text + "\n" + recoveryConfirmationWarning.text
        parent: Overlay.overlay
        palette: window.contentItem.palette
        anchors.centerIn: parent
        width: Math.min(580, window.width - 4 * Theme.space)
        height: Math.min(implicitHeight, window.height - 4 * Theme.space)
        title: restoringCard ? qsTr("Restore previous card?") : qsTr("Replace cartridge save?")
        modal: true
        focus: true
        closePolicy: Popup.CloseOnEscape
        // The worker poll notifies pending before the resolved card name
        // and warning. Let those bindings settle before Cancel gains focus.
        function openIfPending() {
            if (window.player.pending === PlayerModel.ConfirmingRecovery && !window.closeAfterReturn)
                open()
        }
        onAboutToShow: recoveryConfirmationGuard.start()
        onOpened: {
            recoveryDetails.viewport.contentY = 0
            cancelRecoveryButton.forceActiveFocus(Qt.TabFocusReason)
        }
        onClosed: {
            recoveryConfirmationGuard.stop()
            if (window.player.pending === PlayerModel.ConfirmingRecovery) {
                window.focusRestoreTarget = restoringCard ? restoreCardButton : importSaveButton
                window.player.cancelOpen()
            }
            window.requestFocusRestore()
        }

        function controllerCommand(command) {
            if (command === PlayerModel.TogglePause)
                close()
            else if (command === PlayerModel.ScrollUp || command === PlayerModel.ScrollDown)
                recoveryDetails.scrollPage(command === PlayerModel.ScrollUp ? -1 : 1)
            else
                window.navigateActions(command, [cancelRecoveryButton, replaceRecoveryButton])
        }

        // Block a double-click or queued activation from the selection.
        ConfirmationTimer {
            id: recoveryConfirmationGuard
            interval: Application.styleHints.mouseDoubleClickInterval
            singleShot: true
            timerType: Qt.PreciseTimer
        }

        Overlay.modal: Rectangle { color: "#9e100d15" }
        background: Rectangle {
            color: Theme.surface
            border.color: Theme.controlLine
            radius: 2 * Theme.corner
        }
        contentItem: ScrollView {
            id: recoveryDetails
            objectName: "recoveryDetails"
            function scrollPage(direction) {
                const end = Math.max(0, viewport.contentHeight - viewport.height)
                viewport.contentY = Math.max(0, Math.min(end, viewport.contentY + direction * viewport.height * 0.75))
            }
            readonly property Flickable viewport: contentItem as Flickable
            clip: true
            implicitHeight: contentHeight
            contentWidth: availableWidth
            contentHeight: recoveryDetailsContent.implicitHeight
            ScrollBar.vertical.policy: contentHeight > availableHeight ? Basic.ScrollBar.AlwaysOn : Basic.ScrollBar.AsNeeded
            ScrollBar.horizontal.policy: ScrollBar.AlwaysOff

            ColumnLayout {
                id: recoveryDetailsContent
                // Leave the wider margin on the scroll bar's side.
                x: recoveryDetails.mirrored ? 1.5 * Theme.space : Theme.space / 2
                width: recoveryDetails.contentWidth - 2 * Theme.space
                spacing: Theme.space
                Basic.Label {
                    id: recoveryTarget
                    objectName: recoveryConfirmDialog.restoringCard ? "recoveryConfirmationCard" : "recoveryConfirmationGame"
                    Layout.fillWidth: true
                    text: recoveryConfirmDialog.restoringCard ? window.player.recoveryCardName
                        : qsTr("Game\n%1").arg(window.player.gameName)
                    textFormat: Text.PlainText
                    color: Theme.text
                    wrapMode: Text.Wrap
                }
                Basic.Label {
                    id: recoveryConfirmationWarning
                    objectName: "recoveryConfirmationWarning"
                    Layout.fillWidth: true
                    text: window.player.restoringMissingCard
                        ? qsTr("This card is missing. Pinch64 will restore the whole card at the path below. Your selected copy and previous versions stay in place.")
                        : window.player.restoringIncomplete && !recoveryConfirmDialog.restoringCard
                        ? qsTr("The stored cartridge save is incomplete. Pinch64 will keep its remaining bytes in the save’s history folder before restoring your selected copy. Your selected copy stays in place.")
                        : window.player.restoringIncomplete
                        ? qsTr("The stored card is incomplete. Pinch64 will keep its remaining bytes in the card’s history folder before restoring the whole card for all games. Your selected copy stays in place.")
                        : recoveryConfirmDialog.restoringCard
                        ? qsTr("This restores the entire Controller Pak, including saves for every game on it. If the copies differ, Pinch64 will keep the stored card as a previous copy. Your selected copy stays in place.")
                        : qsTr("If the saves differ, Pinch64 keeps the stored save in history. This import leaves your selected copy in place. Later saves can remove files from history.\n\nTo keep both, cancel now. Use Open paused… for this game, then Copy saves… before importing. After importing a .raw from history, use Open paused… and Copy saves… again before playing.")
                    color: Theme.text
                    wrapMode: Text.Wrap
                    Accessible.role: Accessible.Paragraph
                }
                Basic.Label {
                    objectName: "recoveryConfirmationSource"
                    Layout.fillWidth: true
                    text: recoveryConfirmDialog.restoringCard
                        ? qsTr("Selected card copy\n%1").arg(window.player.recoverySourcePath)
                        : window.player.recoveringForeignSave
                        ? qsTr("Selected save from another emulator, converted for this game\n%1").arg(window.player.recoverySourcePath)
                        : qsTr("Selected save copy\n%1").arg(window.player.recoverySourcePath)
                    textFormat: Text.PlainText
                    color: Theme.text
                    wrapMode: Text.Wrap
                }
                Basic.Label {
                    objectName: "recoveryConfirmationDestination"
                    Layout.fillWidth: true
                    text: window.player.restoringMissingCard
                        ? qsTr("Missing Controller Pak\n%1").arg(window.player.recoveryDestinationPath)
                        : window.player.restoringIncomplete && !recoveryConfirmDialog.restoringCard
                        ? qsTr("Incomplete cartridge save\n%1").arg(window.player.recoveryDestinationPath)
                        : window.player.restoringIncomplete
                        ? qsTr("Incomplete Controller Pak\n%1").arg(window.player.recoveryDestinationPath)
                        : recoveryConfirmDialog.restoringCard
                        ? qsTr("Stored Controller Pak\n%1").arg(window.player.recoveryDestinationPath)
                        : qsTr("Stored cartridge save\n%1").arg(window.player.recoveryDestinationPath)
                    textFormat: Text.PlainText
                    color: Theme.text
                    wrapMode: Text.Wrap
                }
            }
        }

        footer: ColumnLayout {
            spacing: Theme.space
            Keys.onUpPressed: recoveryDetails.scrollPage(-1)
            Keys.onDownPressed: recoveryDetails.scrollPage(1)

            Basic.Label {
                Layout.fillWidth: true
                Layout.leftMargin: 2 * Theme.space
                Layout.rightMargin: 2 * Theme.space
                visible: window.player.controllerPauseAvailable
                text: qsTr("Up/down to scroll · Left/right to choose · Back to cancel")
                color: Theme.secondary
                wrapMode: Text.WordWrap
            }
            RowLayout {
                Layout.fillWidth: true
                Layout.leftMargin: 2 * Theme.space
                Layout.rightMargin: 2 * Theme.space
                Layout.bottomMargin: 2 * Theme.space
                spacing: Theme.space
                PlayerButton {
                    id: cancelRecoveryButton
                    objectName: "cancelRecoveryButton"
                    Layout.fillWidth: true
                    Layout.minimumWidth: Math.min(implicitWidth, recoveryConfirmDialog.availableWidth * 0.4)
                    wrapMode: Text.Wrap
                    primary: true
                    text: qsTr("Cancel")
                    Accessible.description: recoveryConfirmDialog.decisionDescription
                    Keys.onReturnPressed: event => { if (!event.isAutoRepeat) click() }
                    Keys.onEnterPressed: event => { if (!event.isAutoRepeat) click() }
                    onClicked: recoveryConfirmDialog.close()
                }
                PlayerButton {
                    id: replaceRecoveryButton
                    objectName: "replaceRecoveryButton"
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    wrapMode: Text.Wrap
                    enabled: recoveryConfirmDialog.opened && window.player.pending === PlayerModel.ConfirmingRecovery
                        && !recoveryConfirmationGuard.active
                    text: recoveryConfirmDialog.restoringCard ? qsTr("Restore whole card") : qsTr("Replace cartridge save")
                    Accessible.description: recoveryConfirmDialog.decisionDescription
                    Keys.onReturnPressed: event => { if (!event.isAutoRepeat) click() }
                    Keys.onEnterPressed: event => { if (!event.isAutoRepeat) click() }
                    Keys.onSpacePressed: event => { event.accepted = event.isAutoRepeat }
                    onClicked: if (enabled) window.player.confirmRecovery()
                }
            }
        }
    }

    FolderDialog {
        id: saveCopyPicker
        objectName: "saveCopyPicker"
        property bool endAfterCopy: false
        // 0 copies for Pinch64; 1–3 export for another emulator.
        property int exportTarget: 0
        property Item invoker: null
        readonly property var emulators: ["", "Mupen64Plus", "Project64", "RetroArch"]
        title: exportTarget > 0 ? qsTr("Choose where to export the cartridge save and installed memory cards for %1").arg(emulators[exportTarget])
            : endAfterCopy ? qsTr("Copy current saves here and end without retrying profile saves")
            : qsTr("Choose where to copy the cartridge save and all installed memory cards")
        acceptLabel: exportTarget > 0 ? qsTr("Export") : endAfterCopy ? qsTr("Copy and end") : qsTr("Copy saves")
        function choose(button, target, end) {
            invoker = button
            exportTarget = target
            endAfterCopy = end
            open()
        }
        onAccepted: {
            window.focusRestoreTarget = invoker
            copyButton.invalidFolder = exportTarget > 0
                ? !window.player.exportSaves(selectedFolder, exportTarget)
                : !window.player.copySaves(selectedFolder, endAfterCopy)
            window.requestFocusRestore()
        }
        onRejected: {
            window.focusRestoreTarget = invoker
            window.requestFocusRestore()
        }
    }

    FileDialog {
        id: reportPicker
        objectName: "reportPicker"
        title: qsTr("Save diagnostics")
        onVisibleChanged: {
            if (!visible && reportDialog.opened)
                reportSaveButton.forceActiveFocus(Qt.TabFocusReason)
        }
        fileMode: FileDialog.SaveFile
        nameFilters: [qsTr("JSON files") + " (*.json)"]
        options: FileDialog.DontConfirmOverwrite
        onAccepted: {
            const result = player.saveDiagnostic(selectedFile, reportDialog.report)
            reportDialog.feedback = result === PlayerModel.ReportSaved ? qsTr("Report saved.")
                : result === PlayerModel.ReportNeedsJson ? qsTr("Use a file name ending in .json.")
                : result === PlayerModel.ReportAlreadyExists ? qsTr("That file already exists. Choose a new name.")
                : qsTr("Report couldn’t be saved. Choose a writable folder and try again.")
            reportDialog.saveFailed = result !== PlayerModel.ReportSaved
        }
    }

    Basic.Dialog {
        id: reportDialog
        parent: Overlay.overlay
        palette: window.contentItem.palette
        objectName: "reportDialog"
        anchors.centerIn: parent
        width: Math.min(580, window.width - 4 * Theme.space)
        height: Math.min(490, window.height - 4 * Theme.space)
        padding: 3 * Theme.space
        topPadding: 2 * Theme.space
        modal: true
        focus: true
        title: qsTr("Diagnostics report")
        property string report: ""
        property string feedback: ""
        property bool saveFailed: false
        property Item invoker: null

        function preview(button) {
            invoker = button
            report = player.diagnosticReport(window)
            feedback = ""
            saveFailed = false
            open()
        }

        onOpened: reportPreview.forceActiveFocus(Qt.OtherFocusReason)
        onClosed: {
            window.focusRestoreTarget = invoker
            window.requestFocusRestore()
            invoker = null
        }

        background: Rectangle {
            color: Theme.surface
            border.color: Theme.controlLine
            radius: 2 * Theme.corner
        }

        contentItem: ColumnLayout {
            spacing: Theme.space
            Label {
                Layout.fillWidth: true
                text: qsTr("This report omits game names, file paths and save data.")
                color: Theme.secondary
                wrapMode: Text.WordWrap
            }
            ScrollView {
                Layout.fillWidth: true
                Layout.fillHeight: true
                contentWidth: availableWidth
                TextArea {
                    id: reportPreview
                    objectName: "reportPreview"
                    text: reportDialog.report
                    readOnly: true
                    selectByMouse: true
                    wrapMode: TextEdit.WrapAnywhere
                    font.family: "monospace"
                    color: Theme.text
                    Accessible.name: qsTr("Report preview")
                    background: Rectangle {
                        color: Theme.background
                        border.color: reportPreview.activeFocus ? Theme.focusRing : Theme.divider
                        radius: Theme.corner
                    }
                }
            }
            Label {
                Layout.fillWidth: true
                visible: text.length > 0
                text: reportDialog.feedback
                color: reportDialog.saveFailed ? Theme.error : Theme.text
                wrapMode: Text.WordWrap
                onTextChanged: if (visible) Accessible.announce(reportDialog.feedback, Accessible.Polite)
            }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                PlayerButton {
                    id: reportCloseButton
                    objectName: "reportCloseButton"
                    text: qsTr("Close")
                    onClicked: reportDialog.close()
                }
                PlayerButton {
                    id: reportSaveButton
                    objectName: "reportSaveButton"
                    text: qsTr("Save report…")
                    primary: true
                    onClicked: {
                        reportDialog.feedback = ""
                        reportPicker.open()
                    }
                }
            }
        }
    }

    ProgressDialog {
        id: progressDialog
        property Item invoker: progressButton
        player: window.player
        revealScrollItem: window.revealScrollItem
        parent: Overlay.overlay
        palette: window.contentItem.palette
        anchors.centerIn: parent
        width: Math.min(510, window.width - 6 * Theme.space)
        height: Math.min(implicitHeight, window.height - 4 * Theme.space)
        onEndConfirmed: copy => {
            if (copy) {
                saveCopyPicker.choose(copyAndEndButton, 0, true)
            } else {
                window.player.endDuringSave()
            }
        }
        onClosed: {
            window.focusRestoreTarget = invoker
            invoker = progressButton
            window.requestFocusRestore()
        }
    }

    KeyboardDialog {
        id: keyboardDialog
        player: window.player
        parent: Overlay.overlay
        palette: window.contentItem.palette
        anchors.centerIn: parent
        width: Math.min(550, window.width - 4 * Theme.space)
        height: Math.min(750, window.height - 4 * Theme.space)
        onClosed: {
            window.focusRestoreTarget = keyboardButton
            window.requestFocusRestore()
        }
    }

    ToggleDialog {
        id: toggleDialog
        player: window.player
        parent: Overlay.overlay
        palette: window.contentItem.palette
        anchors.centerIn: parent
        width: Math.min(550, window.width - 4 * Theme.space)
        height: Math.min(700, window.height - 4 * Theme.space)
        onClosed: {
            window.focusRestoreTarget = toggleButtonsButton
            window.requestFocusRestore()
        }
    }

    GamepadDialog {
        id: gamepadDialog
        player: window.player
        navigateActions: window.navigateActions
        revealScrollItem: window.revealScrollItem
        parent: Overlay.overlay
        palette: window.contentItem.palette
        anchors.centerIn: parent
        width: Math.min(510, window.width - 4 * Theme.space)
        height: Math.min(620, window.height - 4 * Theme.space)
        onClosed: {
            window.focusRestoreTarget = gamepadButtonsButton
            window.requestFocusRestore()
        }
    }

    ControllerDialog {
        id: controllerDialog
        player: window.player
        parent: Overlay.overlay
        palette: window.contentItem.palette
        anchors.centerIn: parent
        width: Math.min(510, window.width - 6 * Theme.space)
        onClosed: {
            window.focusRestoreTarget = controllersButton
            window.requestFocusRestore()
        }
    }

    PakDialog {
        id: pakDialog
        player: window.player
        revealScrollItem: window.revealScrollItem
        parent: Overlay.overlay
        palette: window.contentItem.palette
        anchors.centerIn: parent
        width: Math.min(510, window.width - 6 * Theme.space)
        height: Math.min(implicitHeight, window.height - 4 * Theme.space)
        onClosed: {
            window.focusRestoreTarget = paksButton
            window.requestFocusRestore()
        }
    }

    Basic.Dialog {
        id: cardFormatDialog
        objectName: "cardFormatConfirmDialog"
        readonly property string warning: window.cardFormatWarning
        readonly property bool canConfirm: player.phase === PlayerModel.Paused && !window.busy && warning.length > 0
        parent: Overlay.overlay
        palette: window.contentItem.palette
        anchors.centerIn: parent
        width: Math.min(450, window.width - 4 * Theme.space)
        height: Math.min(implicitHeight, window.height - 4 * Theme.space)
        title: qsTr("Controller Pak")
        padding: 2 * Theme.space
        verticalPadding: Theme.space
        modal: true
        focus: true
        closePolicy: Popup.CloseOnEscape
        onOpened: stayPausedButton.forceActiveFocus(Qt.TabFocusReason)
        onClosed: {
            cardFormatConfirmationGuard.stop()
            window.requestFocusRestore()
        }
        onWarningChanged: if (visible) close()
        onCanConfirmChanged: if (visible && !canConfirm) close()

        // A queued activation or double-click on the opening button must not confirm.
        ConfirmationTimer {
            id: cardFormatConfirmationGuard
            interval: Application.styleHints.mouseDoubleClickInterval
            singleShot: true
            timerType: Qt.PreciseTimer
        }

        Overlay.modal: Rectangle { color: "#9e100d15" }
        background: Rectangle {
            color: Theme.surface
            border.color: Theme.controlLine
            radius: 2 * Theme.corner
        }
        contentItem: ScrollView {
            id: riskScroll
            contentWidth: availableWidth
            contentHeight: riskContent.implicitHeight + 2 * riskContent.y
            clip: true

            function revealChoice() {
                if (stayPausedButton.activeFocus) {
                    // Return to the warning, keeping the safe choice in view.
                    contentItem.contentY = 0
                    window.revealScrollItem(contentItem, stayPausedButton)
                } else if (resumeAtCardRiskButton.activeFocus)
                    window.revealScrollItem(contentItem, resumeAtCardRiskButton)
            }

            onAvailableHeightChanged: Qt.callLater(revealChoice)
            onContentHeightChanged: Qt.callLater(revealChoice)
            ColumnLayout {
                id: riskContent
                x: 4
                y: x
                width: riskScroll.contentWidth - 2 * x
                spacing: Theme.space
                Label {
                    Layout.fillWidth: true
                    objectName: "cardConfirmationWarning"
                    text: cardFormatDialog.warning
                    color: Theme.error
                    wrapMode: Text.Wrap
                    Accessible.role: Accessible.Paragraph
                }
                PlayerButton {
                    id: stayPausedButton
                    objectName: "stayPausedButton"
                    Layout.minimumWidth: 0
                    wrapMode: Text.Wrap
                    onActiveFocusChanged: if (activeFocus) riskScroll.revealChoice()
                    Layout.fillWidth: true
                    primary: true
                    text: qsTr("Stay paused")
                    Accessible.description: cardFormatDialog.warning
                    onClicked: cardFormatDialog.close()
                }
                PlayerButton {
                    id: resumeAtCardRiskButton
                    objectName: "resumeAtCardRiskButton"
                    Layout.minimumWidth: 0
                    wrapMode: Text.Wrap
                    onActiveFocusChanged: if (activeFocus) riskScroll.revealChoice()
                    Layout.fillWidth: true
                    enabled: cardFormatDialog.opened && cardFormatDialog.canConfirm && !cardFormatConfirmationGuard.active
                    text: qsTr("Resume and risk erasing saves")
                    Accessible.description: cardFormatDialog.warning
                    onClicked: {
                        if (enabled) {
                            cardFormatDialog.close()
                            player.resume()
                        }
                    }
                }
            }
        }
    }

    Shortcut {
        sequences: [StandardKey.Open]
        enabled: window.canOpen
        onActivated: gamePicker.choose(openButton)
    }
    Shortcut {
        sequence: "Escape"
        autoRepeat: false
        enabled: (player.phase === PlayerModel.Playing && !window.busy) || player.pending === PlayerModel.Opening
        onActivated: {
            if (player.pending === PlayerModel.Opening)
                player.cancelOpen()
            else
                player.pause()
        }
    }
    Shortcut {
        sequence: "F11"
        enabled: !window.home && !window.pauseCovered
        onActivated: window.toggleFullscreen()
    }

    header: Rectangle {
        visible: window.home || !window.fullscreen || window.paused
        implicitHeight: visible ? toolbar.implicitHeight + 2 * Theme.space : 0
        color: Theme.header

        Rectangle {
            anchors.bottom: parent.bottom
            width: parent.width
            height: 1
            color: Theme.divider
        }

        RowLayout {
            id: toolbar
            anchors.fill: parent
            anchors.leftMargin: window.inset
            anchors.rightMargin: window.inset
            spacing: Theme.space

            // Large text or a long translation can leave too little room
            // for every part. The actions stay, the wordmark goes next to
            // last and the game name, which the window title also shows,
            // goes first.
            readonly property real actionsWidth: window.home ? themeButton.implicitWidth
                : window.paused ? 0 : pauseButton.implicitWidth + spacing + fullscreenButton.implicitWidth
            readonly property real brandWidth: wordmarkImage.status === Image.Ready
                ? wordmarkImage.Layout.preferredWidth : wordmarkLabel.implicitWidth
            // The spacer between them adds a second spacing.
            readonly property bool brandFits: brandWidth + 2 * spacing + actionsWidth <= width
            readonly property bool nameFits: !window.home && window.width >= 650 && brandFits
                && width - brandWidth - actionsWidth - 3 * spacing >= 10 * gameLabel.fontInfo.pixelSize

            Image {
                id: wordmarkImage
                source: Theme.dark ? player.darkWordmark : player.lightWordmark
                visible: status === Image.Ready && toolbar.brandFits
                Layout.preferredWidth: 110
                Layout.preferredHeight: 36
                fillMode: Image.PreserveAspectFit
            }
            Label {
                id: wordmarkLabel
                visible: !(Theme.dark ? player.darkWordmark : player.lightWordmark).toString() && toolbar.brandFits
                text: "Pinch64"
                color: Theme.text
                font.family: Theme.titleFamily
                font.pointSize: window.font.pointSize * 1.45
                font.weight: Font.Bold
            }
            Label {
                id: gameLabel
                visible: toolbar.nameFits
                Layout.fillWidth: true
                Layout.leftMargin: Theme.space
                text: player.gameName
                textFormat: Text.PlainText
                color: Theme.secondary
                elide: Text.ElideMiddle
            }
            Item { Layout.fillWidth: true; visible: !toolbar.nameFits }
            PlayerButton {
                id: themeButton
                visible: window.home
                objectName: "themeButton"
                text: Theme.dark ? qsTr("Light theme") : qsTr("Dark theme")
                onClicked: Theme.dark = !Theme.dark
            }
            PlayerButton {
                id: pauseButton
                visible: !window.home && !window.paused
                enabled: !window.busy
                objectName: "pauseButton"
                text: qsTr("Pause")
                Accessible.description: qsTr("Pause gameplay. Keyboard shortcut Escape.")
                onClicked: player.pause()
            }
            PlayerButton {
                id: fullscreenButton
                visible: !window.home && !window.paused
                objectName: "fullscreenButton"
                text: window.fullscreen ? qsTr("Exit fullscreen") : qsTr("Fullscreen")
                Accessible.description: qsTr("Keyboard shortcut F11.")
                onClicked: window.toggleFullscreen()
            }
        }
    }

    // An unannounced place for focus between views. restoreFocus() moves on.
    FocusScope {
        id: focusParking
    }

    Flickable {
        id: homeView
        objectName: "homeView"
        anchors.fill: parent
        visible: window.home
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        contentWidth: width
        contentHeight: homeContent.height
        ScrollBar.vertical: ScrollBar {}
        onHeightChanged: if (window.home) Qt.callLater(revealFocusedAction)
        onContentHeightChanged: if (window.home) Qt.callLater(revealFocusedAction)

        function revealFocusedAction() {
            const focused = window.activeFocusItem
            if (window.home && focused === openButton && recoveryNotice.visible)
                window.revealScrollItem(homeView, recoveryNotice)
            if (window.home && focused === openButton && openError.visible)
                window.revealScrollItem(homeView, openError)
            // Card feedback can wrap after the Flow is laid out or after
            // the file picker returns focus. Keep the action in view too.
            if (window.home && (focused === createCardButton || focused === importCardButton || focused === restoreCardButton)
                    && setupMessage.visible)
                window.revealScrollItem(homeView, setupMessage)
            if (window.home && focused === importSaveButton)
                window.revealScrollItem(homeView, importSaveHint)
            if (window.home && [openButton, gameSetupButton, expansionPak, disconnectPause, slot1.mode, slot1.control, slot2.mode, slot2.control,
                                slot3.mode, slot3.control, slot4.mode, slot4.control, saveSetupButton, resetSetupButton, clearControllerOverridesButton, restoreCardButton, importCardButton, createCardButton, importSaveButton, openPausedButton, openBufferedButton, homeDiagnosticButton].includes(focused))
                window.revealScrollItem(homeView, focused)
        }

        Item {
            id: homeContent
            width: homeView.width
            height: Math.max(homeView.height, welcome.implicitHeight + 2 * window.inset)

            Rectangle {
                id: welcome
                width: Math.min(parent.width - 2 * window.inset, mascot.visible ? 880 : 700)
                height: implicitHeight
                implicitHeight: welcomeContent.implicitHeight + 2 * welcomeContent.anchors.margins
                anchors.centerIn: parent
                radius: 2 * Theme.corner
                color: Theme.surface
                border.color: cartridgeDrop.containsDrag ? Theme.action : Theme.divider

                RowLayout {
                    id: welcomeContent
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.top: parent.top
                    anchors.margins: window.width < 620 ? 3 * Theme.space : 6 * Theme.space
                    spacing: 4 * Theme.space

                    ColumnLayout {
                        Layout.fillWidth: true
                        Layout.minimumWidth: 0
                        spacing: 2 * Theme.space

                        Label {
                            Layout.fillWidth: true
                            text: qsTr("Start with a game.")
                            color: Theme.text
                            font.family: Theme.titleFamily
                            font.pointSize: window.font.pointSize * (window.width < 620 ? 2.15 : 2.85)
                            font.weight: Font.ExtraBold
                            font.letterSpacing: -0.7
                            wrapMode: Text.WordWrap
                            Accessible.role: Accessible.Heading
                        }
                        Label {
                            id: recoveryNotice
                            objectName: "recoveryNotice"
                            textFormat: Text.PlainText
                            Layout.fillWidth: true
                            visible: window.home && !window.busy && text.length > 0
                            text: window.home ? (window.player.recoveryFeedback || window.player.copyFeedback) : ""
                            color: Theme.text
                            wrapMode: Text.Wrap
                            onVisibleChanged: if (visible) Accessible.announce(text, Accessible.Polite)
                        }
                        Label {
                            Layout.fillWidth: true
                            Layout.maximumWidth: 470
                            text: qsTr("Choose an N64 cartridge image or ZIP. Pinch64 handles the setup.")
                            color: Theme.secondary
                            font.pointSize: window.font.pointSize * 1.08
                            lineHeight: 1.18
                            wrapMode: Text.WordWrap
                        }
                        Flow {
                            Layout.fillWidth: true
                            Layout.topMargin: Theme.space
                            spacing: Theme.space
                            ActionButton {
                                id: openButton
                                objectName: "openGameButton"
                                primary: true
                                text: window.player.pending === PlayerModel.Recovering
                                    ? (window.player.recoveringCard ? qsTr("Restoring card…") : qsTr("Importing save…"))
                                    : window.player.pending === PlayerModel.Opening ? (window.player.selectingSave ? qsTr("Checking game…") : qsTr("Opening game…"))
                                    : qsTr("Open game")
                                enabled: window.canOpen
                                onClicked: gamePicker.choose(openButton)
                            }
                            ActionButton {
                                id: gameSetupButton
                                objectName: "gameSetupButton"
                                text: window.gameSetupOpen ? qsTr("Hide game setup") : qsTr("Game setup")
                                enabled: window.canOpen
                                onClicked: window.gameSetupOpen = !window.gameSetupOpen
                            }
                            ActionButton {
                                visible: player.pending === PlayerModel.Opening
                                text: qsTr("Cancel")
                                onClicked: player.cancelOpen()
                            }
                        }
                        Label {
                            id: openError
                            objectName: "openError"
                            property bool announcementPending: false
                            Layout.fillWidth: true
                            visible: !window.busy && player.problem.length > 0
                            text: player.problem
                            textFormat: Text.PlainText
                            color: Theme.error
                            wrapMode: Text.Wrap
                            onVisibleChanged: if (visible) scheduleAnnouncement()
                            function scheduleAnnouncement() {
                                announcementPending = true
                                window.requestFocusRestore()
                            }
                            function announceProblem() {
                                if (!announcementPending || window.busy)
                                    return
                                announcementPending = false
                                // Let the focus announcement precede the recovery message.
                                if (visible)
                                    Accessible.announce(player.problem, Accessible.Polite)
                            }
                        }
                        ActionButton {
                            id: homeDiagnosticButton
                            objectName: "homeDiagnosticButton"
                            text: qsTr("Diagnostics…")
                            visible: openError.visible || (recoveryNotice.visible && player.recoveryFailed)
                            enabled: window.canOpen
                            onClicked: reportDialog.preview(homeDiagnosticButton)
                        }
                        Label {
                            visible: !openError.visible
                            Layout.fillWidth: true
                            text: cartridgeDrop.containsDrag
                                ? qsTr("Drop to open this game")
                                : qsTr("You can also drop a .z64, .v64, .n64, or .zip file here.")
                            color: Theme.secondary
                            wrapMode: Text.WordWrap
                        }
                        ColumnLayout {
                            visible: window.gameSetupOpen
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            spacing: 0
                            Basic.Label {
                                Layout.fillWidth: true
                                text: qsTr("Console memory")
                                color: Theme.text
                                wrapMode: Text.WordWrap
                            }
                            SetupChoice {
                                id: expansionPak
                                objectName: "expansionPak"
                                enabled: window.canOpen
                                Accessible.name: qsTr("Console memory")
                                model: [
                                    {label: qsTr("Auto"), choice: 0},
                                    {label: qsTr("Standard (4 MB)"), choice: 4},
                                    {label: qsTr("Expansion Pak (8 MB)"), choice: 8}
                                ]
                                currentValue: window.player.requestedMemoryMiB
                                onActivated: index => window.player.requestedMemoryMiB = valueAt(index)
                            }
                            Basic.Label {
                                Layout.fillWidth: true
                                text: qsTr("Auto uses 8 MB unless the game declares it does not use the Expansion Pak.")
                                color: Theme.secondary
                                wrapMode: Text.WordWrap
                            }
                            SetupToggle {
                                id: disconnectPause
                                objectName: "disconnectPause"
                                text: qsTr("Pause if the gamepad on port 1 disconnects during solo play")
                                checked: window.player.pauseOnDisconnect
                                onToggled: window.player.pauseOnDisconnect = checked
                            }
                            Basic.Label {
                                Layout.fillWidth: true
                                Layout.bottomMargin: Theme.space
                                color: Theme.secondary
                                wrapMode: Text.WordWrap
                                text: qsTr("Auto uses the keyboard on port 1 and assigned gamepads. Connected keeps a controller present without a gamepad. Empty disconnects the controller and its accessory.")
                            }
                            PortSetup { id: slot1; port: 0; player: window.player; enabled: window.canOpen }
                            PortSetup { id: slot2; port: 1; player: window.player; enabled: window.canOpen }
                            PortSetup { id: slot3; port: 2; player: window.player; enabled: window.canOpen }
                            PortSetup { id: slot4; port: 3; player: window.player; enabled: window.canOpen }
                            Label {
                                Layout.fillWidth: true
                                Layout.topMargin: Theme.space
                                text: qsTr("Home choices take priority in this window. Clear port overrides to use saved connections and Paks for all four ports.")
                                color: Theme.secondary
                                wrapMode: Text.WordWrap
                            }
                            Label {
                                Layout.fillWidth: true
                                visible: window.player.requestedPaks.some(pak => pak !== PlayerModel.NoPak)
                                text: qsTr("Auto uses a verified accessory for the game or leaves the slot empty. Some games have their own save card. Choosing Controller Pak uses the matching numbered card. To move cards, choose Open paused, then Paks. Vibration needs a compatible gamepad.")
                                color: Theme.secondary
                                wrapMode: Text.WordWrap
                            }
                            Flow {
                                Layout.fillWidth: true
                                Layout.topMargin: Theme.space
                                spacing: Theme.space
                                ActionButton {
                                    id: saveSetupButton
                                    objectName: "saveSetupButton"
                                    text: qsTr("Save as defaults")
                                    enabled: window.canOpen && !window.player.setupWarning
                                    onClicked: window.setupFeedback = window.player.saveSetup()
                                }
                                ActionButton {
                                    id: resetSetupButton
                                    objectName: "resetSetupButton"
                                    text: qsTr("Use built-in setup")
                                    enabled: window.canOpen
                                    onClicked: {
                                        window.player.resetSetup()
                                        window.setupFeedback = qsTr("Using built-in setup in this window.")
                                    }
                                }
                                ActionButton {
                                    id: clearControllerOverridesButton
                                    objectName: "clearControllerOverridesButton"
                                    text: qsTr("Clear port overrides")
                                    Accessible.description: qsTr("Discard this window’s connection and Pak choices for all four ports. Use saved game settings and profile defaults.")
                                    enabled: window.canOpen
                                    onClicked: window.setupFeedback = window.player.clearControllerOverrides()
                                        ? qsTr("Controller overrides cleared. Saved game settings apply on next launch.")
                                        : qsTr("Return to Home and try again.")
                                }
                                ActionButton {
                                    id: restoreCardButton
                                    width: Math.min(implicitWidth, parent.width)
                                    wrapMode: Text.Wrap
                                    objectName: "restoreCardButton"
                                    text: qsTr("Restore previous card…")
                                    Accessible.description: qsTr("Choose a .mpk from Copy saves or a .raw from this card’s history. Review the original slot before replacing every save on the card.")
                                    enabled: window.canOpen
                                    onClicked: {
                                        window.setupFeedback = ""
                                        restoreCardPicker.open()
                                    }
                                }
                                ActionButton {
                                    id: importCardButton
                                    width: Math.min(implicitWidth, parent.width)
                                    wrapMode: Text.Wrap
                                    objectName: "importCardButton"
                                    text: qsTr("Import card to free slot…")
                                    Accessible.description: qsTr("Copy a card immediately. The player can use a different free slot. To keep the original slot, choose Restore previous card.")
                                    enabled: window.canOpen
                                    onClicked: {
                                        window.setupFeedback = ""
                                        cardPicker.open()
                                    }
                                }
                                ActionButton {
                                    id: createCardButton
                                    objectName: "createCardButton"
                                    text: qsTr("Create card")
                                    Accessible.description: qsTr("Create a formatted Controller Pak in the first unused slot. Existing cards are kept.")
                                    enabled: window.canOpen
                                    onClicked: window.setupFeedback = window.player.createCard()
                                }
                                Basic.Label {
                                    id: setupMessage
                                    objectName: "setupMessage"
                                    width: parent.width
                                    visible: text.length > 0
                                    text: window.setupFeedback
                                    color: Theme.text
                                    wrapMode: Text.WordWrap
                                    Accessible.role: Accessible.Paragraph
                                    onTextChanged: if (setupMessage.text && window.home) {
                                        Accessible.announce(setupMessage.text, Accessible.Polite)
                                        Qt.callLater(window.revealScrollItem, homeView, setupMessage)
                                    }
                                }
                                Basic.Label {
                                    id: importSaveHint
                                    objectName: "importSaveHint"
                                    width: parent.width
                                    text: qsTr("Cartridge import creates a missing save when you choose the game. It asks before replacing a stored save.")
                                    color: Theme.secondary
                                    wrapMode: Text.WordWrap
                                }
                                ActionButton {
                                    id: importSaveButton
                                    width: Math.min(implicitWidth, parent.width)
                                    wrapMode: Text.Wrap
                                    objectName: "importSaveButton"
                                    text: qsTr("Import cartridge save…")
                                    Accessible.description: qsTr("Choose a completed copy or a previous cartridge save, then the matching game. %1").arg(importSaveHint.text)
                                    enabled: window.canOpen
                                    onClicked: {
                                        window.setupFeedback = ""
                                        recoveryPicker.open()
                                    }
                                }
                                ActionButton {
                                    id: openPausedButton
                                    objectName: "openPausedButton"
                                    text: qsTr("Open paused…")
                                    Accessible.description: qsTr("Copy saves or change Paks before the game starts.")
                                    enabled: window.canOpen
                                    onClicked: gamePicker.choose(openPausedButton)
                                }
                            }
                            Label {
                                Layout.fillWidth: true
                                Layout.topMargin: Theme.space
                                text: qsTr("For homebrew that needs consecutive EEPROM writes, open with buffering. Starts paused so you can copy saves first.")
                                color: Theme.secondary
                                wrapMode: Text.WordWrap
                            }
                            ActionButton {
                                id: openBufferedButton
                                objectName: "openBufferedButton"
                                text: qsTr("Open buffered…")
                                Accessible.description: qsTr("For homebrew that needs consecutive EEPROM writes. Starts paused for this session only.")
                                enabled: window.canOpen
                                onClicked: gamePicker.choose(openBufferedButton)
                            }
                        }
                        Basic.Label {
                            Layout.fillWidth: true
                            visible: window.player.setupWarning.length > 0
                            text: window.player.setupWarning
                            color: Theme.error
                            wrapMode: Text.WordWrap
                        }
                    }
                    Image {
                        id: mascot
                        source: player.mascot
                        visible: window.width >= 750 && status === Image.Ready
                        Layout.preferredWidth: Math.min(210, window.width / 4)
                        Layout.preferredHeight: 240
                        fillMode: Image.PreserveAspectFit
                    }
                }
            }
        }
    }

    CartridgeDrop {
        id: cartridgeDrop
        objectName: "cartridgeDrop"
        anchors.fill: homeView
        player: window.player
        enabled: window.canOpen
    }

    Rectangle {
        anchors.fill: parent
        color: Theme.gameBackdrop
        visible: !window.home

        GameView {
            id: gameView
            objectName: "gameView"
            player: window.player
            anchors.fill: parent
            activeFocusOnTab: true
            onWindowFocusChanged: if (windowFocused) Qt.callLater(window.restoreFocus)
            // XCB can switch away and back while Qt keeps the button focused.
            readonly property ActionButton focusedAction: window.activeFocusItem as ActionButton
            onFocusedActionChanged: if (focusedAction) guardMenuEnter(focusedAction)
            onCancelMenuEnter: if (focusedAction) focusedAction.heldEnter = 0
            onFinishMenuEnter: key => { if (focusedAction) focusedAction.releaseEnter(key) }
            Accessible.name: qsTr("Gameplay")
            Accessible.role: Accessible.Pane
            TapHandler { onTapped: gameView.forceActiveFocus(Qt.MouseFocusReason) }
        }

        Label {
            objectName: "startupNote"
            anchors.centerIn: parent
            width: Math.min(implicitWidth, parent.width - 48)
            visible: player.picture !== PlayerModel.PictureShown && !window.paused
            text: player.picture === PlayerModel.PictureMissing
                ? qsTr("No picture after 10 seconds of game time. This file may not be a working N64 game, or it may need other hardware settings. Keep waiting, or pause and end the session to try another copy or change Game setup.")
                : qsTr("Starting game…")
            wrapMode: Text.Wrap
            horizontalAlignment: Text.AlignHCenter
            color: Theme.gameNote
            Accessible.role: Accessible.StaticText
            // Announce only the note. A late field hides it without speech.
            function announceMissing() {
                if (visible && player.picture === PlayerModel.PictureMissing)
                    Accessible.announce(text, Accessible.Polite)
            }
            onTextChanged: announceMissing()
            onVisibleChanged: announceMissing()
        }
    }

    readonly property string cardSetup: {
        const port = player.missingSaveCard
        if (!port) return ""
        const index = port - 1
        if (player.presence[index] === PlayerModel.Empty) {
            if (controllerDialog.unavailable || (player.sessionPorts & (1 << index)))
                return qsTr("End the session and set controller %1 to Connected in Game setup on Home. Reopen with a dedicated card.").arg(port)
            return qsTr("Set controller %1 to Connected in Controllers for the next launch. Reopen with a dedicated card.").arg(port)
        }
        const pak = player.installedPaks[index]
        if (pak === PlayerModel.ControllerPak)
            return qsTr("Controller %1 has a blank card. Use a dedicated card. If saving fails, see Paks to swap in a formatted card.").arg(port)
        if (index === 0 && player.gameCardAvailable)
            return pak === PlayerModel.RumblePak
                ? qsTr("Follow the swap steps in Paks, then choose Insert this game’s card.")
                : qsTr("In Paks, choose Insert this game’s card.")
        if (pak === PlayerModel.RumblePak)
            return qsTr("Follow the swap steps in Paks to use a dedicated card on controller %1.").arg(port)
        if (player.autoPaks[index] === PlayerModel.ControllerPak)
            return qsTr("Set the Pak on controller %1 to Auto in Game setup and reopen to use this game’s card. To use earlier saves on a numbered card, insert that card in Paks.").arg(port)
        return qsTr("In Paks, create or choose a dedicated card and insert it on controller %1.").arg(port)
    }

    readonly property string memoryWarning: player.expansionConflict
        ? qsTr("This game requires the Expansion Pak. End the session, choose Auto in Game setup and reopen the game.") : ""

    readonly property string speedLimitNote:
        qsTr("Running below full speed. Pinch64 has no picture setting to change.")

    readonly property string audioAdvice:
        qsTr("Audio unavailable. Choose a default output in system sound settings.")

    footer: Label {
        objectName: "playStatus"
        visible: !window.home && !window.paused
                 && (!window.fullscreen || status.length > 0)
        topPadding: 5
        bottomPadding: 5
        leftPadding: window.inset
        rightPadding: window.inset
        readonly property string saveWarning: window.player.saveConflict
            ? qsTr("Progress changed outside Pinch64. Pause for recovery steps.")
            : window.player.saveBlocked ? qsTr("Saving needs attention. Pause for recovery steps.") : ""
        readonly property string status: window.primaryMissing
            ? (saveWarning ? saveWarning + " " : "") + window.reconnectHint + " " + qsTr("Press Esc for Controllers.")
            : saveWarning ? saveWarning
            : window.memoryWarning ? window.memoryWarning
            : !window.fullscreen && window.player.audioUnavailable ? window.audioAdvice
            : !window.fullscreen && window.player.missingGamepads ? qsTr("Gamepad disconnected · Esc, then Controllers to reconnect")
            : window.player.missingSaveCard
                ? qsTr("Saving needs a Controller Pak on controller %1. Pause for setup.").arg(window.player.missingSaveCard)
            : !window.fullscreen && window.player.speedLimited ? window.speedLimitNote
            : ""
        // Fullscreen visibility and the warning can change in the same update.
        // Let the bindings settle and leave paused recovery to the dialog.
        onSaveWarningChanged: if (saveWarning) Qt.callLater(announceSaveWarning)
        function announceSaveWarning() {
            if (visible && window.player.phase === PlayerModel.Playing && saveWarning)
                Accessible.announce(saveWarning, Accessible.Polite)
        }
        text: status || (window.player.controllerPauseAvailable
            ? qsTr("Esc or controller Back to pause · F11 for fullscreen")
            : qsTr("Esc to pause · F11 for fullscreen"))
        color: window.player.saveBlocked ? Theme.error : Theme.secondary
        wrapMode: Text.WordWrap
        background: Rectangle { color: Theme.header }
    }

    Basic.Dialog {
        id: pauseDialog
        objectName: "pauseOverlay"
        parent: Overlay.overlay
        palette: window.contentItem.palette
        anchors.centerIn: parent
        width: Math.min(490, window.width - 4 * Theme.space)
        height: Math.min(window.height - 4 * Theme.space, pauseScroll.contentHeight + 2 * padding)
        padding: window.width < 560 ? 3 * Theme.space : 4 * Theme.space
        modal: true
        focus: true
        visible: window.paused
        title: player.phase === PlayerModel.Interrupted ? qsTr("Game stopped") : qsTr("Game paused")
        header: null
        // Open on the unannounced anchor, not on whatever action was focused
        // last time, so restoreFocus() alone chooses the first announcement.
        onAboutToShow: pauseFocusAnchor.focus = true
        onOpened: {
            window.requestFocusRestore()
            Qt.callLater(cardFormatWarningLabel.announceWarning)
        }
        onClosed: window.requestFocusRestore()
        closePolicy: Popup.NoAutoClose

        function actions() {
            return [resumeButton, fullscreenAction, returnButton, progressButton, controllersButton, paksButton,
                keyboardButton, gamepadButtonsButton, copyButton, copyAndEndButton, exportMupenButton, exportProject64Button,
                exportRetroArchButton, pauseDiagnosticButton]
        }

        function revealFocusedAction() {
            const focused = window.activeFocusItem
            if (opened && actions().includes(focused)) {
                if (focused === resumeButton && cardFormatWarningLabel.visible)
                    window.revealScrollItem(pauseScroll.contentItem, cardFormatWarningLabel)
                if ([copyButton, copyAndEndButton, exportMupenButton, exportProject64Button, exportRetroArchButton].includes(focused)
                        && copyFeedback.visible)
                    window.revealScrollItem(pauseScroll.contentItem, copyFeedback)
                window.revealScrollItem(pauseScroll.contentItem, focused)
            }
        }

        Overlay.modal: Rectangle { color: "#9e100d15" }
        background: Rectangle {
            color: Theme.surface
            border.color: Theme.controlLine
            radius: 2 * Theme.corner
        }

        contentItem: ScrollView {
            id: pauseScroll
            objectName: "pauseScroll"
            // Modal pointer grabs do not block accessibility Press actions.
            enabled: !window.pauseCovered
            Keys.enabled: enabled && player.phase === PlayerModel.Paused && !window.busy
            Keys.onEscapePressed: (event) => {
                event.accepted = event.modifiers === Qt.NoModifier
                if (event.accepted && !event.isAutoRepeat && !player.cardRiskPort)
                    player.resume()
            }
            contentWidth: availableWidth
            contentHeight: pauseContent.implicitHeight + 2 * pauseContent.y
            onAvailableHeightChanged: if (pauseDialog.opened) Qt.callLater(pauseDialog.revealFocusedAction)
            onContentHeightChanged: if (pauseDialog.opened) Qt.callLater(pauseDialog.revealFocusedAction)
            // Actions are disabled while the player is busy. Keep focus in this
            // unannounced scope then, instead of moving it to the scroll view,
            // so screen readers hear only the action that receives focus next.
            FocusScope {
                width: pauseScroll.contentWidth
                height: pauseScroll.contentHeight
                focus: true
                Item {
                    id: pauseFocusAnchor
                }
                ColumnLayout {
                    id: pauseContent
                    // Keep the focus outline within the scroll viewport.
                    x: 4
                    y: x
                    width: pauseScroll.contentWidth - 2 * x
                    spacing: 2 * Theme.space

                    Label {
                        Layout.fillWidth: true
                        text: pauseDialog.title
                        wrapMode: Text.Wrap
                        color: Theme.text
                        font.family: Theme.titleFamily
                        font.pointSize: window.font.pointSize * 2
                        font.weight: Font.Bold
                        Accessible.role: Accessible.Heading
                    }
                    Label {
                        Layout.fillWidth: true
                        text: player.gameName
                        textFormat: Text.PlainText
                        color: Theme.secondary
                        wrapMode: Text.Wrap
                        Accessible.role: Accessible.Paragraph
                    }
                    Label {
                        objectName: "gameHardware"
                        Layout.fillWidth: true
                        text: (qsTr("%1 · %2")
                            .arg(player.expansionActive ? qsTr("Expansion Pak · 8 MB") : qsTr("Standard memory · 4 MB"))
                            .arg(window.player.cartridgeSave ? qsTr("Cartridge save · %1").arg(window.player.saveBoard) : window.player.saveBoard))
                            + player.installedPaks.map((pak, index) => pak === PlayerModel.ControllerPak
                                ? (window.player.cards[index] === PlayerModel.GameCard
                                    ? qsTr(" · This game’s card on controller %1").arg(index + 1)
                                    : qsTr(" · Card %1 on controller %2").arg(window.player.cards[index]).arg(index + 1))
                                : pak === PlayerModel.RumblePak ? qsTr(" · Rumble Pak on controller %1").arg(index + 1) : "").join("")
                            + (window.memoryWarning ? "\n" + window.memoryWarning : "")
                            + (window.cardSetup ? "\n" + window.cardSetup : "")
                        color: Theme.secondary
                        wrapMode: Text.WordWrap
                        Accessible.role: Accessible.Paragraph
                    }
                    Label {
                        objectName: "pictureQuality"
                        Layout.fillWidth: true
                        text: qsTr("Picture: native resolution, the only available setting")
                            + (window.player.speedLimited
                                ? "\n" + qsTr("Before pausing, the game was running below full speed. Pinch64 has no picture setting to change.")
                                : "")
                        color: Theme.secondary
                        wrapMode: Text.WordWrap
                        Accessible.role: Accessible.Paragraph
                    }
                    Basic.Label {
                        id: audioHelp
                        objectName: "audioHelp"
                        Layout.fillWidth: true
                        visible: window.player.audioUnavailable
                        text: window.audioAdvice + " " + qsTr("You can leave the game paused while you check.")
                        color: Theme.text
                        wrapMode: Text.WordWrap
                        Accessible.role: Accessible.Paragraph
                        Accessible.name: text
                    }
                    Label {
                        Layout.fillWidth: true
                        visible: window.primaryMissing
                        text: window.reconnectHint + " " + qsTr("You can also open Controllers.")
                        color: Theme.text
                        wrapMode: Text.WordWrap
                        Accessible.role: Accessible.Paragraph
                    }
                    Basic.Label {
                        Layout.fillWidth: true
                        id: pauseProblem
                        objectName: "pauseProblem"
                        visible: window.player.problem.length > 0
                        text: window.player.problem
                        textFormat: Text.PlainText
                        color: Theme.error
                        wrapMode: Text.Wrap
                        onTextChanged: if (visible) Accessible.announce(pauseProblem.text, Accessible.Polite)
                    }
                    Basic.Label {
                        Layout.fillWidth: true
                        objectName: "saveProgrammingWarning"
                        visible: window.player.saveProgramming
                        text: window.player.phase === PlayerModel.Paused
                            ? qsTr("The cartridge is still saving. Resume the game to let saving finish.")
                            : qsTr("The game stopped during a cartridge save. Ending will lose the unfinished write.")
                        color: Theme.error
                        wrapMode: Text.Wrap
                        Accessible.role: Accessible.Paragraph
                        onVisibleChanged: if (visible) Accessible.announce(text, Accessible.Polite)
                    }
                    Basic.Label {
                        Layout.fillWidth: true
                        id: bufferedEepromNotice
                        objectName: "bufferedEepromNotice"
                        visible: window.player.bufferedEeprom
                        text: qsTr("Buffered EEPROM is on for this session. Writes finish without the usual delay. This uses the same save file. Copy saves before resuming to keep an earlier version.")
                        color: Theme.text
                        wrapMode: Text.Wrap
                        Accessible.role: Accessible.Paragraph
                    }
                    Basic.Label {
                        Layout.fillWidth: true
                        objectName: "eepromWriteWarning"
                        visible: window.player.eepromWriteRejected
                        text: qsTr("The cartridge was busy and rejected some save writes. The game may have retried. Keep an earlier backup until you’ve checked your progress after reopening.")
                        color: Theme.text
                        wrapMode: Text.Wrap
                        Accessible.role: Accessible.Paragraph
                        onVisibleChanged: if (visible) Accessible.announce(text, Accessible.Polite)
                    }
                    Label {
                        id: cardFormatWarningLabel
                        objectName: "cardFormatWarning"
                        Layout.fillWidth: true
                        visible: text.length > 0
                        text: window.cardFormatWarning ? window.cardFormatWarning + " "
                            + qsTr("Use Paks to remove or swap this card before playing, or choose Copy saves to keep a backup.") : ""
                        color: Theme.error
                        wrapMode: Text.WordWrap
                        Accessible.role: Accessible.Paragraph
                        Accessible.name: text
                        onTextChanged: Qt.callLater(announceWarning)

                        function announceWarning() {
                            if (visible && pauseDialog.opened && !window.pauseCovered)
                                Accessible.announce(text, Accessible.Polite)
                        }
                    }
                    ActionButton {
                        id: resumeButton
                        objectName: "resumeButton"
                        Accessible.description: window.player.cardRiskPort ? cardFormatWarningLabel.text
                            : window.player.bufferedEeprom ? bufferedEepromNotice.text
                            : audioHelp.visible && !window.player.saveBlocked ? audioHelp.text : ""
                        Layout.minimumWidth: 0
                        wrapMode: Text.Wrap
                        Layout.fillWidth: true
                        Layout.topMargin: Theme.space
                        visible: player.phase === PlayerModel.Paused
                        enabled: visible && !window.busy
                        primary: true
                        text: player.cardRiskPort ? qsTr("Review card warning…") : qsTr("Resume game")
                        onClicked: {
                            if (player.cardRiskPort) {
                                cardFormatConfirmationGuard.start()
                                cardFormatDialog.open()
                            } else {
                                player.resume()
                            }
                        }
                    }
                    GridLayout {
                        Layout.fillWidth: true
                        columns: width >= fullscreenAction.implicitWidth + returnButton.implicitWidth + columnSpacing ? 2 : 1
                        columnSpacing: Theme.space
                        rowSpacing: Theme.space
                        ActionButton {
                            id: fullscreenAction
                            objectName: "pauseFullscreenButton"
                            Layout.fillWidth: true
                            enabled: !window.busy
                            text: window.fullscreen ? qsTr("Exit fullscreen") : qsTr("Fullscreen")
                            onClicked: window.toggleFullscreen()
                        }
                        ActionButton {
                            id: returnButton
                            objectName: "returnButton"
                            Layout.fillWidth: true
                            enabled: !window.busy
                            text: player.pending === PlayerModel.Returning ? qsTr("Ending session…")
                                : window.player.saveProgramming ? qsTr("End session…")
                                : player.saveBlocked ? qsTr("Retry save and end session") : qsTr("End session")
                            onClicked: {
                                if (window.player.saveProgramming) {
                                    progressDialog.invoker = returnButton
                                    progressDialog.confirmEnd(false)
                                } else {
                                    // A fast refusal can finish between polls. Keep
                                    // focus on Retry even if we missed the busy state.
                                    if (window.player.saveBlocked) {
                                        window.focusRestoreTarget = returnButton
                                        window.requestFocusRestore()
                                    }
                                    window.player.endSession()
                                }
                            }
                        }
                    }
                    Flow {
                        Layout.fillWidth: true
                        spacing: Theme.space
                        FlowAction {
                            id: progressButton
                            objectName: "progressButton"
                            text: qsTr("Game progress…")
                            enabled: !window.busy
                            onClicked: progressDialog.open()
                        }
                        FlowAction {
                            id: controllersButton
                            objectName: "controllersButton"
                            enabled: !window.busy
                            text: qsTr("Controllers…")
                            onClicked: controllerDialog.open()
                        }
                        FlowAction {
                            id: paksButton
                            objectName: "paksButton"
                            visible: player.phase === PlayerModel.Paused
                            enabled: !window.busy
                            text: qsTr("Paks…")
                            onClicked: pakDialog.open()
                        }
                        FlowAction {
                            id: keyboardButton
                            objectName: "keyboardButton"
                            text: qsTr("Keyboard…")
                            visible: resumeButton.visible
                            enabled: !window.busy
                            onClicked: keyboardDialog.open()
                        }
                        FlowAction {
                            id: gamepadButtonsButton
                            objectName: "gamepadButtonsButton"
                            text: qsTr("Gamepad controls…")
                            visible: resumeButton.visible
                            enabled: !window.busy
                            onClicked: gamepadDialog.open()
                        }
                        FlowAction {
                            id: toggleButtonsButton
                            objectName: "toggleButtonsButton"
                            text: qsTr("Toggle buttons…")
                            visible: resumeButton.visible
                            enabled: !window.busy
                            onClicked: toggleDialog.open()
                        }
                        FlowAction {
                            id: copyButton
                            property bool invalidFolder: false
                            objectName: "copySavesButton"
                            visible: window.player.cartridgeSave || window.player.installedPaks.includes(PlayerModel.ControllerPak)
                            text: window.player.pending === PlayerModel.CopyingSaves ? qsTr("Copying saves…") : qsTr("Copy saves…")
                            enabled: !window.busy && !saveCopyPicker.visible
                            onClicked: saveCopyPicker.choose(copyButton, 0, false)
                        }
                        FlowAction {
                            id: copyAndEndButton
                            objectName: "copyAndEndButton"
                            visible: copyButton.visible && window.player.returnFailed && window.player.saveBlocked
                            enabled: !window.busy && !saveCopyPicker.visible
                            text: qsTr("Copy saves and end…")
                            Accessible.description: qsTr("End only after copying current saves. Leave profile files unchanged.")
                            onClicked: {
                                if (window.player.saveProgramming) {
                                    progressDialog.invoker = copyAndEndButton
                                    progressDialog.confirmEnd(true)
                                    return
                                }
                                saveCopyPicker.choose(copyAndEndButton, 0, true)
                            }
                        }
                        FlowAction {
                            id: exportMupenButton
                            objectName: "exportMupenButton"
                            visible: copyButton.visible
                            enabled: copyButton.enabled
                            text: qsTr("Export for Mupen64Plus…")
                            Accessible.description: qsTr("Write .eep, .sra, .fla and .mpk files for Mupen64Plus or RMG in a new folder. Profile saves stay unchanged.")
                            onClicked: saveCopyPicker.choose(exportMupenButton, 1, false)
                        }
                        FlowAction {
                            id: exportProject64Button
                            objectName: "exportProject64Button"
                            visible: copyButton.visible
                            enabled: copyButton.enabled
                            text: qsTr("Export for Project64…")
                            Accessible.description: qsTr("Write .eep, .sra or .fla files and one .mpk for each card for Project64 in a new folder. Profile saves stay unchanged.")
                            onClicked: saveCopyPicker.choose(exportProject64Button, 2, false)
                        }
                        FlowAction {
                            id: exportRetroArchButton
                            objectName: "exportRetroArchButton"
                            visible: copyButton.visible
                            enabled: copyButton.enabled
                            text: qsTr("Export for RetroArch…")
                            Accessible.description: qsTr("Write one .srm for RetroArch’s Mupen64Plus-Next or ParaLLEl-N64 core in a new folder. Profile saves stay unchanged.")
                            onClicked: saveCopyPicker.choose(exportRetroArchButton, 3, false)
                        }
                        FlowAction {
                            id: pauseDiagnosticButton
                            objectName: "pauseDiagnosticButton"
                            text: qsTr("Diagnostics…")
                            enabled: !window.busy
                            onClicked: reportDialog.preview(pauseDiagnosticButton)
                        }
                    }
                    Basic.Label {
                        id: copyFeedback
                        objectName: "copyFeedback"
                        Layout.fillWidth: true
                        visible: copyButton.visible && text.length > 0
                        text: copyButton.invalidFolder ? qsTr("Choose a local folder for your copy or export.")
                            : window.player.copyFeedback
                        color: Theme.text
                        wrapMode: Text.Wrap
                        onTextChanged: if (visible) Accessible.announce(copyFeedback.text, Accessible.Polite)
                    }
                    Label {
                        visible: player.controllerPauseAvailable
                        Layout.fillWidth: true
                        text: resumeButton.visible && !player.cardRiskPort
                            ? qsTr("D-pad to move · Bottom face button to select · Back to resume")
                            : qsTr("D-pad to move · Bottom face button to select")
                        color: Theme.secondary
                        wrapMode: Text.WordWrap
                        Accessible.role: Accessible.Paragraph
                    }
                    Rectangle {
                        visible: resumeButton.visible
                        Layout.fillWidth: true
                        Layout.topMargin: Theme.space
                        implicitHeight: 1
                        color: Theme.divider
                    }
                    Label {
                        visible: resumeButton.visible
                        text: qsTr("Keyboard controls")
                        color: Theme.text
                        font.weight: Font.DemiBold
                        Accessible.role: Accessible.Heading
                    }
                    Label {
                        visible: resumeButton.visible
                        Layout.fillWidth: true
                        text: {
                            const k = window.player.keyLabels
                            const group = indices => indices.map(i => k[i]).join("/")
                            return qsTr("Stick ↑←↓→: %1 · Start: %2 · A/B/Z: %3\nL/R: %4 · D-pad ↑←↓→: %5\nC buttons ↑←↓→: %6")
                                .arg(group([3,0,2,1])).arg(k[17]).arg(group([8,9,12])).arg(group([10,11]))
                                .arg(group([4,6,5,7])).arg(group([13,15,14,16]))
                        }
                        color: Theme.secondary
                        wrapMode: Text.WordWrap
                        Accessible.role: Accessible.Paragraph
                    }
                }
            }
        }
    }
}
