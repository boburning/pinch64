// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.app.NativeActivity
import android.content.ContentResolver
import android.content.Intent
import android.media.AudioManager
import android.os.Bundle
import android.os.CancellationSignal
import android.view.WindowManager
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** One outstanding choice, scoped to this Slint activity. No URI or grant is saved. */
class CartridgeActivity : NativeActivity() {
    private val scope = CoroutineScope(Dispatchers.Main)
    private val choices = DocumentChoice()
    private var opening: CancellationSignal? = null
    private val sound by lazy { GameAudio(checkNotNull(getSystemService(AudioManager::class.java))) }
    @Volatile private var resumed = false

    override fun onResume() {
        resumed = true
        super.onResume()
    }

    override fun onPause() {
        resumed = false
        sound.stop()
        super.onPause()
    }

    fun startSound(): Boolean = synchronized(sound) { resumed && sound.start() }
    fun playSound(samples: ShortArray): Int = sound.write(samples)
    fun stopSound() = sound.stop()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    // Called from the worker. Never wait for Android's UI thread here.
    fun chooseCartridge(): Boolean {
        val request = choices.begin() ?: return false
        runOnUiThread {
            try {
                if (isFinishing || isDestroyed) {
                    choices.finish(request, Selection(null, "Open canceled."))
                    return@runOnUiThread
                }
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
        val signal = CancellationSignal()
        opening = signal
        scope.launch {
            val document = withContext(Dispatchers.IO) {
                // Allow room for the read buffer and final array on small heaps.
                val limit = minOf(64L shl 20, Runtime.getRuntime().maxMemory() / 4).toInt()
                try {
                    val file = contentResolver.openAssetFileDescriptor(uri, "r", signal)
                        ?: throw IOException()
                    val bytes = file.use { asset ->
                        asset.createInputStream().use { stream ->
                            readBounded(stream, limit) { ensureActive() }
                        }
                    }
                    if (bytes == null) Selection(null, "Game exceeds the ${limit shr 20} MiB limit.")
                    else Selection(bytes, "")
                } catch (canceled: CancellationException) {
                    throw canceled
                } catch (_: IOException) {
                    Selection(null, "Could not read the game. Choose the file again.")
                } catch (_: RuntimeException) {
                    Selection(null, "Document unavailable. Choose the file again.")
                }
            }
            opening = null
            choices.finish(requestCode, document)
        }
    }

    fun takeSelection(): Selection? = choices.take()

    override fun onDestroy() {
        choices.close()
        scope.cancel()
        opening?.cancel()
        sound.stop()
        super.onDestroy()
    }
}
