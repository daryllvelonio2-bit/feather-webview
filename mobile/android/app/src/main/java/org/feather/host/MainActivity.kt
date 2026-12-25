package org.feather.host

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.util.TypedValue
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import android.window.OnBackInvokedCallback
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

/**
 * P3 Android consumer shell (M2/D-rows, ADR-006) on the plain
 * `android.app.Activity` host — no AppCompat, no AndroidX.
 *
 * Minimal chrome, all through the public `feather-webview` API via the
 * JNI seam in `mobile/feather-android` (ADR-007):
 * - Tabs (D3/FR-D1, minimal leg): open/close/select; each tab owns one
 *   engine handle. Reorder/pin/restore are later legs.
 * - Address bar (D2/FR-F3): IME "Go" or Go button loads via
 *   `load_url`; bare hosts gain `https://`, other text is a search
 *   query. `javascript:`/`vbscript:` are blocked by default (FR-F3)
 *   with a visible notice, never reaching the engine.
 * - Back button + system back (D1/FR-C4): calls `go_back`; the shell
 *   also keeps a per-tab URL stack so Back visibly returns to the
 *   previous address-bar load while engine history is reload-only.
 * - Touch scroll (M1): delta motions on the page view feed the
 *   engine's `touch_scroll`.
 * - Update button (M2 test leg): checks the latest GitHub release
 *   for a newer APK and opens it; falls back to the Actions page
 *   (CI test-APK artifacts) when no release APK exists yet.
 *
 * Engine crates keep `#![forbid(unsafe_code)]`; this host is the only
 * Kotlin consumer and uses no engine internals.
 */
class MainActivity : Activity() {

    private class Tab(
        val handle: Long,
        var url: String = HOME_URL,
        var title: String = "New tab",
        val history: MutableList<String> = mutableListOf(),
    )

    private val tabs = mutableListOf<Tab>()
    private var activeIndex: Int = 0

    private var tabStrip: LinearLayout? = null
    private var addressField: EditText? = null
    private var backButton: Button? = null
    private var updateButton: Button? = null
    private var imageView: ImageView? = null
    private var noticeView: TextView? = null
    private var lastTouchRawY: Float? = null

