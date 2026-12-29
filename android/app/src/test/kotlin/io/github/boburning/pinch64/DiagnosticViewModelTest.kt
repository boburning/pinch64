// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import androidx.lifecycle.ViewModelStore
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit

/**
 * The lifecycle owner's own rules: which session is live, when it is released,
 * when fields run, and what reaches the screen. The native session is a
 * recording stand-in; NativeLibraryTest exercises the real one.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class DiagnosticViewModelTest {
    private class FakeSession(val name: String, val log: MutableList<String>) : DiagnosticSession {
        var fields = 0
        var halted = false
        /** Fields from now on end without a frame, for this reason. */
        var videoError = ""
        var state = byteArrayOf(1)
        override fun runField(input: Controller): FieldResult {
            check("$name released" !in log) { "used after release" }
            fields++
            log += "$name run ${input.buttons}"
            return when {
                halted -> FieldResult.Halted
                videoError.isNotEmpty() -> FieldResult.NoFrame
                else -> FieldResult.Frame(2, 1)
            }
        }
        override fun copyFrame(pixels: IntArray): Boolean {
            pixels.fill(fields)
            return true
        }
        override fun haltReason() = "Break"
        override fun videoError() = videoError
        override fun traceLine(field: Long) = ""
        override fun reset() { log += "$name reset" }
        override fun saveState() = state.also { log += "$name save" }
        override fun restoreState(state: ByteArray) {
            if (state.isEmpty()) throw IllegalArgumentException("invalid state")
            log += "$name restore ${state.toList()}"
        }
        override fun release() { log += "$name released" }
    }

    private class MemoryStore(var saved: ByteArray? = null, var fail: Boolean = false) : StateStore {
        var outcome = StateWrite.Confirmed
        override fun read() = if (fail) throw IOException("unreadable") else saved
        override fun write(state: ByteArray): StateWrite {
            if (fail) throw IOException("full")
            saved = state
            return outcome
        }
    }

    private val log = mutableListOf<String>()
    private val sessions = mutableListOf<FakeSession>()
    private val loaded = mutableListOf<List<Byte>>()
    private var loadFailure = "invalid program"
    private val loader = SessionLoader { program ->
        if (program.isEmpty()) throw IllegalArgumentException(loadFailure)
        loaded += program.toList()
        FakeSession("s${sessions.size}", log).also { sessions += it }
    }
    private val dispatcher = UnconfinedTestDispatcher()
    private val store = MemoryStore()

    @Before fun main() = Dispatchers.setMain(dispatcher)
    @After fun restoreMain() = Dispatchers.resetMain()

    private fun TestScope.model(io: CoroutineDispatcher = dispatcher) = DiagnosticViewModel(
        loader, store, fieldPeriodNanos = 16_000_000, native = dispatcher, io = io,
        clock = { testScheduler.currentTime * 1_000_000 },
    )

    private fun clear(model: DiagnosticViewModel) = ViewModelStore().apply { put("model", model) }.clear()

    @Test
    fun clearingReleasesTheLiveSessionOnce() = runTest(dispatcher) {
        val model = model()
        model.open(byteArrayOf(1))
        model.open(byteArrayOf(2))
        assertEquals(listOf("s0 released"), log)
        clear(model)
        assertEquals(listOf("s0 released", "s1 released"), log)
    }

    @Test
    fun aProgramThatDoesNotLoadKeepsTheCurrentSession() = runTest(dispatcher) {
        val model = model()
        model.open(byteArrayOf(1))
        model.open(byteArrayOf())
        assertEquals(DiagnosticStatus.ProgramLoadFailed("invalid program"), model.screen.value.status)
        model.reset()
        assertEquals(listOf("s0 reset"), log)
    }

    @Test
    fun fieldsRunOnlyWhileRequestedAtTheNominalRate() = runTest(dispatcher) {
        val model = model()
        model.open(byteArrayOf(1))
        val input = ControllerInput().apply { key(android.view.KeyEvent.KEYCODE_X, true) }
        val running = launch { model.runFields(input) }
        advanceTimeBy(16 * 10 - 1)
        assertEquals(10, sessions[0].fields)
        assertEquals("s0 run ${0x8000}", log.last())
        // The last frame's pixels reach the screen.
        val frame = model.screen.value.frame!!
        assertEquals(listOf(2, 1), listOf(frame.width, frame.height))
        assertEquals(listOf(10, 10), frame.pixels.toList())
        running.cancel()
        advanceTimeBy(1_000)
        runCurrent()
        assertEquals(10, sessions[0].fields)
    }

    @Test
    fun overdueFieldsLetQueuedStateCommandsFinishInOrderBeforeTheNextField() = runTest(dispatcher) {
        val serial = StandardTestDispatcher(testScheduler)
        lateinit var model: DiagnosticViewModel
        lateinit var running: Job
        var now = 0L
        model = DiagnosticViewModel(loader, store, fieldPeriodNanos = 16_000_000, native = serial) {
            // The clock is read at startup and after each complete field.
            // Every field misses even the four-field catch-up window.
            when (sessions.single().fields) {
                1 -> {
                    model.saveState()
                    model.reset()
                    model.loadState()
                }
                2 -> running.cancel() // Bound the old non-suspending loop too.
            }
            now += 100_000_000
            now
        }
        model.open(byteArrayOf(1))
        runCurrent()
        running = launch { model.runFields(ControllerInput()) }
        runCurrent()

        assertEquals(
            listOf("s0 run 0", "s0 save", "s0 reset", "s0 restore [1]", "s0 run 0"),
            log,
        )
        assertEquals(DiagnosticStatus.StateLoaded, model.screen.value.status)
        assertTrue(running.isCancelled)
    }

    @Test
    fun aHaltIsReportedAndFieldsContinueToBeRequested() = runTest(dispatcher) {
        val model = model()
        model.open(byteArrayOf(1))
        sessions[0].halted = true
        val running = launch { model.runFields(ControllerInput()) }
        advanceTimeBy(16 * 3 - 1)
        assertEquals(DiagnosticStatus.GuestHalted("Break"), model.screen.value.status)
        assertEquals(3, sessions[0].fields)
        running.cancel()
    }

    @Test
    fun aScanoutThatIsNotShownIsReportedUntilAFrameIsShownAgain() = runTest(dispatcher) {
        val model = model()
        model.open(byteArrayOf(1))
        val running = launch { model.runFields(ControllerInput()) }
        advanceTimeBy(16 * 2 - 1)
        sessions[0].videoError = "UnsupportedMode"
        advanceTimeBy(16 * 2)
        assertEquals(
            DiagnosticStatus.ScanoutNotShown("UnsupportedMode"),
            model.screen.value.status,
        )
        // The previous frame stays on screen.
        assertEquals(listOf(2, 2), model.screen.value.frame!!.pixels.toList())
        sessions[0].videoError = ""
        advanceTimeBy(16)
        assertEquals(DiagnosticStatus.Running, model.screen.value.status)
        running.cancel()
    }

    @Test
    fun anUnrelatedErrorWithScanoutWordingSurvivesTheNextFrame() = runTest(dispatcher) {
        val model = model()
        model.open(byteArrayOf(1))
        // The native error's words can match another notice; its outcome
        // determines recovery. Rendering a frame only clears scanout failure.
        loadFailure = DiagnosticStatus.ScanoutNotShown("from the loader").text
        model.open(byteArrayOf())
        val running = launch { model.runFields(ControllerInput()) }
        advanceTimeBy(16 * 2 - 1)
        assertEquals(DiagnosticStatus.ProgramLoadFailed(loadFailure), model.screen.value.status)
        assertEquals(listOf(2, 2), model.screen.value.frame!!.pixels.toList())
        assertEquals(1, sessions.size)
        running.cancel()
    }

    @Test
    fun aMissingDocumentPickerLeavesTheCurrentProgramRunning() = runTest(dispatcher) {
        val model = model()
        model.open(byteArrayOf(1))
        val running = launch { model.runFields(ControllerInput()) }
        advanceTimeBy(16 - 1)
        model.noDocumentPicker()
        advanceTimeBy(16 * 2)
        // The message outlives the fields that follow it, and nothing reloads.
        assertEquals(DiagnosticStatus.NoDocumentPicker, model.screen.value.status)
        assertEquals(1, sessions.size)
        assertEquals(3, sessions[0].fields)
        assertEquals(emptyList<String>(), log.filter { it.endsWith("released") })
        running.cancel()
    }

    @Test
    fun documentReadsReportTheirFailuresThroughTheScreen() = runTest(dispatcher) {
        val model = model()
        model.openDocument { throw IOException("gone") }
        assertEquals(DiagnosticStatus.ProgramReadFailed("gone"), model.screen.value.status)
        // A provider's runtime exception crosses into the app; it is reported too.
        model.openDocument { throw IllegalArgumentException("Unknown URI") }
        assertEquals(DiagnosticStatus.ProgramReadFailed("Unknown URI"), model.screen.value.status)
        model.openDocument { null }
        assertEquals(DiagnosticStatus.ProgramTooLarge, model.screen.value.status)
        assertEquals(0, sessions.size)
        model.openDocument { byteArrayOf(1) }
        assertEquals(DiagnosticStatus.Running, model.screen.value.status)
        assertEquals(1, sessions.size)
    }

    @Test
    fun statesAreSavedToAndLoadedFromTheStore() = runTest(dispatcher) {
        val model = model()
        model.loadState()
        assertEquals(DiagnosticStatus.ProgramRequired, model.screen.value.status)
        model.open(byteArrayOf(1))
        model.loadState()
        assertEquals(DiagnosticStatus.NoSavedState, model.screen.value.status)
        sessions[0].state = byteArrayOf(7, 8)
        model.saveState()
        assertEquals(listOf<Byte>(7, 8), store.saved!!.toList())
        model.loadState()
        assertEquals("s0 restore [7, 8]", log.last())
        assertEquals(DiagnosticStatus.StateLoaded, model.screen.value.status)
    }

    @Test
    fun storageAndRestoreFailuresAreReportedAndChangeNothing() = runTest(dispatcher) {
        val model = model()
        model.open(byteArrayOf(1))
        store.saved = byteArrayOf()
        model.loadState()
        assertEquals(DiagnosticStatus.StateLoadFailed("invalid state"), model.screen.value.status)
        store.fail = true
        model.saveState()
        assertEquals(DiagnosticStatus.StateSaveFailed("full"), model.screen.value.status)
        model.loadState()
        assertEquals(DiagnosticStatus.StateReadFailed("unreadable"), model.screen.value.status)
        assertNull(log.firstOrNull { "restore" in it })
    }

    @Test
    fun aVisibleButUnconfirmedSaveIsReportedUntilRetrySucceeds() = runTest(dispatcher) {
        val model = model()
        model.open(byteArrayOf(1))
        store.outcome = StateWrite.Unconfirmed
        model.saveState()
        assertEquals(listOf<Byte>(1), store.saved!!.toList())
        assertEquals(DiagnosticStatus.StateSaveUnconfirmed, model.screen.value.status)
        store.outcome = StateWrite.Confirmed
        model.saveState()
        assertEquals(DiagnosticStatus.StateSaved, model.screen.value.status)
        assertEquals(listOf("s0 save", "s0 save"), log)
    }

    @Test
    fun saveResultsSurviveHaltedFields() = saveWhileReporting(halted = true)

    @Test
    fun saveResultsSurviveUnsupportedScanouts() = saveWhileReporting(halted = false)

    private fun saveWhileReporting(halted: Boolean) = runTest(dispatcher) {
        val model = model()
        model.open(byteArrayOf(1))
        val session = sessions.single()
        if (halted) session.halted = true else session.videoError = "UnsupportedMode"
        val notice = if (halted) DiagnosticStatus.GuestHalted("Break")
            else DiagnosticStatus.ScanoutNotShown("UnsupportedMode")
        val running = launch { model.runFields(ControllerInput()) }
        try {
            advanceTimeBy(16 * 3)
            fun save(expected: DiagnosticStatus) {
                val fields = session.fields
                model.saveState()
                advanceTimeBy(16 * 3)
                assertEquals(fields + 3, session.fields)
                assertEquals(expected, model.screen.value.status)
                assertEquals("${expected.text}\n${notice.text}", model.screen.value.text)
            }
            store.fail = true
            save(DiagnosticStatus.StateSaveFailed("full"))
            store.fail = false
            store.outcome = StateWrite.Unconfirmed
            save(DiagnosticStatus.StateSaveUnconfirmed)
            store.outcome = StateWrite.Confirmed
            save(DiagnosticStatus.StateSaved)
            session.videoError = ""
            if (!halted) {
                advanceTimeBy(16)
                assertEquals("State saved", model.screen.value.text)
            }
            model.reset()
            assertEquals("Reset", model.screen.value.text)
            advanceTimeBy(16)
            if (halted) assertEquals(notice.text, model.screen.value.text)
        } finally {
            running.cancel()
        }
    }

    @Test
    fun theLastChosenDocumentIsTheOneThatOpens() = runTest(dispatcher) {
        // Reads wait on their own dispatcher, so the first is still pending
        // when the second is chosen.
        val model = model(io = StandardTestDispatcher(testScheduler))
        model.openDocument { byteArrayOf(1) }
        model.openDocument { byteArrayOf(2) }
        advanceUntilIdle()
        assertEquals(listOf(listOf<Byte>(2)), loaded)
    }

    /** A real serial worker is inside the non-suspending loader when a newer choice arrives. */
    private fun lateLoad(refuse: Boolean, validNext: Boolean) = runBlocking {
        val entered = CountDownLatch(1)
        val finish = CountDownLatch(1)
        val delayed = SessionLoader { program ->
            if (program.single() == 2.toByte()) {
                entered.countDown()
                check(finish.await(10, TimeUnit.SECONDS))
                if (refuse) throw IllegalArgumentException("late refusal")
            }
            loader.load(program)
        }
        Executors.newSingleThreadExecutor().asCoroutineDispatcher().use { serial ->
            val model = DiagnosticViewModel(
                delayed, store, fieldPeriodNanos = 16_000_000, native = serial, io = Dispatchers.Unconfined,
            )
            try {
                model.open(byteArrayOf(1))
                withContext(serial) {} // The original is live before either picker result.
                model.openDocument { byteArrayOf(2) }
                assertTrue(entered.await(5, TimeUnit.SECONDS))
                model.openDocument { if (validNext) byteArrayOf(3) else throw IOException("new read") }
                finish.countDown()
                withContext(serial) {} // Both native loads ahead of this barrier have returned.
                if (validNext) {
                    assertEquals(DiagnosticStatus.Running, model.screen.value.status)
                    assertEquals(listOf("s1 released", "s0 released"), log)
                } else {
                    assertEquals(DiagnosticStatus.ProgramReadFailed("new read"), model.screen.value.status)
                    assertEquals(if (refuse) emptyList() else listOf("s1 released"), log)
                }
                model.reset()
                withContext(serial) {}
                assertEquals(if (validNext) "s2 reset" else "s0 reset", log.last())
            } finally {
                finish.countDown()
                clear(model)
            }
            assertEquals(sessions.size, log.count { it.endsWith(" released") })
        }
    }

    @Test
    fun aLateCandidateCannotDisplaceTheLiveSessionAfterANewerReadFailure() =
        lateLoad(refuse = false, validNext = false)

    @Test
    fun aLateRefusalCannotDisplaceTheNewerReadError() =
        lateLoad(refuse = true, validNext = false)

    @Test
    fun theNewerLoadReplacesTheOriginalOnlyAfterTheObsoleteCandidateIsReleased() =
        lateLoad(refuse = false, validNext = true)

    @Test
    fun clearingDuringLoadDiscardsTheCandidateBeforeReleasingTheOriginal() = runBlocking {
        val entered = CountDownLatch(1)
        val finish = CountDownLatch(1)
        val worker = Executors.newSingleThreadExecutor()
        // Clearing cancels the choice, then queues the final release on
        // the same serial worker. Only that dispatch lets the load return.
        val serial = Executor { task ->
            val clearing = entered.count == 0L
            worker.execute(task)
            if (clearing) finish.countDown()
        }.asCoroutineDispatcher()
        val delayed = SessionLoader { bytes ->
            if (bytes.single() == 2.toByte()) {
                entered.countDown()
                check(finish.await(10, TimeUnit.SECONDS))
            }
            loader.load(bytes)
        }
        try {
            val model = DiagnosticViewModel(delayed, store, fieldPeriodNanos = 16_000_000, native = serial)
            model.open(byteArrayOf(1))
            withContext(serial) {}
            model.open(byteArrayOf(2))
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            clear(model)
            assertEquals(listOf("s1 released", "s0 released"), log)
        } finally {
            finish.countDown()
            worker.shutdownNow()
        }
    }

    @Test
    fun anAbandonedReadThatFailsLateDoesNotReportOverTheNewerDocument() {
        // Real threads, as on Android: main dispatches, and a blocked read
        // cannot be interrupted, so it resumes on main after it was cancelled.
        val mainThread = Executors.newSingleThreadExecutor()
        val ioThreads = Executors.newFixedThreadPool(2)
        val main = mainThread.asCoroutineDispatcher()
        // Each read is one io task, which ends after it has resumed its
        // caller (a dispatch to main). Count the finished ones.
        val readsDone = Semaphore(0)
        val io = Executor { task ->
            ioThreads.execute {
                try {
                    task.run()
                } finally {
                    readsDone.release()
                }
            }
        }.asCoroutineDispatcher()
        val firstStarted = CountDownLatch(1)
        val release = CountDownLatch(1)
        Dispatchers.setMain(main)
        try {
            val model = DiagnosticViewModel(
                loader, store, fieldPeriodNanos = 16_000_000, native = Dispatchers.Unconfined, io = io,
            )
            runBlocking {
                withContext(main) {
                    model.openDocument {
                        firstStarted.countDown()
                        release.await()
                        throw IOException("late")
                    }
                }
                firstStarted.await()
                // Chosen while the first read is still blocked in its provider.
                withContext(main) { model.openDocument { byteArrayOf(2) } }
                withTimeout(10_000) { model.screen.first { it.status == DiagnosticStatus.Running } }
                release.countDown()
                // Both reads have ended, so the first one's resumption is
                // queued on main ahead of the block below.
                assertTrue(readsDone.tryAcquire(2, 10, TimeUnit.SECONDS))
                withContext(main) {}
            }
            assertEquals(listOf(listOf<Byte>(2)), loaded)
            assertEquals(DiagnosticStatus.Running, model.screen.value.status)
        } finally {
            // Never leave the first read blocked, even when the test fails early.
            release.countDown()
            mainThread.shutdownNow()
            ioThreads.shutdownNow()
        }
    }
}
