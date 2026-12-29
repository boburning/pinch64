// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

/** A diagnostic outcome, kept separate from the sentence shown on screen. */
sealed interface DiagnosticStatus {
    data object OpenProgram : DiagnosticStatus
    data object ProgramRequired : DiagnosticStatus
    data object Running : DiagnosticStatus
    data object Reset : DiagnosticStatus
    data object StateSaved : DiagnosticStatus
    data object StateSaveUnconfirmed : DiagnosticStatus
    data object StateLoaded : DiagnosticStatus
    data object NoSavedState : DiagnosticStatus
    data object NoDocumentPicker : DiagnosticStatus
    data object ProgramTooLarge : DiagnosticStatus
    data class ProgramReadFailed(val detail: String) : DiagnosticStatus
    data class ProgramLoadFailed(val detail: String?) : DiagnosticStatus
    data class StateSaveFailed(val detail: String?) : DiagnosticStatus
    data class StateReadFailed(val detail: String?) : DiagnosticStatus
    data class StateLoadFailed(val detail: String?) : DiagnosticStatus
    data class ScanoutNotShown(val detail: String) : DiagnosticStatus
    data class GuestHalted(val reason: String) : DiagnosticStatus

    val text: String
        get() = when (this) {
            OpenProgram -> "Open a program"
            ProgramRequired -> "Open a program first"
            Running -> "Running"
            Reset -> "Reset"
            StateSaved -> "State saved"
            StateSaveUnconfirmed -> "State replaced, but storage did not confirm it. Save again."
            StateLoaded -> "State loaded"
            NoSavedState -> "No saved state"
            NoDocumentPicker -> "No app on this device can choose a document"
            ProgramTooLarge -> "The program is larger than ${MAX_PROGRAM_BYTES / 1024} KiB"
            is ProgramReadFailed -> "The program was not read: $detail"
            is ProgramLoadFailed -> detail ?: "The program does not load"
            is StateSaveFailed -> "The state was not saved: $detail"
            is StateReadFailed -> "The state was not read: $detail"
            is StateLoadFailed -> detail ?: "The state was not loaded"
            is ScanoutNotShown -> "The scanout is outside the diagnostic subset and is not shown: $detail"
            is GuestHalted -> "The guest stopped: $reason. Reset or load a state."
        }
}
