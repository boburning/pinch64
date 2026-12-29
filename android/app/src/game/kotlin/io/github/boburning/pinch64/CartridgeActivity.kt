// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.app.NativeActivity
import android.content.ContentResolver
import android.content.Intent
import android.media.AudioManager
import android.os.Bundle
import android.view.WindowManager
import java.io.IOException
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val PICK_GAME = 1

/** One outstanding choice, scoped to this Slint activity. No URI or grant is saved. */
class CartridgeActivity : NativeActivity() {
    private val scope = CoroutineScope(Dispatchers.Main)
    private val result = AtomicReference<Selection>()
    private var choosing = false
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

    // Called from android_main. Never wait for the Android UI thread here.
    fun chooseCartridge() = runOnUiThread {
        if (isDestroyed || isFinishing || choosing) return@runOnUiThread
        choosing = true
        try {
            startActivityForResult(
                Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = "*/*"
                },
                PICK_GAME,
            )
        } catch (_: RuntimeException) {
            complete(Selection(null, "No document picker available."))
        }
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != PICK_GAME || !choosing) return
        val uri = data?.data
        if (resultCode != RESULT_OK || uri?.scheme != ContentResolver.SCHEME_CONTENT) {
            complete(Selection(null, "Open canceled."))
            return
        }
        scope.launch {
            val document = withContext(Dispatchers.IO) {
                // Allow room for the read buffer and final array on small heaps.
                val limit = minOf(64L shl 20, Runtime.getRuntime().maxMemory() / 4).toInt()
                try {
                    val stream = contentResolver.openInputStream(uri) ?: throw IOException()
                    val bytes = stream.use { readBounded(it, limit) }
                    if (bytes == null) Selection(null, "Game exceeds the ${limit shr 20} MiB limit.")
                    else Selection(bytes, "")
                } catch (_: IOException) {
                    Selection(null, "Could not read the game. Choose the file again.")
                } catch (_: RuntimeException) {
                    Selection(null, "Document unavailable. Choose the file again.")
                }
            }
            complete(document)
        }
    }

    private fun complete(document: Selection) {
        choosing = false
        result.set(document)
    }

    fun takeSelection(): Selection? = result.getAndSet(null)

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }
}

class Selection(val bytes: ByteArray?, val message: String)
