package org.feather.host

import android.graphics.Bitmap
import android.os.Bundle
import android.view.MotionEvent
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import androidx.appcompat.app.AppCompatActivity

/**
 * M1 Android engine host (ADR-006 mobile-first).
 *
 * Host owns: window, touch scroll, IME entry, lifecycle (pause/resume).
 * Engine owns: parse/layout/paint via JNI ([native*] below).
 * Data dir: application files dir is passed implicitly host-side; the
 * engine treats unset data_dir as in-memory (P0).
 */
class MainActivity : AppCompatActivity() {

    private var handle: Long = 0L
    private var imageView: ImageView? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val layout = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
        }
        val field = EditText(this).apply {
            hint = "Type (IME fixture)"
            imeOptions = EditorInfo.IME_ACTION_DONE
            setOnEditorActionListener { _, actionId, _ ->
                if (actionId == EditorInfo.IME_ACTION_DONE) {
                    nativeImeCommit(handle, text.toString())
                    render()
                    true
                } else false
            }
        }
        imageView = ImageView(this)
        layout.addView(field)
        layout.addView(imageView)
        setContentView(layout)

        val metrics = resources.displayMetrics
        handle = nativeCreate(metrics.widthPixels, metrics.heightPixels)
        nativeLoadHtml(
            handle,
            "<!doctype html><title>Feather Android</title>" +
                "<h1 style='color:#000'>Feather on Android</h1>" +
                "<p style='color:#333'>M1 engine host smoke page.</p>",
        )
        render()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.action == MotionEvent.ACTION_MOVE && handle != 0L) {
            nativeTouchScroll(handle, event.rawY.toInt())
            render()
        }
        return super.onTouchEvent(event)
    }

    override fun onPause() {
        super.onPause()
        if (handle != 0L) nativeSetPaused(handle, 1)
    }

    override fun onResume() {
        super.onResume()
        if (handle != 0L) {
            nativeSetPaused(handle, 0)
            render()
        }
    }

    override fun onDestroy() {
        if (handle != 0L) {
            nativeDestroy(handle)
            handle = 0L
        }
        super.onDestroy()
    }

    private fun render() {
        if (handle == 0L) return
        val w = imageView?.width?.takeIf { it > 0 } ?: 360
        val h = imageView?.height?.takeIf { it > 0 } ?: 640
        val buffer = ByteArray(w * h * 4)
        if (nativeRenderInto(handle, buffer) != 0) return
        val bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
        bitmap.copyPixelsFromBuffer(java.nio.ByteBuffer.wrap(buffer))
        imageView?.setImageBitmap(bitmap)
    }

    private external fun nativeCreate(width: Int, height: Int): Long
    private external fun nativeLoadHtml(handle: Long, html: String): Int
    private external fun nativeRender(handle: Long): ByteArray?
    private external fun nativeRenderInto(handle: Long, out: ByteArray): Int
    private external fun nativeSetPaused(handle: Long, paused: Int): Int
    private external fun nativeTouchScroll(handle: Long, dy: Int): Int
    private external fun nativeImeCommit(handle: Long, text: String): Int
    private external fun nativeDestroy(handle: Long): Int

    companion object {
        init {
            System.loadLibrary("feather_android")
        }
    }
}
