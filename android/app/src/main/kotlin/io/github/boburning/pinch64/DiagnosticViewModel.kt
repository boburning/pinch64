// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.yield
import java.io.IOException

/** What the screen shows: the last frame and a status line. */
data class Screen(val frame: Frame? = null, val status: DiagnosticStatus = DiagnosticStatus.OpenProgram)

/** One presented frame: ARGB_8888 pixels, row-major. */
class Frame(val width: Int, val height: Int, val pixels: IntArray)

/**
 * The single owner of the native session. It outlives configuration changes
 * and releases the session when it is cleared. Every native call runs on
 * [native], one at a time; the activity owns the surface and decides when
 * fields run by calling [runFields] only while it is started.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class DiagnosticViewModel(
    private val loader: SessionLoader,
    private val store: StateStore,
    /** Nominal field period, for pacing. */
    private val fieldPeriodNanos: Long,
    private val native: CoroutineDispatcher = Dispatchers.Default.limitedParallelism(1),
    /** Where program documents are read. */
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val clock: () -> Long = System::nanoTime,
) : ViewModel() {
    private var session: DiagnosticSession? = null
    private val screenState = MutableStateFlow(Screen())
    val screen: StateFlow<Screen> = screenState.asStateFlow()

    private fun status(value: DiagnosticStatus) = screenState.update { it.copy(status = value) }

    /** The document read in progress; a newer choice replaces it. */
    private var reading: Job? = null

    /**
     * Reads a program document with [read] (at most [MAX_PROGRAM_BYTES], else
     * null) and opens it. The read belongs to this owner, so it survives a
     * configuration change. Choosing another document abandons this one, so the
     * last choice is the program that opens; an abandoned read that is blocked
     * in its provider keeps its IO thread until the provider returns. A failure
     * of the current read is reported, including a runtime exception from the
     * document's provider; a `CancellationException` from the provider ends
     * the read silently, and an `Error` is not caught.
     */
    fun openDocument(read: () -> ByteArray?) {
        reading?.cancel()
        reading = viewModelScope.launch {
            val program = try {
                withContext(io) { read() }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // A blocked read cannot be interrupted: one abandoned for a
                // newer choice can still end with its own failure. Say nothing.
                ensureActive()
                status(DiagnosticStatus.ProgramReadFailed(e.message ?: e.javaClass.simpleName))
                return@launch
            }
            if (program == null) {
                status(DiagnosticStatus.ProgramTooLarge)
            } else {
                open(program)
            }
        }
    }

    /** Nothing on the device can choose a document; the current program keeps running. */
    fun noDocumentPicker() = status(DiagnosticStatus.NoDocumentPicker)

    /** Replaces the loaded program; a program that does not load keeps the current one. */
    fun open(program: ByteArray) {
        viewModelScope.launch(native) {
            val loaded = try {
                loader.load(program)
            } catch (e: IllegalArgumentException) {
                status(DiagnosticStatus.ProgramLoadFailed(e.message))
                return@launch
            }
            session?.release()
            session = loaded
            screenState.value = Screen(status = DiagnosticStatus.Running)
        }
    }

    fun reset() = withSession { it.reset(); status(DiagnosticStatus.Reset) }

    fun saveState() = withSession {
        try {
            store.write(it.saveState())
            status(DiagnosticStatus.StateSaved)
        } catch (e: IOException) {
            status(DiagnosticStatus.StateSaveFailed(e.message))
        }
    }

    fun loadState() = withSession {
        val state = try {
            store.read()
        } catch (e: IOException) {
            status(DiagnosticStatus.StateReadFailed(e.message))
            return@withSession
        }
        if (state == null) {
            status(DiagnosticStatus.NoSavedState)
            return@withSession
        }
        try {
            it.restoreState(state)
            status(DiagnosticStatus.StateLoaded)
        } catch (e: IllegalArgumentException) {
            status(DiagnosticStatus.StateLoadFailed(e.message))
        }
    }

    private fun withSession(action: (DiagnosticSession) -> Unit) {
        viewModelScope.launch(native) {
            session?.let(action) ?: status(DiagnosticStatus.ProgramRequired)
        }
    }

    /**
     * Runs fields at the nominal rate until cancelled, holding [input]'s state
     * for each. If the schedule falls more than four fields behind, it restarts
     * instead of running a burst. Guest time never depends on host time.
     */
    suspend fun runFields(input: ControllerInput) = withContext(native) {
        var next = clock()
        while (isActive) {
            session?.let { runOne(it, input.snapshot()) }
            next += fieldPeriodNanos
            val now = clock()
            if (now - next > 4 * fieldPeriodNanos) next = now
            // delay(0) never suspends. Even when every field runs late, let
            // queued session commands run on this dispatcher between fields.
            val waitMillis = (next - now) / 1_000_000
            if (waitMillis > 0) delay(waitMillis) else yield()
        }
    }

    private fun runOne(session: DiagnosticSession, input: Controller) {
        when (val result = session.runField(input)) {
            is FieldResult.Frame -> {
                if (screenState.value.status is DiagnosticStatus.ScanoutNotShown) {
                    status(DiagnosticStatus.Running)
                }
                // A new array per frame: the surface draws the previous one on the
                // main thread while this one is filled.
                val pixels = IntArray(result.width * result.height)
                if (session.copyFrame(pixels)) {
                    screenState.update {
                        it.copy(frame = Frame(result.width, result.height, pixels))
                    }
                }
            }
            FieldResult.NoFrame -> {
                val error = session.videoError()
                if (error.isNotEmpty()) {
                    // The previous frame stays on screen; say why it is not replaced.
                    val notice = DiagnosticStatus.ScanoutNotShown(error)
                    if (screenState.value.status != notice) status(notice)
                }
            }
            FieldResult.Halted -> {
                val notice = DiagnosticStatus.GuestHalted(session.haltReason())
                if (screenState.value.status != notice) status(notice)
            }
        }
    }

    override fun onCleared() {
        // Wait for a native call in flight, then release on the same dispatcher.
        runBlocking(native) {
            session?.release()
            session = null
        }
    }
}
