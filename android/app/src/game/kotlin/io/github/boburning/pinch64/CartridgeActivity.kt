// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.app.AlertDialog
import android.app.NativeActivity
import android.content.ContentResolver
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.net.Uri
import android.os.Bundle
import android.os.CancellationSignal
import android.os.Process
import android.provider.DocumentsContract
import android.view.WindowManager
import androidx.core.net.toUri
import java.io.IOException
import kotlin.coroutines.resume
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext

/** One outstanding choice, scoped to this Slint activity. Only the
 * separately confirmed file shortcut can retain access after exit.
 */
class CartridgeActivity : NativeActivity() {
    private val scope = CoroutineScope(Dispatchers.Main)
    private lateinit var choices: DocumentChoice
    private val shortcut by lazy {
        FileShortcut(noBackupFilesDir.toPath().resolve("game.shortcut"), AndroidFileGrants(contentResolver))
    }
    private var opening: CancellationSignal? = null
    private val sound by lazy {
        GameAudio(checkNotNull(getSystemService(AudioManager::class.java))) { resumed }
    }
    @Volatile private var resumed = false
    @Volatile private var resumeFocus = false
    private var dialog: AlertDialog? = null
    @Volatile private var decision = 0

    override fun onResume() {
        resumed = true
        // A replacement can inherit an already focused window and see no
        // focus change. Sample it here on Android's UI thread, before the
        // native Resume event. Later changes have their own ordered events.
        resumeFocus = hasWindowFocus()
        choices.setForeground(resumeFocus)
        super.onResume()
    }

    fun focusedOnResume(): Boolean = resumeFocus

    override fun onPause() = traceControl("Pinch64.onPause") {
        resumed = false
        resumeFocus = false
        choices.setForeground(false)
        dialog?.dismiss()
        sound.stop()
        super.onPause()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        choices.setForeground(resumed && hasFocus)
        super.onWindowFocusChanged(hasFocus)
    }

    private fun canPrompt() = resumed && !isFinishing && !isDestroyed && hasWindowFocus()

    // Slint can report the release of a canceled touch as a click. Only
    // a separate, affirmative Android action may close the mounted game.
    fun confirmEnd(unfinished: Boolean) {
        decision = 0
        runOnUiThread {
            if (!canPrompt()) {
                decision = -1
                return@runOnUiThread
            }
            val warning = if (unfinished) {
                "A save is incomplete. Ending now keeps what was written and discards the rest. " +
                    "The game may not load a partial save."
            } else {
                "Only progress saved in the game will be kept."
            }
            var accepted = false
            try {
                val prompt = AlertDialog.Builder(this)
                    .setTitle("End game?")
                    .setMessage(warning)
                    .setPositiveButton(if (unfinished) "Discard unfinished write" else "End game") { _, _ ->
                        accepted = true
                    }
                    .setNegativeButton(android.R.string.cancel, null)
                    .setOnDismissListener {
                        traceControl("Pinch64.dismiss") {
                            dialog = null
                            decision = if (accepted && resumed) 1 else -1
                        }
                    }
                dialog = traceControl("Pinch64.prompt") { prompt.show() }
            } catch (_: WindowManager.BadTokenException) {
                decision = -1
            }
        }
    }

    fun endDecision(): Int = decision

    fun startSound(): Boolean = sound.start()
    fun playSound(samples: ShortArray): Int = sound.write(samples)
    fun stopSound() = sound.stop()

    // Only Android's immediate successor gets this object. Never put it
    // in saved state or an intent, or retain a window or Activity here.
    private class Replacement {
        lateinit var choices: DocumentChoice

        // Exclusively for jni's set_rust_field / take_rust_field pair.
        @Suppress("unused")
        private var worker: Long = 0
    }

    @Volatile private var previous: Replacement? = null
    @Volatile private var successor: Replacement? = null

    fun previousPlayer(): Any? = previous
    fun nextPlayer(): Any? = successor
    private external fun retireUnclaimed(slot: Replacement)

    override fun onRetainNonConfigurationInstance(): Any =
        Replacement().also { successor = it }

    override fun onCreate(savedInstanceState: Bundle?) {
        // Pin the library to the app class loader across NativeActivity
        // teardown. super.onCreate starts the native event loop.
        Native.loadLibrary()
        previous = lastNonConfigurationInstance as? Replacement
        choices = previous?.choices ?: DocumentChoice()
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    // Called from the worker. Never wait for Android's UI thread here.
    fun chooseCartridge(useShortcut: Boolean): Boolean {
        val request = choices.begin() ?: return false
        runOnUiThread {
            if (!choices.dispatch(request, canPrompt(), useShortcut)) return@runOnUiThread
            if (useShortcut) {
                manageShortcut(request)
                return@runOnUiThread
            }
            try {
                startActivityForResult(
                    Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                        addCategory(Intent.CATEGORY_OPENABLE)
                        type = "*/*"
                    },
                    request,
                )
            } catch (_: RuntimeException) {
                choices.finish(request, Selection(null, "No document picker available."))
            }
        }
        return true
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (!choices.accept(requestCode)) return
        val uri = data?.data
        if (resultCode != RESULT_OK || uri?.scheme != ContentResolver.SCHEME_CONTENT) {
            choices.finish(requestCode, Selection(null, "Open canceled."))
            return
        }
        val flags = data.flags
        val offered = flags and Intent.FLAG_GRANT_READ_URI_PERMISSION != 0
        val persistable = flags and Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION != 0 &&
            flags and Intent.FLAG_GRANT_PREFIX_URI_PERMISSION == 0 && !DocumentsContract.isTreeUri(uri) &&
            GameFile.supported(uri.toString()) && uri.buildUpon().authority(uri.authority).build() == uri
        val signal = CancellationSignal()
        opening = signal
        scope.launch {
            val (document, file) = withContext(Dispatchers.IO) {
                val selection = readGame(uri, signal) { offered }
                val bytes = selection.bytes
                selection to if (persistable && bytes != null) GameFile(uri.toString(), bytes) else null
            }
            opening = null
            choices.finish(requestCode, document, file)
        }
    }