    private val activeTab: Tab?
        get() = tabs.getOrNull(activeIndex)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
        }

        // Tab strip (D3 minimal): chips + "+" new-tab button.
        tabStrip = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
        }
        val tabScroll = HorizontalScrollView(this).apply {
            isHorizontalScrollBarEnabled = false
            addView(tabStrip)
        }
        root.addView(tabScroll)

        // Address row (D2): back button, omnibox field, Go button.
        backButton = Button(this).apply {
            text = "‹ Back"
            isEnabled = false
            setOnClickListener { goBack() }
        }
        addressField = EditText(this).apply {
            hint = "Type a URL or search"
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_GO or
                EditorInfo.IME_FLAG_NO_ENTER_ACTION
            setOnEditorActionListener { _, actionId, event ->
                if (actionId == EditorInfo.IME_ACTION_GO ||
                    actionId == EditorInfo.IME_ACTION_DONE ||
                    actionId == EditorInfo.IME_ACTION_UNSPECIFIED &&
                    event?.keyCode == KeyEvent.KEYCODE_ENTER
                ) {
                    submitAddressBar()
                    true
                } else {
                    false
                }
            }
            setOnKeyListener { _, keyCode, event ->
                if (keyCode == KeyEvent.KEYCODE_ENTER &&
                    event.action == KeyEvent.ACTION_DOWN
                ) {
                    submitAddressBar()
                    true
                } else {
                    false
                }
            }
        }
        val goButton = Button(this).apply {
            text = "Go"
            setOnClickListener { submitAddressBar() }
        }
        val addressRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            addView(backButton)
            addView(
                addressField,
                LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f),
            )
            addView(goButton)
        }
        root.addView(addressRow)

        // Update button (M2 test leg): always visible so the owner can
        // pull the latest CI/release build themselves. Shows the
        // installed version; tapping checks GitHub for a newer release
        // APK, falling back to the Actions builds page (CI artifacts)
        // when no release APK is published yet.
        updateButton = Button(this).apply {
            text = "Update \u00b7 v" + currentVersionName()
            setOnClickListener { checkForUpdate() }
        }
        root.addView(updateButton)

        // Notice banner (FR-F3 + load errors): persistent until the next
        // successful load or an explicit dismiss tap — never Toast-only,
        // so a blocked/network failure is still visible on screenshot.
        noticeView = TextView(this).apply {
            textSize = 14f
            setTextColor(Color.parseColor("#B00020"))
            setBackgroundColor(Color.parseColor("#FFEBEE"))
            setPadding(16, 10, 16, 10)
            visibility = View.GONE
            setOnClickListener { hideNotice() }
        }
        root.addView(noticeView)

        // Page surface (M1): engine frames are blitted here.
        imageView = ImageView(this).apply {
            setOnTouchListener { _, event -> onPageTouch(event) }
        }
        root.addView(
            imageView,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f,
            ),
        )
        setContentView(root)

        // System Back (D1/FR-C4): the framework predictive-back
        // dispatcher (API 33+) is the modern path for this plain
        // Activity host — AndroidX `OnBackPressedCallback`/
        // `onBackPressedDispatcher` do not exist without AndroidX.
        // dispatchKeyEvent + onBackPressed below cover the
        // legacy/EMUI paths where the callback may not fire.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                OnBackInvokedCallback {
                    if (!handleSystemBack()) finish()
                },
            )
        }

        openTab()
    }

    // --- Tabs (D3 minimal leg) -------------------------------------------

    private fun openTab() {
        val metrics = resources.displayMetrics
        val handle = nativeCreate(metrics.widthPixels, metrics.heightPixels)
        if (handle == 0L) {
            Toast.makeText(this, "Engine failed to start", Toast.LENGTH_SHORT).show()
            return
        }
        val tab = Tab(handle)
        tabs.add(tab)
        activeIndex = tabs.lastIndex
        nativeLoadHtml(handle, HOME_HTML)
        syncTab(tab)
        rebuildTabStrip()
        syncAddressBar()
        updateBackButton()
        render()
    }

    private fun closeTab(index: Int) {
        val tab = tabs.getOrNull(index) ?: return
        tabs.removeAt(index)
        if (tab.handle != 0L) nativeDestroy(tab.handle)
        if (tabs.isEmpty()) {
            openTab()
            return
        }
        activeIndex = when {
            index < activeIndex -> activeIndex - 1
            index == activeIndex -> index.coerceAtMost(tabs.lastIndex)
            else -> activeIndex
        }
        rebuildTabStrip()
        syncAddressBar()
        updateBackButton()
        render()
    }

    private fun selectTab(index: Int) {
        if (tabs.getOrNull(index) == null || index == activeIndex) return
        activeIndex = index
        rebuildTabStrip()
        syncAddressBar()
        updateBackButton()
        render()
    }

    private fun rebuildTabStrip() {
        val strip = tabStrip ?: return
        strip.removeAllViews()
        tabs.forEachIndexed { index, tab ->
            val isActive = index == activeIndex
            val chip = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                setBackgroundColor(
                    if (isActive) Color.parseColor("#D8D8D8") else Color.TRANSPARENT,
                )
                setPadding(24, 12, 8, 12)
            }
            val label = TextView(this).apply {
                text = tab.title.ifBlank { tab.url }
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
                maxLines = 1
                setOnClickListener { selectTab(index) }
            }
            val close = TextView(this).apply {
                text = "  ×"
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
                setOnClickListener { closeTab(index) }
            }
            chip.addView(label)
            chip.addView(close)
            strip.addView(chip)
        }
        val newTab = Button(this).apply {
            text = "+"
            setOnClickListener { openTab() }
        }
        strip.addView(newTab)
    }

    // --- Address bar (D2) + dangerous-URL rule (FR-F3) ------------------

    private fun submitAddressBar() {
        val tab = activeTab ?: return
        val raw = addressField?.text?.toString().orEmpty()
        // Dismiss keyboard + focus first so the load is visible (and a
        // stuck IME cannot swallow the submission on some keyboards).
        addressField?.clearFocus()
        val imm =
            getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
        addressField?.windowToken?.let { imm?.hideSoftInputFromWindow(it, 0) }
        val normalized = normalizeUrl(raw)
        if (normalized == null) {
            // FR-F3: dangerous schemes are blocked by default, visibly.
            showNotice("Blocked dangerous URL — javascript:/vbscript: URLs are not loaded.")
            syncAddressBar()
            return
        }
        if (normalized.isNotBlank() && !normalized.equals(tab.url, ignoreCase = true)) {
            tab.history.add(tab.url)
        }
        loadIntoTab(tab, normalized)
    }

    private fun showNotice(message: String) {
        noticeView?.text = message
        noticeView?.visibility = View.VISIBLE
        // Keep the Toast too for the pre-navigation moment; the banner
        // is the durable signal.
        Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
    }

    private fun hideNotice() {
        noticeView?.visibility = View.GONE
    }

    /**
     * Normalize address-bar input to a `load_url`-able URL, or `null`
     * when the input is a dangerous scheme (FR-F3: `javascript:` /
     * `vbscript:` blocked by default, never sent to the engine).
     */
    private fun normalizeUrl(raw: String): String? {
        val input = raw.trim()
        if (input.isEmpty()) return ""
        val lower = input.lowercase()
        if (lower.startsWith("javascript:") || lower.startsWith("vbscript:")) {
            return null
        }
        if (lower.contains("://") || lower.startsWith("about:") ||
            lower.startsWith("data:") || lower.startsWith("file:")
        ) {
            return input
        }
        return if (!input.contains(' ') && input.contains('.')) {
            "https://$input"
        } else {
            val query = java.net.URLEncoder.encode(input, "UTF-8").replace("+", "%20")
            "https://duckduckgo.com/?q=$query"
        }
    }

    private fun loadIntoTab(tab: Tab, url: String) {
        if (url.isEmpty()) return
        val rc = nativeLoadUrl(tab.handle, url)
        if (rc != 0) {
            // Trust the typed/normalized URL so the address bar shows
            // what was attempted (syncTab only adopts engine URLs).
            tab.url = url
            when (rc) {
                RC_BLOCKED -> showNotice("Blocked dangerous URL — javascript:/vbscript: URLs are not loaded.")
                RC_NET -> showNotice("Could not load $url — network error. Check the connection and try Go again.")
                RC_INVALID -> showNotice("Could not load $url — invalid URL.")
                else -> showNotice("Could not load $url.")
            }
            if (tab === activeTab) {
                syncAddressBar()
                updateBackButton()
                rebuildTabStrip()
                render()
            }
            return
        }
        hideNotice()
        syncTab(tab)
        // Engine loads keep the requested URL as current_url before
        // fetch on the http path; adopt the normalized target if the
        // engine has not (e.g. immediate failure page).
        if (tab.url.isBlank() || tab.url == HOME_URL) {
            tab.url = url
        }
        if (tab === activeTab) {
            syncAddressBar()
            updateBackButton()
            rebuildTabStrip()
            render()
        }
    }

    // --- Update check (M2 test leg) --------------------------------------
    // Owner-driven: tap Update -> check the latest GitHub release for an
    // APK newer than the installed versionName -> open its download in
    // the system browser (Android installs it). No release/APK yet
    // (current state) -> open the Actions page, where CI uploads the
    // latest test APK artifact (feather-android-lib-<sha>).

    private fun currentVersionName(): String = try {
        @Suppress("DEPRECATION")
        packageManager.getPackageInfo(packageName, 0).versionName ?: "unknown"
    } catch (e: Exception) {
        "unknown"
    }

    private fun checkForUpdate() {
        val button = updateButton ?: return
        button.isEnabled = false
        button.text = "Checking for updates\u2026"
        Thread {
            var latestTag: String? = null
            var downloadUrl: String? = null
            try {
                val conn = (URL(
                    "https://api.github.com/repos/daryllvelonio2-bit/" +
                        "feather-webview/releases/latest",
                ).openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    setRequestProperty("Accept", "application/vnd.github+json")
                    connectTimeout = 10_000
                    readTimeout = 10_000
                }
                if (conn.responseCode == HttpURLConnection.HTTP_OK) {
                    val json = JSONObject(
                        conn.inputStream.bufferedReader().use { it.readText() },
                    )
                    latestTag = json.optString("tag_name").takeIf { it.isNotBlank() }
                    val assets = json.optJSONArray("assets")
                    if (assets != null) {
                        for (i in 0 until assets.length()) {
                            val asset = assets.optJSONObject(i) ?: continue
                            if (asset.optString("name").endsWith(".apk")) {
                                downloadUrl = asset.optString("browser_download_url")
                                    .takeIf { it.isNotBlank() }
                                break
                            }
                        }
                    }
                }
            } catch (e: Exception) {
                // Fall through: the UI thread shows the CI-builds fallback.
            }
            val tag = latestTag
            val apk = downloadUrl
            runOnUiThread {
                button.isEnabled = true
                button.text = "Update \u00b7 v" + currentVersionName()
                when {
                    apk != null && tag != null && isNewer(tag, currentVersionName()) -> {
                        Toast.makeText(
                            this, "Update $tag found \u2014 opening download", Toast.LENGTH_LONG,
                        ).show()
                        openExternal(apk)
                    }
                    tag != null && !isNewer(tag, currentVersionName()) -> {
                        Toast.makeText(
                            this, "You are up to date (v${currentVersionName()})", Toast.LENGTH_LONG,
                        ).show()
                    }
                    else -> {
                        Toast.makeText(
                            this,
                            "No release APK yet \u2014 opening latest CI build",
                            Toast.LENGTH_LONG,
                        ).show()
                        openExternal(
                            "https://github.com/daryllvelonio2-bit/" +
                                "feather-webview/actions",
                        )
                    }
                }
            }
        }.start()
    }

    private fun isNewer(latestTag: String, installed: String): Boolean {
        fun parts(v: String) = v.trimStart('v').split('.')
            .mapNotNull { it.takeWhile { c -> c.isDigit() }.toIntOrNull() }
        val a = parts(latestTag)
        val b = parts(installed)
        for (i in 0 until maxOf(a.size, b.size)) {
            val x = a.getOrElse(i) { 0 }
            val y = b.getOrElse(i) { 0 }
            if (x != y) return x > y
        }
        return false
    }

    private fun openExternal(url: String) {
        try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        } catch (e: Exception) {
            Toast.makeText(this, "Could not open $url", Toast.LENGTH_SHORT).show()
        }
    }

    // --- Back (D1): engine go_back + shell URL stack --------------------

    private fun goBack() {
        val tab = activeTab ?: return
        nativeGoBack(tab.handle)
        val previous = if (tab.history.isNotEmpty()) {
            tab.history.removeAt(tab.history.lastIndex)
        } else {
            null
        }
        if (previous != null && previous.isNotBlank()) {
            // Engine history is reload-only in v1 (FR-C4); the shell
            // stack makes Back return to the previous entered URL.
            if (nativeLoadUrl(tab.handle, previous) == 0) {
                syncTab(tab)
            } else {
                tab.url = previous
            }
        }
        syncAddressBar()
        updateBackButton()
        rebuildTabStrip()
        render()
    }

    /** Returns true when Back was consumed as in-page navigation. */
    private fun handleSystemBack(): Boolean {
        val tab = activeTab ?: return false
        if (canGoBack(tab)) {
            goBack()
            return true
        }
        return false
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN &&
            event.keyCode == KeyEvent.KEYCODE_BACK
        ) {
            // IME-shown first press hides the keyboard and never reaches
            // onBackPressed; consume the follow-up press here too.
            if (handleSystemBack()) return true
        }
        return super.dispatchKeyEvent(event)
    }

    private fun canGoBack(tab: Tab): Boolean =
        tab.history.isNotEmpty() || nativeCanGoBack(tab.handle) == 1

    private fun updateBackButton() {
        val tab = activeTab
        backButton?.isEnabled = tab != null && canGoBack(tab)
    }

    @Suppress("DEPRECATION")
    override fun onBackPressed() {
        if (!handleSystemBack()) {
            super.onBackPressed()
        }
    }

    // --- Page surface: touch scroll (M1) + render -----------------------

    private fun onPageTouch(event: MotionEvent): Boolean {
        val tab = activeTab ?: return false
        when (event.actionMasked) {
            // Claim DOWN so the framework keeps routing MOVE/UP to this
            // listener; returning false here drops the whole gesture.
            MotionEvent.ACTION_DOWN -> {
                lastTouchRawY = event.rawY
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                val last = lastTouchRawY
                lastTouchRawY = event.rawY
                if (last != null) {
                    // Finger up = content up: negated raw delta.
                    nativeTouchScroll(tab.handle, (last - event.rawY).toInt())
                    render()
                }
                return true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> lastTouchRawY = null
        }
        return false
    }

    private fun render() {
        val tab = activeTab ?: return
        if (tab.handle == 0L) return
        val w = imageView?.width?.takeIf { it > 0 } ?: 360
        val h = imageView?.height?.takeIf { it > 0 } ?: 640
        val buffer = ByteArray(w * h * 4)
        if (nativeRenderInto(tab.handle, buffer) != 0) return
        val bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
        bitmap.copyPixelsFromBuffer(java.nio.ByteBuffer.wrap(buffer))
        imageView?.setImageBitmap(bitmap)
    }

    // --- Sync helpers -----------------------------------------------------

    private fun syncTab(tab: Tab) {
        nativeCurrentUrl(tab.handle)?.takeIf { it.isNotBlank() }?.let { tab.url = it }
        nativeTitle(tab.handle)?.takeIf { it.isNotBlank() }?.let { tab.title = it }
    }

    private fun syncAddressBar() {
        val tab = activeTab ?: return
        addressField?.setText(tab.url)
        addressField?.setSelection(addressField?.text?.length ?: 0)
    }

    // --- Lifecycle ----------------------------------------------------------

    override fun onPause() {
        super.onPause()
        activeTab?.let { if (it.handle != 0L) nativeSetPaused(it.handle, 1) }
    }

    override fun onResume() {
        super.onResume()
        activeTab?.let {
            if (it.handle != 0L) {
                nativeSetPaused(it.handle, 0)
                render()
            }
        }
    }

    override fun onDestroy() {
        for (tab in tabs) {
            if (tab.handle != 0L) nativeDestroy(tab.handle)
        }
        tabs.clear()
        super.onDestroy()
    }

    // --- JNI seam (mobile/feather-android, ADR-007) -----------------------
    // Public feather-webview API only: create/load_html/load_url/
    // go_back/can_go_back/current_url/title/touch_scroll/pause/render.

    private external fun nativeCreate(width: Int, height: Int): Long
    private external fun nativeLoadHtml(handle: Long, html: String): Int
    private external fun nativeLoadUrl(handle: Long, url: String): Int
    private external fun nativeGoBack(handle: Long): Int
    private external fun nativeCanGoBack(handle: Long): Int
    private external fun nativeCurrentUrl(handle: Long): String?
    private external fun nativeTitle(handle: Long): String?
    private external fun nativeRenderInto(handle: Long, out: ByteArray): Int
    private external fun nativeSetPaused(handle: Long, paused: Int): Int
    private external fun nativeTouchScroll(handle: Long, dy: Int): Int
    private external fun nativeDestroy(handle: Long): Int

    companion object {
        // nativeLoadUrl codes (mobile/feather-android): 0 ok,
        // -6 blocked scheme, -7 network, -8 invalid URL, -3 other.
        private const val RC_BLOCKED = -6
        private const val RC_NET = -7
        private const val RC_INVALID = -8

        private const val HOME_URL = "about:blank"
        private const val HOME_HTML =
            "<!doctype html><title>Feather Android</title>" +
                "<h1 style='color:#000'>Feather on Android</h1>" +
                "<p style='color:#333'>P3 consumer shell: type a URL above, " +
                "open a tab with +, scroll the page, or tap Update " +
                "to get the latest build.</p>"

        init {
            System.loadLibrary("feather_android")
        }
    }
}