    private suspend fun readGame(uri: Uri, signal: CancellationSignal, allowed: () -> Boolean): Selection {
        val context = currentCoroutineContext()
        val limit = minOf(64L shl 20, Runtime.getRuntime().maxMemory() / 4).toInt()
        return readSelection(granted = {
            allowed() && checkUriPermission(
                uri, Process.myPid(), Process.myUid(), Intent.FLAG_GRANT_READ_URI_PERMISSION,
            ) == PackageManager.PERMISSION_GRANTED
        }) {
            val file = contentResolver.openAssetFileDescriptor(uri, "r", signal) ?: throw IOException()
            file.use { asset -> readCartridge(asset, limit) { context.ensureActive() } }
        }
    }

    fun gameClosed(eligible: Boolean) = choices.gameClosed(eligible)

    private enum class Action { Remember, Open, Forget, Cancel }

    private suspend fun confirmShortcut(saved: Boolean): Action = suspendCancellableCoroutine { reply ->
        if (!canPrompt()) {
            reply.resume(Action.Cancel)
            return@suspendCancellableCoroutine
        }
        var action = Action.Cancel
        val prompt = AlertDialog.Builder(this).setTitle("File shortcut")
        if (saved) {
            prompt.setMessage(
                "Open the remembered game? Forget removes the shortcut and its read access. " +
                    "Game saves stay on this device.",
            )
                .setPositiveButton("Open") { _, _ -> action = Action.Open }
                .setNeutralButton("Forget") { _, _ -> action = Action.Forget }
        } else {
            prompt.setMessage(
                "Keep read access to the last game you closed here? " +
                    "Pinch64 will remember one file on this device until you forget it.",
            )
                .setPositiveButton("Remember") { _, _ -> action = Action.Remember }
        }
        dialog = prompt.setNegativeButton(android.R.string.cancel, null)
            .setOnDismissListener {
                dialog = null
                if (reply.isActive) reply.resume(if (resumed) action else Action.Cancel)
            }
            .show()
    }

    private fun manageShortcut(request: Int) {
        val signal = CancellationSignal()
        opening = signal
        scope.launch {
            val result = try {
                shortcutAction(signal)
            } catch (canceled: CancellationException) {
                throw canceled
            } catch (_: IOException) {
                Selection(null, "Shortcut change unconfirmed. Check storage and try File shortcut again.")
            } catch (_: RuntimeException) {
                Selection(null, "Cannot confirm file access. Check File shortcut or use Open game.")
            }
            opening = null
            choices.finish(request, result)
        }
    }

    private suspend fun shortcutAction(signal: CancellationSignal): Selection {
        val saved = withContext(Dispatchers.IO) { shortcut.current() }
        val file = saved ?: choices.lastPlayed()
            ?: return Selection(null, "Open and end a game first. Some providers cannot offer shortcuts.")
        val action = confirmShortcut(saved != null)
        return withContext(Dispatchers.IO) {
            when (action) {
                Action.Cancel -> Selection(null, "Shortcut canceled.")
                Action.Open -> file.check(readGame(file.uri.toUri(), signal) { shortcut.granted(file) })
                Action.Remember -> {
                    // The file might no longer be the one we played.
                    val result = file.check(readGame(file.uri.toUri(), signal) { true })
                    if (result.bytes == null) return@withContext result
                    shortcut.remember(file) { ensureActive() }
                    Selection(null, "File shortcut saved.")
                }
                Action.Forget -> {
                    shortcut.forget(file, choices::forget) { ensureActive() }
                    Selection(null, "File shortcut removed. Game saves kept.")
                }
            }
        }
    }

    fun takeSelection(): Selection? = choices.take()

    override fun onDestroy() {
        choices.stopPicker()
        scope.cancel()
        opening?.cancel()
        sound.stop()
        super.onDestroy()
        // NativeActivity waited for android_main. Only now is the End
        // decision final. An incoming worker still in its slot means the
        // native loop failed to start. Never retire the outgoing slot here.
        val next = successor
        if (next == null) choices.close() else next.choices = choices.replacement()
        previous?.let { retireUnclaimed(it) }
    }
}
