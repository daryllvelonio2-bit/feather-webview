package org.feather.host

import android.app.Activity
import android.app.DownloadManager
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Typeface
import android.net.Uri
import android.speech.RecognizerIntent
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.content.SharedPreferences
import android.util.TypedValue
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.GridLayout
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import android.window.OnBackInvokedCallback
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executors

/**
 * P3 Android consumer shell (M2/D-rows, ADR-006) on the plain
 * `android.app.Activity` host — no AppCompat, no AndroidX.
 *
 * Chrome copies the reference design 1:1 (2026-12-26):
 * - 01 Home & Spaces: Personal pill + "32 Trackers Blocked" pill +
 *   history icon (dialog); "Spaces" chips (selection is live state);
 *   "Pinned Sites" 4x2 tile grid; "Continue Reading /
 *   Recent" list; bottom search bar + nav row (back / forward /
 *   grid / tabs badge / dots).
 * - 02 Active Reading: top bar (lock + host, Aa menu); paper
 *   surface; floating bottom bar (Aa, centered URL + shield, share)
 *   + nav row (back / forward / home / tabs / dots).
 * Wired to real engine functions: search/URL entry, back, tabs
 * (badge + grid open a tab-switcher dialog; count badge is live),
 * pinned/recent taps load real URLs, home icon returns to the home
 * screen, update check lives in the dots menu. Forward history,
 * share, link taps, find-in-page, zoom, dark mode, reload, copy URL,
 * open-in-browser, voice search, QR scan, trackers dialog, and
 * history dialog are all wired; no placeholder toasts remain.
 *
 * Engine calls go through the public `feather-webview` API via the
 * JNI seam in `mobile/feather-android` (ADR-007); address entry
 * still blocks `javascript:`/`vbscript:` by default (FR-F3).
 */
class MainActivity : Activity() {

    private class Tab(
        val handle: Long,
        var url: String = HOME_URL,
        var title: String = "New tab",
        val history: MutableList<String> = mutableListOf(),
        val forwardHistory: MutableList<String> = mutableListOf(),
        var space: String = "Personal",
        var isPrivate: Boolean = false,
        @Volatile var loading: Boolean = false,
        @Volatile var loadGen: Long = 0L,
        val engineLock: Any = Any(),
        @Volatile var destroyed: Boolean = false,
        @Volatile var dumpedOnce: Boolean = false,
        @Volatile var renderFrames: Int = 0,
    )

    private val engineExec = Executors.newSingleThreadExecutor { r ->
        Thread(null, r, "feather-engine", 8L * 1024 * 1024).apply { isDaemon = true }
    }
    private val pumpHandler = android.os.Handler(android.os.Looper.getMainLooper())
    private val postLoadPumpDelaysMs = longArrayOf(
        80L, 180L, 320L, 500L, 750L, 1050L, 1400L, 1850L, 2400L, 3100L, 4000L, 5200L,
        6800L, 8800L, 11500L, 15000L, 19500L, 26000L, 34000L, 45000L, 60000L, 80000L,
        105000L, 135000L, 170000L
    )

    private val postTapPumpDelaysMs = longArrayOf(16L, 48L, 120L, 260L, 500L, 900L, 1400L, 2000L, 2800L, 3800L)

    private fun schedulePostTapPumps(tab: Tab) {
        for (delay in postTapPumpDelaysMs) {
            pumpHandler.postDelayed({
                if (tab.destroyed || tab !== activeTab || tab.loading || isHome()) {
                    return@postDelayed
                }
                render()
            }, delay)
        }
    }

    private fun schedulePostLoadPumps(tab: Tab, gen: Long) {
        for (delay in postLoadPumpDelaysMs) {
            pumpHandler.postDelayed({
                if (tab.destroyed || tab.loadGen != gen || tab !== activeTab || tab.loading || isHome()) {
                    return@postDelayed
                }
                render()
            }, delay)
        }
    }
    private var renderBitmap: Bitmap? = null

    private val tabs = mutableListOf<Tab>()
    private var activeIndex: Int = 0
    private var space: String = "Personal"
    private var recentsContainer: LinearLayout? = null

    // Views (reference-design chrome)
    private var homeScroll: ScrollView? = null
    private var readingTop: FrameLayout? = null
    private var readingUrlTop: TextView? = null
    private var imageView: ImageView? = null
    private var noticeView: TextView? = null
    private var homeSearchRow: FrameLayout? = null
    private var readingFloatRow: LinearLayout? = null
    private var readingUrlFloat: TextView? = null
    private var addressField: EditText? = null
    private var backBtn: ImageButton? = null
    private var forwardBtn: ImageButton? = null
    private var centerBtn: ImageButton? = null
    private var tabsBadge: TextView? = null
    private var spacesRowRef: LinearLayout? = null
    private var lastTouchRawY: Float? = null
    private var surfaceWidthPx: Int = 0
    private var surfaceHeightPx: Int = 0
    private var darkMode: Boolean = false
    private var trackersLabel: TextView? = null
    private var httpsOnly: Boolean = true
    private var allowThirdPartyCookies: Boolean = false
    private var highContrast: Boolean = false
    private var textScalePct: Int = 100
    private val globalHistory: MutableList<String> = mutableListOf()
    private var scaleDetector: ScaleGestureDetector? = null
    private var scaling: Boolean = false
    private var privateMode: Boolean = false
    private var lockView: ImageView? = null
    private var longPressRunnable: Runnable? = null
    private var pullAccum: Float = 0f

    private val activeTab: Tab?
        get() = tabs.getOrNull(activeIndex)

    private fun dp(v: Int): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP, v.toFloat(), resources.displayMetrics,
        ).toInt()

    private fun text(
        s: String,
        size: Float,
        color: Int = Color.parseColor("#1C1C1E"),
        bold: Boolean = false,
        serif: Boolean = false,
    ): TextView = TextView(this).apply {
        text = s
        textSize = size
        setTextColor(color)
        typeface = when {
            serif -> Typeface.create(Typeface.SERIF, if (bold) Typeface.BOLD else Typeface.NORMAL)
            bold -> Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD)
            else -> Typeface.SANS_SERIF
        }
    }

    private fun iconBtn(res: Int, desc: String, onClick: () -> Unit): ImageButton =
        ImageButton(this).apply {
            setImageResource(res)
            contentDescription = desc
            background = null
            setPadding(dp(10), dp(10), dp(10), dp(10))
            scaleType = ImageView.ScaleType.FIT_CENTER
            setOnClickListener { onClick() }
        }

    private var rootBaseBottomPadding: Int? = null

    private fun applyWindowInsets(root: View) {
        // The virtual-display system navigation bar overlays the bottom
        // 53 px on this device. Lift our bottom-pinned chrome above it
        // (and above the IME) by padding the root; the base bottom
        // padding is captured once so repeated inset events are
        // idempotent instead of accumulating.
        val baseBottom = rootBaseBottomPadding ?: root.paddingBottom.also {
            rootBaseBottomPadding = it
        }
        root.setOnApplyWindowInsetsListener { _, insets ->
            val navBar = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                insets.getInsets(WindowInsets.Type.navigationBars()).bottom
            } else {
                @Suppress("DEPRECATION") insets.systemWindowInsetBottom
            }
            val ime = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                insets.getInsets(WindowInsets.Type.ime()).bottom
            } else {
                0
            }
            root.setPadding(
                root.paddingLeft,
                root.paddingTop,
                root.paddingRight,
                baseBottom + maxOf(navBar, ime),
            )
            insets
        }
        root.requestApplyInsets()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.navigationBarColor = Color.WHITE
        window.statusBarColor = Color.WHITE

        val root = FrameLayout(this).apply {
            setBackgroundColor(Color.parseColor("#FBFBFC"))
        }

        // ---- Home screen (01) ----
        homeScroll = ScrollView(this).apply {
            isFillViewport = true
            setBackgroundColor(Color.parseColor("#FBFBFC"))
        }
        val home = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(16), dp(12), dp(16), dp(8))
        }
        homeScroll?.addView(home)
        root.addView(
            homeScroll,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            ),
        )

        // ---- Reading surface (added BEFORE chrome so top/bottom bars
        // stay on top in the FrameLayout z-order and receive taps;
        // adding it after them covered the buttons behind the page) ----
        imageView = ImageView(this).apply {
            setOnTouchListener { _, event -> onPageTouch(event) }
            visibility = View.GONE
        }
        root.addView(
            imageView,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            ).apply {
                topMargin = dp(48)
                bottomMargin = dp(126)
            },
        )

        // Top pills row: Personal ▾ | shield 32 Trackers Blocked | history
        val pills = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        home.addView(pills)
        val personalPill = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            background = resources.getDrawable(R.drawable.bg_pill, theme)
            setPadding(dp(14), dp(7), dp(10), dp(7))
            gravity = Gravity.CENTER_VERTICAL
        }
        personalPill.addView(text("Personal", 13f))
        personalPill.addView(text(" ▾", 11f, Color.parseColor("#636366")))
        personalPill.setOnClickListener {
            AlertDialog.Builder(this)
                .setTitle("Space")
                .setItems(SPACES.toTypedArray()) { _, which ->
                    selectSpace(SPACES[which])
                }
                .show()
        }
        pills.addView(
            personalPill,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(8) },
        )
        val trackersPill = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            background = resources.getDrawable(R.drawable.bg_pill, theme)
            setPadding(dp(12), dp(6), dp(14), dp(6))
            gravity = Gravity.CENTER_VERTICAL
        }
        val shield = ImageView(this).apply {
            setImageResource(R.drawable.ic_shield_placeholder)
            val s = dp(16)
            layoutParams = LinearLayout.LayoutParams(s, s)
        }
        trackersPill.addView(shield)
        trackersLabel = text(
            if (allowThirdPartyCookies) " 3P Cookies Allowed" else " 3P Cookies Blocked",
            13f,
        )
        trackersPill.addView(trackersLabel)
        trackersPill.setOnClickListener { showTrackersDialog() }
        pills.addView(
            trackersPill,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { marginEnd = dp(4) },
        )
        pills.addView(iconBtn(R.drawable.ic_history_placeholder, "History") {
            showHistory()
        })

        // Spaces chips
        home.addView(text("Spaces", 15f, bold = true).apply {
            setPadding(0, dp(20), 0, dp(10))
        })
        val spacesRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        home.addView(spacesRow)
        buildSpacesRow(spacesRow)

        // Pinned Sites 4x2 grid
        home.addView(text("Pinned Sites", 15f, bold = true).apply {
            setPadding(0, dp(24), 0, dp(12))
        })
        home.addView(buildPinnedGrid())

        // Continue Reading / Recent (live: rebuilt from global history
        // whenever chrome refreshes; seeds show until first loads land)
        home.addView(text("Continue Reading / Recent", 15f, bold = true).apply {
            setPadding(0, dp(24), 0, dp(6))
        })
        recentsContainer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
        }
        home.addView(recentsContainer)
        refreshRecents()

        // ---- Bottom stack (shared): search/float row + nav row ----
        // Clearance floor: the virtual-display system navigation bar
        // overlays the bottom ~53 px and window-inset padding on the
        // root did not lift Gravity.BOTTOM children out of it on this
        // device (icons measured at y≈1480-1510, taps changed 0 px).
        // Reserve bottom space on the stack itself so the nav row
        // always sits above the system bar.
        val bottom = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.parseColor("#FBFBFC"))
            elevation = dp(4).toFloat()
            setPadding(dp(16), dp(6), dp(16), dp(6) + dp(28))
        }
        root.addView(
            bottom,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM,
            ),
        )

        // Notice banner (FR-F3 + load errors), stacked flush above the bar.
        noticeView = TextView(this).apply {
            textSize = 13f
            setTextColor(Color.parseColor("#B00020"))
            setBackgroundColor(Color.parseColor("#FFEBEE"))
            setPadding(dp(12), dp(6), dp(12), dp(6))
            visibility = View.GONE
            setOnClickListener { hideNotice() }
        }
        bottom.addView(
            noticeView,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(6) },
        )

        // Home search row: magnifier | Search or enter URL | mic | scan
        homeSearchRow = FrameLayout(this).apply {
            background = resources.getDrawable(R.drawable.bg_search, theme)
            elevation = dp(2).toFloat()
        }
        val searchInner = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(6), 0, dp(4), 0)
        }
        val searchIcon = ImageView(this).apply {
            setImageResource(R.drawable.ic_search)
            val s = dp(20)
            layoutParams = LinearLayout.LayoutParams(s, s)
                .apply { marginStart = dp(8); marginEnd = dp(6) }
        }
        searchInner.addView(searchIcon)
        addressField = EditText(this).apply {
            hint = "Search or enter URL"
            setHintTextColor(Color.parseColor("#8E8E93"))
            textSize = 15f
            setTextColor(Color.parseColor("#1C1C1E"))
            background = null
            isSingleLine = true
            setSelectAllOnFocus(true)
            imeOptions = EditorInfo.IME_ACTION_GO or EditorInfo.IME_FLAG_NO_ENTER_ACTION
            setOnEditorActionListener { _, actionId, event ->
                if (actionId == EditorInfo.IME_ACTION_GO ||
                    actionId == EditorInfo.IME_ACTION_DONE ||
                    actionId == EditorInfo.IME_ACTION_UNSPECIFIED &&
                    event?.keyCode == KeyEvent.KEYCODE_ENTER
                ) {
                    submitAddressBar(); true
                } else false
            }
            setOnKeyListener { _, keyCode, event ->
                if (keyCode == KeyEvent.KEYCODE_ENTER &&
                    event.action == KeyEvent.ACTION_DOWN
                ) {
                    submitAddressBar(); true
                } else false
            }
        }
        searchInner.addView(
            addressField,
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
        )
        searchInner.addView(iconBtn(R.drawable.ic_mic_placeholder, "Voice search") {
            startVoiceSearch()
        })
        searchInner.addView(iconBtn(R.drawable.ic_scan_placeholder, "Scan QR") {
            startScan()
        })
        homeSearchRow?.addView(searchInner)
        bottom.addView(homeSearchRow)

        // Reading floating bar: Aa | lock-less centered host + shield | share
        readingFloatRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = resources.getDrawable(R.drawable.bg_floatbar, theme)
            elevation = dp(3).toFloat()
            setPadding(dp(8), dp(4), dp(8), dp(4))
            visibility = View.GONE
        }
        val aaFloat = text("Aa", 15f).apply {
            background = resources.getDrawable(R.drawable.bg_aa, theme)
            setPadding(dp(10), dp(5), dp(10), dp(5))
            setOnClickListener { showAaMenu() }
        }
        readingFloatRow?.addView(aaFloat)
        val floatCenter = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
        }
        readingUrlFloat = text("", 14f).apply {
            gravity = Gravity.CENTER
            setOnClickListener { goHome() }
        }
        floatCenter.addView(readingUrlFloat)
        val floatShield = ImageView(this).apply {
            setImageResource(R.drawable.ic_shield_placeholder)
            val s = dp(15)
            layoutParams = LinearLayout.LayoutParams(s, s)
                .apply { marginStart = dp(6) }
        }
        floatCenter.addView(floatShield)
        floatShield.setOnClickListener { showTrackersDialog() }
        floatCenter.setOnClickListener { goHome() }
        readingFloatRow?.addView(
            floatCenter,
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
        )
        readingFloatRow?.addView(
            iconBtn(R.drawable.ic_share_placeholder, "Share") { shareCurrentPage() },
        )
        bottom.addView(readingFloatRow)

        // Nav row: back | forward | center(grid/home) | tabs badge | dots
        val nav = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(2), 0, 0)
        }
        backBtn = iconBtn(R.drawable.ic_chevron_left_placeholder, "Back") { goBack() }
        forwardBtn = iconBtn(R.drawable.ic_chevron_right_placeholder, "Forward") {
            goForward()
        }
        centerBtn = iconBtn(R.drawable.ic_grid_placeholder, "Home / tabs") {
            if (isHome()) showTabSwitcher() else goHome()
        }
        val tabsWrap = FrameLayout(this).apply {
            setOnClickListener { showTabSwitcher() }
        }
        val tabsIcon = ImageView(this).apply {
            setImageResource(R.drawable.ic_grid_placeholder)
            visibility = View.GONE
        }
        tabsWrap.addView(tabsIcon)
        tabsBadge = text("1", 12f, bold = true).apply {
            gravity = Gravity.CENTER
            background = resources.getDrawable(R.drawable.bg_tabs_badge, theme)
            val s = dp(26)
            layoutParams = FrameLayout.LayoutParams(s, s, Gravity.CENTER)
            setOnClickListener { showTabSwitcher() }
        }
        tabsWrap.addView(tabsBadge)
        val dotsBtn = iconBtn(R.drawable.ic_dots_placeholder, "Menu") { showDotsMenu() }
        val spacer = View(this)
        nav.addView(backBtn, LinearLayout.LayoutParams(0, dp(44), 1f))
        nav.addView(forwardBtn, LinearLayout.LayoutParams(0, dp(44), 1f))
        nav.addView(centerBtn, LinearLayout.LayoutParams(0, dp(44), 1f))
        nav.addView(tabsWrap, LinearLayout.LayoutParams(0, dp(44), 1f))
        nav.addView(dotsBtn, LinearLayout.LayoutParams(0, dp(44), 1f))
        bottom.addView(nav)

        // ---- Reading top bar (02): lock + host ......... Aa ----
        readingTop = FrameLayout(this).apply {
            setBackgroundColor(Color.parseColor("#FBFBFC"))
            setPadding(dp(16), dp(10), dp(16), dp(10))
            visibility = View.GONE
        }
        val topInner = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val lock = ImageView(this).apply {
            lockView = this
            setImageResource(R.drawable.ic_lock)
            val s = dp(14)
            layoutParams = LinearLayout.LayoutParams(s, s)
                .apply { marginEnd = dp(6) }
        }
        lock.setOnClickListener { showPrivacyDialog() }
        topInner.addView(lock)
        readingUrlTop = text("", 13f, Color.parseColor("#636366"))
        topInner.addView(readingUrlTop)
        readingTop?.addView(topInner)
        val aaTop = text("Aa", 12f).apply {
            background = resources.getDrawable(R.drawable.bg_aa, theme)
            setPadding(dp(8), dp(4), dp(8), dp(4))
            setOnClickListener { showAaMenu() }
        }
        readingTop?.addView(aaTop, FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT,
            ViewGroup.LayoutParams.WRAP_CONTENT,
            Gravity.END or Gravity.CENTER_VERTICAL,
        ))
        root.addView(
            readingTop,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP,
            ),
        )

        loadPrefs()
        setContentView(root)
        applyWindowInsets(root)
        scaleDetector = ScaleGestureDetector(this, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScaleBegin(detector: ScaleGestureDetector): Boolean {
                scaling = true
                return true
            }

            override fun onScaleEnd(detector: ScaleGestureDetector) {
                scaling = false
            }

            override fun onScale(detector: ScaleGestureDetector): Boolean {
                val tab = activeTab ?: return false
                if (isHome()) return false
                val next = (nativeGetZoom(tab.handle) * detector.scaleFactor)
                    .coerceIn(0.25f, 5.0f)
                if (nativeSetZoom(tab.handle, next) == 0) render()
                return true
            }
        })

        root.post {
            val w = imageView?.width?.takeIf { it > 0 }
                ?: metricsSurfaceWidth()
            val h = imageView?.height?.takeIf { it > 0 }
                ?: metricsSurfaceHeight()
            surfaceWidthPx = w
            surfaceHeightPx = h
            if (tabs.isEmpty()) openTab()
        }

        root.viewTreeObserver.addOnGlobalLayoutListener {
            val w = imageView?.width?.takeIf { it > 0 } ?: 0
            val h = imageView?.height?.takeIf { it > 0 } ?: 0
            if (w > 0 && h > 0 && (w != surfaceWidthPx || h != surfaceHeightPx)) {
                surfaceWidthPx = w
                surfaceHeightPx = h
                for (tab in tabs) {
                    if (tab.handle != 0L) nativeSetSize(tab.handle, w, h)
                }
                if (!isHome()) render()
            }
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                OnBackInvokedCallback {
                    if (!handleSystemBack()) finish()
                },
            )
        }
        val launchUrl = intent?.getStringExtra("url")?.trim()
        if (!launchUrl.isNullOrBlank()) {
            root.post {
                normalizeUrl(launchUrl)?.let { loadUrlDirect(it) }
            }
        }
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        val launchUrl = intent?.getStringExtra("url")?.trim()
        if (!launchUrl.isNullOrBlank()) {
            normalizeUrl(launchUrl)?.let { loadUrlDirect(it) }
        }
    }

    private fun metricsSurfaceWidth(): Int =
        resources.displayMetrics.widthPixels.takeIf { it > 0 } ?: 360

    private fun metricsSurfaceHeight(): Int =
        resources.displayMetrics.heightPixels.takeIf { it > 0 } ?: 640

    // --- Home building blocks ------------------------------------------

    private fun selectSpace(name: String) {
        space = name
        rebuildSpacesRow()
        activeTab?.space = name
        updateChrome()
        // Space selection is live state (chip highlight + pill); pinned
        // content is shared across spaces in this shell leg.
    }

    private fun rebuildSpacesRow() {
        val row = spacesRowRef ?: return
        row.removeAllViews()
        buildSpacesRow(row)
    }

    private fun buildSpacesRow(row: LinearLayout) {
        spacesRowRef = row
        for (name in SPACES) {
            val selected = name == space
            val chip = TextView(this).apply {
                text = name
                textSize = 13f
                setTextColor(
                    if (selected) Color.parseColor("#2F5D8A") else Color.parseColor("#1C1C1E"),
                )
                background = resources.getDrawable(
                    if (selected) R.drawable.bg_chip_selected else R.drawable.bg_chip, theme,
                )
                setPadding(dp(16), dp(7), dp(16), dp(7))
                setOnClickListener { selectSpace(name) }
            }
            row.addView(
                chip,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                ).apply { marginEnd = dp(8) },
            )
        }
    }

    private fun pinnedTile(
        glyph: String, label: String, url: String, color: Int, serif: Boolean = false,
    ): View {
        val cell = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            setPadding(dp(4), dp(2), dp(4), dp(8))
        }
        val box = TextView(this).apply {
            text = glyph
            textSize = 20f
            setTextColor(color)
            gravity = Gravity.CENTER
            typeface = if (serif) {
                Typeface.create(Typeface.SERIF, Typeface.BOLD)
            } else {
                Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD)
            }
            background = resources.getDrawable(R.drawable.bg_tile, theme)
            val s = dp(52)
            layoutParams = LinearLayout.LayoutParams(s, s)
        }
        cell.addView(box)
        cell.addView(text(label, 9f, Color.parseColor("#636366"), bold = true).apply {
            setPadding(0, dp(5), 0, 0)
            gravity = Gravity.CENTER
        })
        cell.setOnClickListener { loadUrlDirect(url) }
        return cell
    }

    private fun buildPinnedGrid(): View {
        val grid = GridLayout(this).apply {
            columnCount = 4
            rowCount = 2
            useDefaultMargins = false
        }
        val ink = Color.parseColor("#1C1C1E")
        val tiles = listOf(
            pinnedTile("W", "WIKIPEDIA", "https://en.wikipedia.org/", ink, serif = true),
            pinnedTile("G", "GITHUB", "https://github.com/", ink),
            pinnedTile("≣", "SUBSTACK", "https://substack.com/", Color.parseColor("#FF6719")),
            pinnedTile("N", "NOTION", "https://www.notion.so/", ink, serif = true),
            pinnedTile("T", "NYTIMES", "https://www.nytimes.com/", ink, serif = true),
            pinnedTile("M", "MDN", "https://developer.mozilla.org/", ink),
            pinnedTile("▶", "YOUTUBE", "https://www.youtube.com/", Color.parseColor("#FF0033")),
            pinnedTile("F", "FIGMA", "https://www.figma.com/", Color.parseColor("#1E1E1E")),
        )
        tiles.forEach { tile ->
            tile.layoutParams = GridLayout.LayoutParams().apply {
                width = 0
                height = ViewGroup.LayoutParams.WRAP_CONTENT
                columnSpec = GridLayout.spec(GridLayout.UNDEFINED, 1f)
            }
            grid.addView(tile)
        }
        return grid
    }

    private fun refreshRecents() {
        val box = recentsContainer ?: return
        box.removeAllViews()
        val entries = globalHistory
            .filter { it.isNotBlank() && it != HOME_URL }
            .distinct()
            .reversed()
            .take(3)
        if (entries.isEmpty()) {
            box.addView(
                buildRecentRow(
                    "W", Color.parseColor("#000000"), true,
                    "The Evolution of Typography", "4m ago",
                    "https://en.wikipedia.org/wiki/Typography",
                ),
            )
            box.addView(buildRecentRow("⚛", Color.parseColor("#149ECA"), false,
                "React 19 Server Components", "2h ago", "https://react.dev/blog"))
            box.addView(buildRecentRow("▦", Color.parseColor("#4A6FA5"), false,
                "Web Standards in 2026", "Yesterday",
                "https://developer.mozilla.org/"))
            return
        }
        for (url in entries) {
            val host = hostOf(url).uppercase()
            val glyph = host.firstOrNull()?.toString() ?: "•"
            box.addView(buildRecentRow(glyph, Color.parseColor("#1C1C1E"), false, url, "", url))
        }
    }

    private fun buildRecentRow(
        glyph: String, color: Int, serif: Boolean,
        title: String, whenText: String, url: String,
    ): View {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(2), dp(10), dp(2), dp(10))
            setOnClickListener { loadUrlDirect(url) }
        }
        row.addView(text(glyph, 18f, color, bold = true, serif = serif).apply {
            layoutParams = LinearLayout.LayoutParams(
                dp(30), ViewGroup.LayoutParams.WRAP_CONTENT,
            )
        })
        val col = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        col.addView(text(title, 14f))
        col.addView(text(whenText, 12f, Color.parseColor("#8E8E93")))
        row.addView(col)
        return row
    }

    private fun loadUrlDirect(url: String) {
        activeTab?.let { if (it.handle != 0L) nativeClearFind(it.handle) }
        val tab = activeTab ?: return
        if (url == tab.url) {
            updateChrome()
            return
        }
        tab.history.add(tab.url)
        tab.forwardHistory.clear()
        loadIntoTab(tab, url)
    }

    // --- Chrome state (home vs reading) ---------------------------------

    private fun isHome(): Boolean {
        val tab = activeTab ?: return true
        return tab.url == HOME_URL || tab.url.isBlank()
    }

    private fun updateChrome() {
        val home = isHome()
        homeScroll?.visibility = if (home) View.VISIBLE else View.GONE
        imageView?.visibility = if (home) View.GONE else View.VISIBLE
        readingTop?.visibility = if (home) View.GONE else View.VISIBLE
        homeSearchRow?.visibility = if (home) View.VISIBLE else View.GONE
        readingFloatRow?.visibility = if (home) View.GONE else View.VISIBLE
        centerBtn?.setImageResource(
            if (home) R.drawable.ic_grid_placeholder else R.drawable.ic_home_placeholder,
        )
        updateBackButton()
        refreshReadingUrls()
        tabsBadge?.text = tabs.filter { it.space == space }.size.toString()
        lockView?.alpha = if (httpsOnly) 1f else 0.45f
        trackersLabel?.text = when {
            activeTab?.loading == true -> " Loading…"
            allowThirdPartyCookies -> " 3P Cookies Allowed"
            else -> " 3P Cookies Blocked"
        }
    }

    private fun hostOf(url: String): String = try {
        Uri.parse(url).host ?: url
    } catch (e: Exception) {
        url
    }

    private fun refreshReadingUrls() {
        val tab = activeTab ?: return
        val host = hostOf(tab.url)
        readingUrlTop?.text = host
        readingUrlFloat?.text = host
    }

    // --- Tabs / tab switcher (badge + grid) ----------------------------

    private fun showTabSwitcher() {
        if (tabs.isEmpty()) return
        val visible = tabs.withIndex().filter { it.value.space == space }
        val labels = visible.map { (i, t) ->
            val here = if (i == activeIndex) " •" else ""
            val priv = if (t.isPrivate) "🔒 " else ""
            "$priv${t.title.ifBlank { t.url }}$here"
        }.toMutableList().apply { add("+ New tab"); add("New private tab") }
        AlertDialog.Builder(this)
            .setTitle("Tabs (${tabs.size})")
            .setItems(labels.toTypedArray()) { _, which ->
                when {
                    which == labels.lastIndex -> openTab(isPrivate = true)
                    which == labels.lastIndex - 1 -> openTab(isPrivate = false)
                    else -> {
                        val picked = visible.getOrNull(which)
                        if (picked != null) selectTab(picked.index)
                    }
                }
            }
            .setNeutralButton("Close this tab") { _, _ ->
                closeTab(activeIndex)
            }
            .setNegativeButton("Close", null)
            .show()
    }

    private fun showDotsMenu() {
        val tab = activeTab
        val items = arrayOf(
            "Find in page",
            "Zoom",
            if (darkMode) "Light mode" else "Dark mode",
            "Reload",
            "Copy URL",
            "Open in browser",
            "Share page",
            if (httpsOnly) "HTTPS-only: on" else "HTTPS-only: off",
            "Third-party cookies",
            "Downloads",
            if (privateMode) "Private tabs: on" else "Private tabs: off",
            if (highContrast) "High contrast: on" else "High contrast: off",
            "Check for updates · v" + currentVersionName(),
            "New tab",
        )
        AlertDialog.Builder(this)
            .setTitle("Feather")
            .setItems(items) { _, which ->
                when (which) {
                    0 -> showFindDialog()
                    1 -> showZoomDialog()
                    2 -> toggleDarkMode()
                    3 -> {
                        reloadActive()
                    }
                    4 -> copyCurrentUrl()
                    5 -> {
                        val url = tab?.url.orEmpty()
                        if (url.isNotBlank() && url != HOME_URL) openExternal(url)
                        else Toast.makeText(this, "Nothing to open on the home screen", Toast.LENGTH_SHORT).show()
                    }
                    6 -> shareCurrentPage()
                    7 -> toggleHttpsOnly()
                    8 -> showCookiePolicyDialog()
                    9 -> showDownloadsDialog()
                    10 -> {
                        privateMode = !privateMode
                        savePrefs()
                        Toast.makeText(
                            this,
                            if (privateMode) "New tabs will be private" else "Private tabs off",
                            Toast.LENGTH_SHORT,
                        ).show()
                    }
                    11 -> toggleContrast()
                    12 -> checkForUpdate()
                    else -> openTab()
                }
            }
            .show()
    }

    private fun reloadActive() {
        val tab = activeTab ?: return
        if (isHome() || tab.loading) return
        val url = tab.url.trim()
        if (url.isBlank() || url == HOME_URL) return
        val gen = ++tab.loadGen
        tab.loading = true
        showLoading("Reloading ${hostOf(url)}…")
        updateChrome()
        engineExec.execute {
            if (tab.destroyed || tab.loadGen != gen) return@execute
            val rc: Int
            val errDetail: String?
            synchronized(tab.engineLock) {
                if (tab.destroyed) return@execute
                rc = nativeReload(tab.handle)
                errDetail = if (rc != 0) nativeLastError(tab.handle) else nativeLastError(tab.handle)
            }
            runOnUiThread {
                if (tab.destroyed || tab.loadGen != gen) return@runOnUiThread
                tab.loading = false
                if (rc != 0 || !errDetail.isNullOrBlank()) {
                    showNotice("Could not reload $url — ${errDetail ?: "error $rc"}")
                } else {
                    hideNotice()
                }
                if (tab === activeTab) {
                    syncTab(tab)
                    syncAddressBar()
                    updateChrome()
                    render()
                }
            }
        }
    }

    private fun copyCurrentUrl() {
        val tab = activeTab ?: return
        val url = tab.url.trim()
        if (url.isBlank() || url == HOME_URL) {
            Toast.makeText(this, "Nothing to copy on the home screen", Toast.LENGTH_SHORT).show()
            return
        }
        val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        clipboard?.setPrimaryClip(ClipData.newPlainText("URL", url))
        Toast.makeText(this, "URL copied", Toast.LENGTH_SHORT).show()
    }

    private fun toggleDarkMode() {
        val tab = activeTab ?: return
        darkMode = !darkMode
        savePrefs()
        if (nativeSetColorScheme(tab.handle, if (darkMode) "dark" else "light") == 0) {
            render()
        }
    }

    private fun showZoomDialog() {
        val tab = activeTab ?: return
        val labels = arrayOf("50%", "75%", "100%", "125%", "150%", "200%")
        val scales = floatArrayOf(0.5f, 0.75f, 1.0f, 1.25f, 1.5f, 2.0f)
        AlertDialog.Builder(this)
            .setTitle("Zoom · now " + (nativeGetZoom(tab.handle) * 100).toInt() + "%")
            .setItems(labels) { _, which ->
                if (nativeSetZoom(tab.handle, scales[which]) == 0) render()
            }
            .setNegativeButton("Close", null)
            .show()
    }

    private fun showAaMenu() {
        AlertDialog.Builder(this)
            .setTitle("Aa")
            .setItems(
                arrayOf(
                    "Text size",
                    "Zoom",
                    if (darkMode) "Light mode" else "Dark mode",
                ),
            ) { _, which ->
                when (which) {
                    0 -> showTextScaleDialog()
                    1 -> showZoomDialog()
                    else -> toggleDarkMode()
                }
            }
            .setNegativeButton("Close", null)
            .show()
    }

    private fun showFindDialog() {
        val tab = activeTab ?: return
        val input = EditText(this).apply {
            hint = "Find in page"
            isSingleLine = true
        }
        fun showCount(raw: String?) {
            val parts = raw?.split(",")?.mapNotNull { it.trim().toIntOrNull() }
            val msg = if (parts != null && parts.size == 2 && parts[1] > 0) {
                "${parts[0]} of ${parts[1]}"
            } else {
                "No matches"
            }
            Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
        }
        AlertDialog.Builder(this)
            .setTitle("Find in page")
            .setView(input)
            .setPositiveButton("Find next") { _, _ ->
                val q = input.text.toString()
                if (q.isBlank()) {
                    Toast.makeText(this, "Type to search", Toast.LENGTH_SHORT).show()
                } else {
                    showCount(nativeFind(tab.handle, q))
                    nativeFindScroll(tab.handle)
                    render()
                }
            }
            .setNeutralButton("Find prev") { _, _ ->
                showCount(nativeFindStep(tab.handle, 1))
                nativeFindScroll(tab.handle)
                render()
            }
            .setNegativeButton("Close") { _, _ ->
                nativeClearFind(tab.handle)
            }
            .show()
    }

    private fun toggleHttpsOnly() {
        val tab = activeTab ?: return
        httpsOnly = nativeGetHttpsOnly(tab.handle) != 1
        savePrefs()
        nativeSetHttpsOnly(tab.handle, if (httpsOnly) 1 else 0)
        Toast.makeText(
            this,
            if (httpsOnly) "HTTPS-only on" else "HTTPS-only off",
            Toast.LENGTH_SHORT,
        ).show()
        if (!isHome() && tab.url.isNotBlank() && tab.url != HOME_URL) {
            loadUrlDirect(tab.url)
        }
    }

    private fun showCookiePolicyDialog() {
        val tab = activeTab ?: return
        AlertDialog.Builder(this)
            .setTitle("Third-party cookies")
            .setItems(
                arrayOf("Block (default)", "Allow"),
            ) { _, which ->
                val allow = if (which == 1) 1 else 0
                allowThirdPartyCookies = allow == 1
                savePrefs()
                nativeSetThirdPartyCookies(tab.handle, allow)
                Toast.makeText(
                    this,
                    if (allow == 1) "Third-party cookies allowed" else "Third-party cookies blocked",
                    Toast.LENGTH_SHORT,
                ).show()
            }
            .setNegativeButton("Close", null)
            .show()
    }

    private fun showDownloadsDialog() {
        val tab = activeTab ?: return
        if (tab.isPrivate) {
            Toast.makeText(this, "Downloads are disabled in private tabs", Toast.LENGTH_SHORT).show()
            return
        }
        nativeSetDownloadsEnabled(tab.handle, 1)
        val raw = nativeDownloads(tab.handle).orEmpty()
        val lines = raw.lineSequence().filter { it.isNotBlank() }.toList()
        if (lines.isEmpty()) {
            AlertDialog.Builder(this)
                .setTitle("Downloads")
                .setMessage("No downloads yet. Attachment links will be recorded here.")
                .setPositiveButton("Close", null)
                .show()
            return
        }
        val labels = lines.map { line ->
            val parts = line.split("|")
            val name = parts.getOrElse(0) { "file" }
            val warn = if (parts.getOrNull(3) == "1") " (executable)" else ""
            "$name$warn"
        }
        AlertDialog.Builder(this)
            .setTitle("Downloads (${lines.size})")
            .setItems(labels.toTypedArray()) { _, which ->
                val parts = lines[which].split("|")
                val url = parts.getOrNull(4).orEmpty()
                val name = parts.getOrElse(0) { "download" }
                val warn = parts.getOrNull(3) == "1"
                if (url.isNotBlank()) {
                    if (warn) {
                        AlertDialog.Builder(this)
                            .setTitle("Executable download")
                            .setMessage("Download $name? Executable files can harm this device.")
                            .setPositiveButton("Download") { _, _ -> startRealDownload(url, name) }
                            .setNegativeButton("Cancel", null)
                            .show()
                    } else {
                        // Engine-byte fast path runs inside startRealDownload
                        // (worker thread + MediaStore save; DownloadManager
                        // fallback for oversize/failed fetches).
                        startRealDownload(url, name)
                    }
                }
            }
            .setNegativeButton("Close", null)
            .show()
    }

    private fun showPrivacyDialog() {
        val tab = activeTab ?: return
        val url = tab.url.trim()
        val host = hostOf(url)
        val scheme = try { Uri.parse(url).scheme.orEmpty() } catch (e: Exception) { "" }
        val secure = scheme.equals("https", ignoreCase = true)
        AlertDialog.Builder(this)
            .setTitle(host.ifBlank { "This page" })
            .setMessage(
                if (url.isBlank() || url == HOME_URL) {
                    "Home screen — no page loaded."
                } else if (secure) {
                    "Connection is secure (HTTPS).\n\n$url\n\n" +
                        "Third-party cookies are " +
                        if (allowThirdPartyCookies) "allowed." else "blocked."
                } else {
                    "Connection is NOT encrypted (HTTP).\n\n$url\n\n" +
                        "Enable HTTPS-only in the menu to upgrade insecure loads."
                },
            )
            .setPositiveButton("Close", null)
            .show()
    }

    private fun toggleContrast() {
        val tab = activeTab ?: return
        highContrast = !highContrast
        savePrefs()
        nativeSetContrast(tab.handle, if (highContrast) "more" else "no-preference")
        Toast.makeText(
            this,
            if (highContrast) "High contrast on" else "High contrast off",
            Toast.LENGTH_SHORT,
        ).show()
        render()
    }

    private fun showTrackersDialog() {
        AlertDialog.Builder(this)
            .setTitle("Privacy status")
            .setMessage(
                "Feather sends no telemetry.\n" +
                    "Third-party cookies: " + (if (allowThirdPartyCookies) "allowed" else "blocked (default)") + ".\n" +
                    "HTTPS-only: " + (if (httpsOnly) "on" else "off") + ".\n" +
                    "Mixed content (http inside https) is always blocked.\n\n" +
                    "Note: domain-based tracker/ad blocklists are not yet implemented.",
            )
            .setPositiveButton("Close", null)
            .show()
    }

    private fun startVoiceSearch() {
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(
                RecognizerIntent.EXTRA_LANGUAGE_MODEL,
                RecognizerIntent.LANGUAGE_MODEL_FREE_FORM,
            )
            putExtra(RecognizerIntent.EXTRA_PROMPT, "Search or enter URL")
        }
        try {
            startActivityForResult(intent, REQ_VOICE)
        } catch (e: ActivityNotFoundException) {
            Toast.makeText(this, "Voice search unavailable on this device", Toast.LENGTH_SHORT).show()
        }
    }

    private fun startScan() {
        val intent = Intent("com.google.android.apps.docs.scanning.GOOGLE_LENS")
        try {
            startActivityForResult(intent, REQ_SCAN)
        } catch (e: ActivityNotFoundException) {
            Toast.makeText(this, "No QR scanner app found", Toast.LENGTH_SHORT).show()
        }
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (resultCode != RESULT_OK) return
        val text = when (requestCode) {
            REQ_VOICE -> data
                ?.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS)
                ?.firstOrNull()
            REQ_SCAN -> data?.getStringExtra("SCAN_RESULT") ?: data?.getStringExtra("result")
            else -> null
        }
        if (!text.isNullOrBlank()) {
            addressField?.setText(text)
            addressField?.setSelection(text.length)
            submitAddressBar()
        }
    }

    // --- Tabs (D3 minimal leg) -------------------------------------------

    private fun openTab(isPrivate: Boolean = privateMode) {
        val handle = nativeCreate(surfaceWidthPx, surfaceHeightPx)
        if (handle == 0L) {
            Toast.makeText(this, "Engine failed to start", Toast.LENGTH_SHORT).show()
            return
        }
        val tab = Tab(handle, space = space, isPrivate = isPrivate)
        tabs.add(tab)
        activeIndex = tabs.lastIndex
        nativeSetHttpsOnly(handle, if (httpsOnly) 1 else 0)
        nativeSetColorScheme(handle, if (darkMode) "dark" else "light")
        nativeSetContrast(handle, if (highContrast) "more" else "no-preference")
        nativeSetTextScale(handle, textScalePct / 100f)
        nativeSetThirdPartyCookies(handle, if (allowThirdPartyCookies) 1 else 0)
        nativeSetDownloadsEnabled(handle, if (isPrivate) 0 else 1)
        if (isPrivate) nativeSetThirdPartyCookies(handle, 0)
        nativeLoadHtml(handle, HOME_HTML)
        syncTab(tab)
        updateChrome()
        render()
    }

    private fun closeTab(index: Int) {
        val tab = tabs.getOrNull(index) ?: return
        tabs.removeAt(index)
        tab.destroyed = true
        tab.loadGen++
        if (tab.handle != 0L) {
            val h = tab.handle
            val lock = tab.engineLock
            engineExec.execute {
                synchronized(lock) { nativeDestroy(h) }
            }
        }
        if (tabs.isEmpty()) {
            openTab()
            return
        }
        activeIndex = when {
            index < activeIndex -> activeIndex - 1
            index == activeIndex -> index.coerceAtMost(tabs.lastIndex)
            else -> activeIndex
        }
        updateChrome()
        render()
    }

    private fun selectTab(index: Int) {
        if (tabs.getOrNull(index) == null || index == activeIndex) return
        activeIndex = index
        updateChrome()
        render()
    }

    // --- Address bar (D2) + dangerous-URL rule (FR-F3) ------------------

    private fun submitAddressBar() {
        activeTab?.let { tab ->
            if (tab.handle != 0L) {
                val typed = addressField?.text?.toString().orEmpty()
                if (typed.isNotBlank()) nativeImeCommit(tab.handle, typed)
            }
        }
        val tab = activeTab ?: return
        val raw = addressField?.text?.toString().orEmpty()
        addressField?.clearFocus()
        val imm =
            getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
        addressField?.windowToken?.let { imm?.hideSoftInputFromWindow(it, 0) }
        val normalized = normalizeUrl(raw)
        if (normalized == null) {
            showNotice("Blocked dangerous URL — javascript:/vbscript: URLs are not loaded.")
            syncAddressBar()
            return
        }
        if (normalized.isNotBlank() && !normalized.equals(tab.url, ignoreCase = true)) {
            tab.history.add(tab.url)
            tab.forwardHistory.clear()
        }
        loadIntoTab(tab, normalized)
    }

    private fun showNotice(message: String) {
        noticeView?.setTextColor(Color.parseColor("#B00020"))
        noticeView?.setBackgroundColor(Color.parseColor("#FFEBEE"))
        noticeView?.text = message
        noticeView?.visibility = View.VISIBLE
        Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
    }

    private fun showLoading(message: String) {
        noticeView?.setTextColor(Color.parseColor("#1D4E89"))
        noticeView?.setBackgroundColor(Color.parseColor("#EEF3FA"))
        noticeView?.text = message
        noticeView?.visibility = View.VISIBLE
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
        if (url.isEmpty() || tab.destroyed) return
        tab.url = url
        val gen = ++tab.loadGen
        tab.loading = true
        if (tab === activeTab) {
            imageView?.setImageBitmap(null)
            syncAddressBar()
            showLoading("Loading ${hostOf(url)}…")
            updateChrome()
        }
        engineExec.execute {
            if (tab.destroyed || tab.loadGen != gen) return@execute
            val rc: Int
            val errDetail: String?
            synchronized(tab.engineLock) {
                if (tab.destroyed) return@execute
                rc = nativeLoadUrl(tab.handle, url)
                errDetail = if (rc != 0) nativeLastError(tab.handle) else null
            }
            runOnUiThread {
                if (tab.destroyed || tab.loadGen != gen) return@runOnUiThread
                tab.loading = false
                if (rc != 0) {
                    val detail = errDetail?.takeIf { it.isNotBlank() }
                    val msg = when (rc) {
                        RC_BLOCKED -> "Blocked dangerous URL — javascript:/vbscript: URLs are not loaded."
                        RC_NET -> "Could not load ${hostOf(url)} — ${detail ?: "network error"}."
                        RC_INVALID -> "Could not load $url — ${detail ?: "invalid URL"}."
                        else -> "Could not load ${hostOf(url)} — ${detail ?: "error $rc"}."
                    }
                    if (tab === activeTab) {
                        showNotice(msg)
                        syncAddressBar()
                        updateChrome()
                        render()
                    }
                    return@runOnUiThread
                }
                hideNotice()
                if (url.isNotBlank() && url != HOME_URL && !tab.isPrivate) {
                    globalHistory.add(url)
                    while (globalHistory.size > 200) globalHistory.removeAt(0)
                    persistHistory()
                    refreshRecents()
                }
                syncTab(tab)
                if (tab.url.isBlank() || tab.url == HOME_URL) {
                    tab.url = url
                }
                if (tab === activeTab) {
                    syncAddressBar()
                    updateChrome()
                    render()
                    schedulePostLoadPumps(tab, gen)
                }
            }
        }
    }

    // --- Update check (M2 test leg, now in dots menu) ------------------

    private fun currentVersionName(): String = try {
        @Suppress("DEPRECATION")
        packageManager.getPackageInfo(packageName, 0).versionName ?: "unknown"
    } catch (e: Exception) {
        "unknown"
    }

    private fun checkForUpdate() {
        Toast.makeText(this, "Checking for updates…", Toast.LENGTH_SHORT).show()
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
                when {
                    apk != null && tag != null && isNewer(tag, currentVersionName()) -> {
                        Toast.makeText(
                            this, "Update $tag found — opening download", Toast.LENGTH_LONG,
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
                            "No release APK yet — opening latest CI build",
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
        val previous = if (tab.history.isNotEmpty()) {
            tab.history.removeAt(tab.history.lastIndex)
        } else {
            null
        }
        if (previous != null) {
            tab.forwardHistory.add(tab.url)
            if (previous.isBlank() || previous == HOME_URL) {
                tab.loadGen++
                tab.loading = false
                synchronized(tab.engineLock) { nativeLoadHtml(tab.handle, HOME_HTML) }
                tab.url = HOME_URL
                tab.title = "New tab"
                syncAddressBar()
                updateChrome()
                render()
            } else {
                loadIntoTab(tab, previous)
            }
            return
        }
        if (tab.loading) return
        if (nativeGoBack(tab.handle) == 0) syncTab(tab)
        syncAddressBar()
        updateChrome()
        render()
    }

    private fun canGoForward(tab: Tab): Boolean = tab.forwardHistory.isNotEmpty()

    private fun goForward() {
        val tab = activeTab ?: return
        if (!canGoForward(tab) || tab.forwardHistory.isEmpty()) return
        val next = tab.forwardHistory.removeAt(tab.forwardHistory.lastIndex)
        tab.history.add(tab.url)
        if (next == HOME_URL) {
            tab.loadGen++
            tab.loading = false
            synchronized(tab.engineLock) { nativeLoadHtml(tab.handle, HOME_HTML) }
            tab.url = HOME_URL
            tab.title = "New tab"
            syncAddressBar()
            updateChrome()
            render()
        } else {
            loadIntoTab(tab, next)
        }
    }

    private fun shareCurrentPage() {
        val tab = activeTab ?: return
        val url = tab.url.trim()
        if (url.isBlank() || url == HOME_URL) {
            Toast.makeText(this, "Nothing to share on the home screen", Toast.LENGTH_SHORT).show()
            return
        }
        val send = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, url)
            putExtra(Intent.EXTRA_SUBJECT, tab.title.ifBlank { url })
        }
        try {
            startActivity(Intent.createChooser(send, "Share page"))
        } catch (e: Exception) {
            Toast.makeText(this, "No app available to share $url", Toast.LENGTH_SHORT).show()
        }
    }

    private fun goHome() {
        val tab = activeTab ?: return
        if (!tab.url.equals(HOME_URL, ignoreCase = true)) {
            tab.history.add(tab.url)
            tab.forwardHistory.clear()
        }
        tab.loadGen++
        tab.loading = false
        synchronized(tab.engineLock) {
            if (!tab.destroyed) nativeLoadHtml(tab.handle, HOME_HTML)
        }
        tab.url = HOME_URL
        tab.title = "New tab"
        hideNotice()
        syncAddressBar()
        updateChrome()
        render()
    }

    /** Returns true when Back was consumed as in-page navigation. */
    private fun handleSystemBack(): Boolean {
        val tab = activeTab ?: return false
        if (canGoBack(tab)) {
            goBack()
            return true
        }
        // Reading -> home is one more consumed back step (reference UX).
        if (!isHome()) {
            goHome()
            return true
        }
        return false
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN &&
            event.keyCode == KeyEvent.KEYCODE_BACK
        ) {
            if (handleSystemBack()) return true
        }
        return super.dispatchKeyEvent(event)
    }

    private fun canGoBack(tab: Tab): Boolean =
        tab.history.isNotEmpty() || nativeCanGoBack(tab.handle) == 1

    private fun updateBackButton() {
        val tab = activeTab
        val can = tab != null && canGoBack(tab)
        backBtn?.isEnabled = can
        backBtn?.alpha = if (can) 1f else 0.3f
        val canForward = tab != null && canGoForward(tab)
        forwardBtn?.isEnabled = canForward
        forwardBtn?.alpha = if (canForward) 1f else 0.3f
    }

    @Suppress("DEPRECATION")
    override fun onBackPressed() {
        if (!handleSystemBack()) {
            super.onBackPressed()
        }
    }

    // --- Page surface: touch scroll (M1) + render -----------------------

    private var downX: Float = 0f
    private var downY: Float = 0f
    private var dragged: Boolean = false

    private fun onPageTouch(event: MotionEvent): Boolean {
        val tab = activeTab ?: return false
        if (tab.loading || tab.destroyed) return true
        scaleDetector?.onTouchEvent(event)
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                lastTouchRawY = event.rawY
                downX = event.x
                downY = event.y
                dragged = false
                pullAccum = 0f
                longPressRunnable?.let { imageView?.removeCallbacks(it) }
                val lp = Runnable {
                    if (!dragged && !scaling) {
                        val u = nativeLinkAt(tab.handle, downX, downY)
                        if (!u.isNullOrBlank()) showLinkContextMenu(u)
                    }
                }
                longPressRunnable = lp
                imageView?.postDelayed(lp, 500L)
                return true
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                // Second finger: pinch takes over; cancel tap/scroll intent.
                longPressRunnable?.let { imageView?.removeCallbacks(it) }
                longPressRunnable = null
                dragged = true
                scaling = true
                lastTouchRawY = event.rawY
                return true
            }
            MotionEvent.ACTION_POINTER_UP -> {
                // One finger lifted mid-pinch: stay suppressed until
                // the last finger leaves (ACTION_UP clears `scaling`).
                longPressRunnable?.let { imageView?.removeCallbacks(it) }
                longPressRunnable = null
                dragged = true
                lastTouchRawY = event.rawY
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                if (event.actionMasked == MotionEvent.ACTION_MOVE) {
                    longPressRunnable?.let { imageView?.removeCallbacks(it) }
                    longPressRunnable = null
                }
                val last = lastTouchRawY
                lastTouchRawY = event.rawY
                if (last != null && kotlin.math.abs(event.rawY - last) > 2f) {
                    dragged = true
                }
                if (last != null) {
                    val dy = last - event.rawY
                    // Pull-to-refresh: dragging down at scroll top.
                    if (nativeScrollOffset(tab.handle) <= 0f && dy < 0f) {
                        pullAccum += -dy
                        if (pullAccum > dp(72).toFloat()) {
                            pullAccum = 0f
                            reloadActive()
                        }
                    }
                    nativeTouchScroll(tab.handle, dy.toInt())
                    render()
                }
                return true
            }
            MotionEvent.ACTION_UP -> {
                lastTouchRawY = null
                if (scaling) {
                    scaling = false
                    return true
                }
                longPressRunnable?.let { imageView?.removeCallbacks(it) }
                longPressRunnable = null
                if (!dragged) {
                    val loc = IntArray(2)
                    imageView?.getLocationOnScreen(loc)
                    val sx = downX
                    val sy = downY
                    engineExec.execute {
                        if (tab.destroyed || tab.loading) return@execute
                        val url: String?
                        val inputInfo: String?
                        synchronized(tab.engineLock) {
                            if (tab.destroyed) return@execute
                            url = nativeTapAt(tab.handle, sx, sy)
                            inputInfo = if (url.isNullOrBlank()) nativeFocusedInput(tab.handle) else null
                        }
                        runOnUiThread {
                            if (tab.destroyed) return@runOnUiThread
                            if (!url.isNullOrBlank() && url != tab.url) {
                                navigateLink(url)
                            } else {
                                syncTab(tab)
                                syncAddressBar()
                                updateChrome()
                                render()
                                schedulePostTapPumps(tab)
                                try {
                                    val sc2 = nativePresentScale(tab.handle)
                                    val hx2 = sx / sc2
                                    val hy2 = sy / sc2 + nativeScrollOffset(tab.handle)
                                    val diag2 = "URL=" + (nativeCurrentUrl(tab.handle) ?: "") + "\nHITPX=" + hx2 + "," + hy2 + "\nCONSOLE=\n" + (nativeDebugDump(tab.handle, "console") ?: "")
                                    java.io.File(filesDir, "evt.txt").writeText(diag2)
                                    pumpHandler.postDelayed({
                                        engineExec.execute {
                                            synchronized(tab.engineLock) {
                                                if (!tab.destroyed) {
                                                    val hit2 = nativeDebugDump(tab.handle, "hit:" + hx2 + "," + hy2) ?: ""
                                                    val evA = nativeDebugDump(tab.handle, "eval:(function(){var all=document.querySelectorAll('*');var fib=0,props=0,cont=0,buttons=0;for(var i=0;i<all.length;i++){var el=all[i];for(var k in el){if(k.indexOf('__reactFiber$')===0)fib++;if(k.indexOf('__reactProps$')===0)props++;if(k.indexOf('__reactContainer$')===0)cont++;}if(el.tagName==='BUTTON')buttons++;}return JSON.stringify({ready:document.readyState,n:all.length,fib:fib,props:props,cont:cont,buttons:buttons,url:location.href,title:document.title});})()") ?: ""
                                                    val evB = nativeDebugDump(tab.handle, "eval:(function(){var miss=[];function t(n,f){try{if(!(f()))miss.push(n);}catch(e){miss.push(n+':E');}}t('closest',function(){return !!(Element.prototype.closest)});t('isConnected',function(){return !!(Node.prototype.isConnected!==undefined)});t('createRange',function(){return !!(document.createRange&&document.createRange().detach)});t('matchMedia',function(){return !!(window.matchMedia&&window.matchMedia('(min-width:1px)').matches)});t('CSSsupports',function(){return !!(window.CSS&&CSS.supports&&CSS.supports('display','flex'))});t('customElements',function(){return !!(window.customElements&&customElements.define)});t('templateContent',function(){return !!(document.createElement('template').content!==undefined)});t('adoptedSheets',function(){return !!('adoptedStyleSheets' in document)});t('CSSStyleSheet',function(){return !!(window.CSSStyleSheet&&CSSStyleSheet.prototype.replaceSync)});t('attachShadow',function(){return !!(Element.prototype.attachShadow)});t('IO',function(){return !!(window.IntersectionObserver&&new IntersectionObserver(function(){}).observe)});t('RO',function(){return !!(window.ResizeObserver&&new ResizeObserver(function(){}).observe)});t('urlCanParse',function(){return !!(URL.canParse)});t('structuredClone',function(){return !!(window.structuredClone)});t('cryptoRand',function(){return !!(window.crypto&&crypto.getRandomValues)});t('queueMicrotask',function(){return !!(window.queueMicrotask)});t('rAF',function(){return !!(window.requestAnimationFrame)});t('MessageChannel',function(){return !!(window.MessageChannel)});t('AbortTimeout',function(){return !!(window.AbortSignal&&AbortSignal.timeout)});t('ArrayAt',function(){return !!(Array.prototype.at)});t('ObjectHasOwn',function(){return !!(Object.hasOwn)});t('replaceAll',function(){return !!(String.prototype.replaceAll)});t('allSettled',function(){return !!(Promise.allSettled)});t('currentScript',function(){return !!(document.currentScript===null)});t('Intl',function(){return !!(window.Intl&&Intl.DateTimeFormat&&Intl.Segmenter)});t('getComputedStyle',function(){return !!(getComputedStyle(document.body).getPropertyValue('display'))});t('dataset',function(){return !!(document.body.dataset!==undefined)});t('classList',function(){return !!(document.body.classList&&document.body.classList.contains)});t('closestSvg',function(){return !!(('SVGElement' in window))});t('PointerEvent',function(){return !!(window.PointerEvent)});t('EventCtor',function(){return !!(new Event('x').type==='x')});t('CustomEvent',function(){return !!(new CustomEvent('x',{detail:1}).detail===1)});t('DOMParser',function(){return !!(window.DOMParser)});t('innerText',function(){return !!('innerText' in document.body)});t('scrollIntoView',function(){return !!(Element.prototype.scrollIntoView)});t('scrollBy',function(){return !!(window.scrollBy)});t('getBoundingClientRect',function(){return !!(document.body.getBoundingClientRect().width>0)});t('formData',function(){return !!(window.FormData)});t('Headers',function(){return !!(window.Headers&&new Headers({'a':'b'}).get('a')==='b')});t('Request',function(){return !!(window.Request&&window.Response)});t('TextEncoder',function(){return !!(window.TextEncoder&&new TextEncoder().encode('a').length===1)});t('MutationObs',function(){return !!(window.MutationObserver)});t('performanceMark',function(){return !!(performance.mark&&performance.measure)});t('WeakRef',function(){return !!(window.WeakRef)});t('globalThis',function(){return !!(window.globalThis===window)});return JSON.stringify({miss:miss});})()") ?: ""
                                                    try { java.io.File(filesDir, "dom.txt").writeText("HIT=\n" + hit2 + "\nEV=\n" + evA + "\nEV2=\n" + evB) } catch (_: Exception) {}
                                                }
                                            }
                                        }
                                    }, 2500L)
                                } catch (_: Exception) {}
                                if (!inputInfo.isNullOrBlank()) {
                                    showPageInputDialog(tab, inputInfo)
                                }
                            }
                        }
                    }
                }
            }
            MotionEvent.ACTION_CANCEL -> lastTouchRawY = null
        }
        return false
    }

    private fun showPageInputDialog(tab: Tab, raw: String) {
        val parts = raw.split("\n", limit = 3)
        val isPassword = parts.getOrNull(0) == "1"
        val label = parts.getOrNull(1).orEmpty().ifBlank { "Input" }
        val current = parts.getOrNull(2).orEmpty()
        val edit = EditText(this).apply {
            setText(current)
            hint = label
            setSelection(text.length)
            if (isPassword) {
                inputType = android.text.InputType.TYPE_CLASS_TEXT or
                    android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD
            }
        }
        AlertDialog.Builder(this)
            .setTitle(label)
            .setView(edit)
            .setPositiveButton("Done") { _, _ ->
                val value = edit.text.toString()
                engineExec.execute {
                    synchronized(tab.engineLock) {
                        if (!tab.destroyed) nativeSetFocusedInput(tab.handle, value)
                    }
                    runOnUiThread { if (!tab.destroyed) render() }
                }
            }
            .setNegativeButton("Cancel", null)
            .show()
    }

    private fun showTextScaleDialog() {
        val tab = activeTab ?: return
        val labels = arrayOf("100%", "125%", "150%", "175%", "200%")
        val scales = floatArrayOf(1.0f, 1.25f, 1.5f, 1.75f, 2.0f)
        AlertDialog.Builder(this)
            .setTitle("Text size")
            .setItems(labels) { _, which ->
                textScalePct = (scales[which] * 100).toInt()
                savePrefs()
                if (nativeSetTextScale(tab.handle, scales[which]) == 0) render()
            }
            .setNegativeButton("Close", null)
            .show()
    }

    private fun showHistory() {
        val tab = activeTab ?: return
        val entries = if (tab.isPrivate) {
            tab.history.filter { it.isNotBlank() && it != HOME_URL }
        } else {
            (globalHistory + tab.history + listOf(tab.url))
                .filter { it.isNotBlank() && it != HOME_URL }
        }
            .distinct()
            .reversed()
        if (entries.isEmpty()) {
            Toast.makeText(this, "No history yet", Toast.LENGTH_SHORT).show()
            return
        }
        AlertDialog.Builder(this)
            .setTitle("History")
            .setItems(entries.toTypedArray()) { _, which ->
                loadUrlDirect(entries[which])
            }
            .setNegativeButton("Close", null)
            .show()
    }

    private fun paintFindHighlights(bitmap: Bitmap) {
        val tab = activeTab ?: return
        val raw = nativeFindRects(tab.handle).orEmpty()
        if (raw.isBlank()) return
        // CSS-px rects -> device px via present scale (= zoom when
        // uncapped; surface/css when capped) — mirrors the engine
        // paint scale exactly, else highlights drift off-text.
        val zoom = nativePresentScale(tab.handle)
        val scroll = nativeScrollOffset(tab.handle)
        val canvas = android.graphics.Canvas(bitmap)
        val fill = android.graphics.Paint().apply { style = android.graphics.Paint.Style.FILL }
        val stroke = android.graphics.Paint().apply {
            style = android.graphics.Paint.Style.STROKE
            strokeWidth = 2f
        }
        for (line in raw.lineSequence()) {
            if (line.isBlank()) continue
            val parts = line.split(",").mapNotNull { it.toFloatOrNull() }
            if (parts.size != 5) continue
            val (x, y, rw, rh, cur) = parts
            val left = x * zoom
            val top = (y - scroll) * zoom
            val right = left + rw * zoom
            val bottom = top + rh * zoom
            if (cur > 0.5f) {
                fill.color = Color.parseColor("#88FF8A00")
                stroke.color = Color.parseColor("#CCB35A00")
                canvas.drawRect(left, top, right, bottom, fill)
                canvas.drawRect(left, top, right, bottom, stroke)
            } else {
                fill.color = Color.parseColor("#88FFE08A")
                canvas.drawRect(left, top, right, bottom, fill)
            }
        }
    }

    private fun isExternalScheme(url: String): Boolean {
        val u = url.trim().lowercase()
        return u.startsWith("mailto:") || u.startsWith("tel:") ||
            u.startsWith("sms:") || u.startsWith("geo:") ||
            u.startsWith("intent:")
    }

    private fun navigateLink(url: String) {
        if (isExternalScheme(url)) {
            openExternal(url)
        } else {
            loadUrlDirect(url)
        }
    }

    private fun showLinkContextMenu(url: String) {
        AlertDialog.Builder(this)
            .setTitle(url)
            .setItems(
                arrayOf("Open", "Open in new tab", "Copy link", "Download"),
            ) { _, which ->
                when (which) {
                    0 -> navigateLink(url)
                    1 -> {
                        val prevIndex = activeIndex
                        openTab()
                        selectTab(prevIndex)
                        loadUrlDirect(url)
                    }
                    2 -> {
                        val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                        clipboard?.setPrimaryClip(ClipData.newPlainText("Link", url))
                        Toast.makeText(this, "Link copied", Toast.LENGTH_SHORT).show()
                    }
                    else -> startRealDownload(url, url.substringAfterLast('/').ifBlank { "download" })
                }
            }
            .setNegativeButton("Close", null)
            .show()
    }

    private fun startRealDownload(url: String, name: String) {
        val tab = activeTab
        if (tab != null) {
            Thread {
                val bytes = try { nativeFetchBytes(tab.handle, url) } catch (e: Exception) { null }
                if (bytes != null && bytes.isNotEmpty()) {
                    runOnUiThread {
                        if (saveBytesToDownloads(bytes, name)) {
                            Toast.makeText(this, "Saved $name (${bytes.size} bytes)", Toast.LENGTH_SHORT).show()
                        } else {
                            enqueueDownloadManager(url, name)
                        }
                    }
                } else {
                    runOnUiThread { enqueueDownloadManager(url, name) }
                }
            }.start()
            return
        }
        enqueueDownloadManager(url, name)
    }

    private fun saveBytesToDownloads(bytes: ByteArray, name: String): Boolean {
        return try {
            val resolver = contentResolver
            val values = android.content.ContentValues().apply {
                put(android.provider.MediaStore.Downloads.DISPLAY_NAME, name)
                put(android.provider.MediaStore.Downloads.MIME_TYPE, "application/octet-stream")
                put(android.provider.MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
            }
            val uri = resolver.insert(android.provider.MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: return false
            resolver.openOutputStream(uri)?.use { it.write(bytes) } ?: return false
            true
        } catch (e: Exception) {
            false
        }
    }

    private fun enqueueDownloadManager(url: String, name: String) {
        val dm = getSystemService(Context.DOWNLOAD_SERVICE) as? DownloadManager ?: return
        val safeName = name.replace(Regex("[^A-Za-z0-9._-]"), "_").ifBlank { "download" }
        val request = DownloadManager.Request(Uri.parse(url)).apply {
            setTitle(safeName)
            setDescription(url)
            setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
            setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, safeName)
            setAllowedOverMetered(true)
            setAllowedOverRoaming(true)
        }
        try {
            val downloadId = dm.enqueue(request)
            Toast.makeText(this, "Downloading $safeName", Toast.LENGTH_SHORT).show()
            Thread {
                var ticks = 0
                while (ticks < 120) {
                    ticks++
                    try { Thread.sleep(500) } catch (e: InterruptedException) { break }
                    val query = DownloadManager.Query().setFilterById(downloadId)
                    val cursor = try { dm.query(query) } catch (e: Exception) { null } ?: break
                    cursor.use {
                        if (!it.moveToFirst()) return@Thread
                        val statusIdx = it.getColumnIndex(DownloadManager.COLUMN_STATUS)
                        val totalIdx = it.getColumnIndex(DownloadManager.COLUMN_TOTAL_SIZE_BYTES)
                        val downloadedIdx = it.getColumnIndex(DownloadManager.COLUMN_BYTES_DOWNLOADED_SO_FAR)
                        if (statusIdx < 0) return@Thread
                        val status = it.getInt(statusIdx)
                        val total = if (totalIdx >= 0) it.getLong(totalIdx) else -1L
                        val done = if (downloadedIdx >= 0) it.getLong(downloadedIdx) else 0L
                        if (status == DownloadManager.STATUS_SUCCESSFUL) {
                            runOnUiThread {
                                Toast.makeText(this, "Downloaded $safeName", Toast.LENGTH_SHORT).show()
                            }
                            return@Thread
                        }
                        if (status == DownloadManager.STATUS_FAILED) {
                            runOnUiThread {
                                Toast.makeText(this, "Download failed: $safeName", Toast.LENGTH_SHORT).show()
                            }
                            return@Thread
                        }
                        if (total > 0 && done >= 0) {
                            val pct = (done * 100 / total).toInt()
                            if (ticks % 4 == 0) {
                                runOnUiThread {
                                    Toast.makeText(this, "$pct% — $safeName", Toast.LENGTH_SHORT).show()
                                }
                            }
                        }
                    }
                }
            }.start()
        } catch (e: Exception) {
            Toast.makeText(this, "Download failed: ${e.message}", Toast.LENGTH_SHORT).show()
        }
    }

    private fun render() {
        val tab = activeTab ?: return
        if (tab.handle == 0L || tab.destroyed || tab.loading) return
        // Home screen is native views; the engine surface only renders
        // while a page is shown (reading state).
        if (isHome()) return
        val w = surfaceWidthPx.takeIf { it > 0 } ?: imageView?.width?.takeIf { it > 0 } ?: 360
        val h = surfaceHeightPx.takeIf { it > 0 } ?: imageView?.height?.takeIf { it > 0 } ?: 640
        val needed = w * h * 4
        val gen = tab.loadGen
        // Boa's GC is thread-local: nativePumpTurn executes page JS and must
        // run on the same "feather-engine" thread as nativeLoadUrl/nativeTapAt.
        // Previously pumping on the UI thread used an engine created on the
        // engine thread from another thread, corrupting Boa's GC heap.
        engineExec.execute {
            if (tab.destroyed || tab.loading || tab.loadGen != gen || tab.handle == 0L) return@execute
            val buffer = ByteArray(needed)
            val rc = synchronized(tab.engineLock) {
                if (tab.destroyed) return@execute
                // Pump deferred JS (timers/rAF/hydration commits) before
                // painting so async-mounted UI appears without reload.
                nativePumpTurn(tab.handle)
                nativeRenderInto(tab.handle, buffer)
            }
            if (rc != 0) return@execute
            // DIAG-ONLY (do not merge): render geometry + nonzero tail.
            try {
                fun pxAt(b: ByteArray, bw: Int, x: Int, y: Int): String {
                    val o = (y * bw + x) * 4
                    if (o + 3 >= b.size) return "OOB"
                    return "${b[o].toInt() and 0xFF},${b[o + 1].toInt() and 0xFF},${b[o + 2].toInt() and 0xFF},${b[o + 3].toInt() and 0xFF}"
                }
                var nz = 0
                var i3 = buffer.size - 4
                while (i3 >= 0) { if (buffer[i3] != 0.toByte() || buffer[i3 + 1] != 0.toByte() || buffer[i3 + 2] != 0.toByte()) { nz = i3 / 4; break }; i3 -= 4 }
                java.io.File(filesDir, "render.txt").appendText("w=$w h=$h surfW=$surfaceWidthPx surfH=$surfaceHeightPx ivW=${imageView?.width} ivH=${imageView?.height} lastNzRow=${nz / w.coerceAtLeast(1)} bytes=${buffer.size} px100=${pxAt(buffer, w, 540, 100)} px600=${pxAt(buffer, w, 540, 600)} px1200=${pxAt(buffer, w, 540, 1200)}\n")
            } catch (e: Exception) {}
            // Closeout debug dump (frames 1 + 12): writes to filesDir
            // (lossless, immune to EMUI Log.i filtering) and emits via
            // Log.e in chunks. Includes console/script errors.
            val frame = tab.renderFrames + 1
            tab.renderFrames = frame
            var dump: String? = null
            if (frame == 1 || frame == 12 || frame == 17) {
                val label = if (frame == 1) "EARLY" else "LATE"
                dump = synchronized(tab.engineLock) {
                    if (tab.destroyed) return@execute
                    "=== $label URL ===\n${tab.url}\n" +
                        "=== $label CONSOLE ===\n" + (nativeDebugDump(tab.handle, "console") ?: "") +
                        "\n=== $label HTML ===\n" + (nativeDebugDump(tab.handle, "tag:html") ?: "") +
                        "\n=== $label BODY ===\n" + (nativeDebugDump(tab.handle, "tag:body") ?: "") +
                        "\n=== $label HEADER ===\n" + (nativeDebugDump(tab.handle, "tag:header") ?: "") +
                        "\n=== $label DROPDOWN ===\n" + (nativeDebugDump(tab.handle, "Dropdown__") ?: "") +
                        "\n=== $label MENU ===\n" + (nativeDebugDump(tab.handle, "menu__") ?: "") +
                        "\n=== $label TEXT Leak ===\n" + (nativeDebugDump(tab.handle, "text:Vulnerability") ?: "") +
                        "\n=== $label TEXT Secure ===\n" + (nativeDebugDump(tab.handle, "text:Secure") ?: "") +
                        "\n=== $label TEXT Documentation ===\n" + (nativeDebugDump(tab.handle, "text:Documentation") ?: "") +
                        "\n=== $label TEXT Open app ===\n" + (nativeDebugDump(tab.handle, "text:Open app") ?: "") +
                        "\n=== $label PAINT ===\n" + (nativeDebugDump(tab.handle, "paint:") ?: "") +
                        "\n=== $label HPLOGOO ===\n" + (nativeDebugDump(tab.handle, "hplogoo") ?: "") +
                        "\n=== $label SVG ===\n" + (nativeDebugDump(tab.handle, "tag:svg") ?: "") +
                        "\n=== $label IMG ===\n" + (nativeDebugDump(tab.handle, "tag:img") ?: "") +
                        "\n=== $label INTRO ===\n" + (nativeDebugDump(tab.handle, "Intro__content") ?: "") +
                        "\n=== $label BUTTON ===\n" + (nativeDebugDump(tab.handle, "tag:button") ?: "") +
                        "\n=== $label FEEDNUDGE ===\n" + (nativeDebugDump(tab.handle, "feed-nudge") ?: "") +
                        "\n=== $label PROBE ===\n" + (nativeDebugDump(tab.handle, """eval:(function(){var miss=[];function t(n,f){try{if(!(f()))miss.push(n);}catch(e){miss.push(n+':E');}}t('closest',function(){return !!(Element.prototype.closest)});t('isConnected',function(){return !!(Node.prototype.isConnected!==undefined)});t('createRange',function(){return !!(document.createRange&&document.createRange().detach)});t('matchMedia',function(){return !!(window.matchMedia&&window.matchMedia('(min-width:1px)').matches)});t('CSSsupports',function(){return !!(window.CSS&&CSS.supports&&CSS.supports('display','flex'))});t('customElements',function(){return !!(window.customElements&&customElements.define)});t('templateContent',function(){return !!(document.createElement('template').content!==undefined)});t('adoptedSheets',function(){return !!('adoptedStyleSheets' in document)});t('CSSStyleSheet',function(){return !!(window.CSSStyleSheet&&CSSStyleSheet.prototype.replaceSync)});t('attachShadow',function(){return !!(Element.prototype.attachShadow)});t('IO',function(){return !!(window.IntersectionObserver&&new IntersectionObserver(function(){}).observe)});t('RO',function(){return !!(window.ResizeObserver&&new ResizeObserver(function(){}).observe)});t('urlCanParse',function(){return !!(URL.canParse)});t('structuredClone',function(){return !!(window.structuredClone)});t('cryptoRand',function(){return !!(window.crypto&&crypto.getRandomValues)});t('queueMicrotask',function(){return !!(window.queueMicrotask)});t('rAF',function(){return !!(window.requestAnimationFrame)});t('MessageChannel',function(){return !!(window.MessageChannel)});t('AbortTimeout',function(){return !!(window.AbortSignal&&AbortSignal.timeout)});t('ArrayAt',function(){return !!(Array.prototype.at)});t('ObjectHasOwn',function(){return !!(Object.hasOwn)});t('replaceAll',function(){return !!(String.prototype.replaceAll)});t('allSettled',function(){return !!(Promise.allSettled)});t('Intl',function(){return !!(window.Intl&&Intl.DateTimeFormat&&Intl.Segmenter)});t('computedDisplay',function(){return !!(getComputedStyle(document.body).getPropertyValue('display'))});t('dataset',function(){return !!(document.body.dataset!==undefined)});t('classList',function(){return !!(document.body.classList&&document.body.classList.contains)});t('SVGElementInWindow',function(){return !!(('SVGElement' in window))});t('PointerEvent',function(){return !!(window.PointerEvent)});t('EventCtor',function(){return !!(new Event('x').type==='x')});t('CustomEvent',function(){return !!(new CustomEvent('x',{detail:1}).detail===1)});t('DOMParser',function(){return !!(window.DOMParser)});t('innerText',function(){return !!('innerText' in document.body)});t('scrollIntoView',function(){return !!(Element.prototype.scrollIntoView)});t('formData',function(){return !!(window.FormData)});t('Headers',function(){return !!(window.Headers&&new Headers({'a':'b'}).get('a')==='b')});t('Request',function(){return !!(window.Request&&window.Response)});t('TextEncoder',function(){return !!(window.TextEncoder&&new TextEncoder().encode('a').length===1)});t('MutationObs',function(){return !!(window.MutationObserver)});t('performanceMark',function(){return !!(performance.mark&&performance.measure)});t('WeakRef',function(){return !!(window.WeakRef)});t('globalThis',function(){return !!(window.globalThis===window)});return JSON.stringify({miss:miss});})()""") ?: "")
                }
            }
            runOnUiThread {
                if (tab.destroyed || tab.loadGen != gen || isHome()) return@runOnUiThread
                val bitmap = renderBitmap?.takeIf { it.width == w && it.height == h && !it.isRecycled }
                    ?: Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888).also { renderBitmap = it }
                bitmap.copyPixelsFromBuffer(java.nio.ByteBuffer.wrap(buffer))
                paintFindHighlights(bitmap)
                imageView?.setImageBitmap(bitmap)
                imageView?.invalidate()
                dump?.let { text ->
                    val fname = if (frame == 1) "feather_dump_early.txt" else "feather_dump_late.txt"
                    try {
                        java.io.File(filesDir, fname).writeText(text)
                        var pos = 0
                        while (pos < text.length) {
                            val end = (pos + 3000).coerceAtMost(text.length)
                            android.util.Log.e("FeatherDump", text.substring(pos, end))
                            pos = end
                        }
                    } catch (e: Exception) {
                        android.util.Log.w("FeatherDump", "dump failed: $e")
                    }
                }
            }
        }
    }

    // --- Sync helpers -----------------------------------------------------

    private fun syncTab(tab: Tab) {
        nativeCurrentUrl(tab.handle)?.takeIf { it.isNotBlank() }?.let { tab.url = it }
        nativeTitle(tab.handle)?.takeIf { it.isNotBlank() }?.let { tab.title = it }
    }

    private fun syncAddressBar() {
        val tab = activeTab ?: return
        val shown = if (tab.url.equals(HOME_URL, ignoreCase = true)) "" else tab.url
        addressField?.setText(shown)
        addressField?.setSelection(shown.length)
    }

    // --- Lifecycle ----------------------------------------------------------

    private fun prefs(): SharedPreferences =
        getSharedPreferences("feather_prefs", Context.MODE_PRIVATE)

    private fun persistHistory() {
        val joined = globalHistory.takeLast(200).joinToString("\n")
        prefs().edit().putString("globalHistory", joined).apply()
    }

    private fun loadPrefs() {
        val sp = prefs()
        darkMode = sp.getBoolean("darkMode", false)
        httpsOnly = sp.getBoolean("httpsOnly", true)
        allowThirdPartyCookies = sp.getBoolean("allowThirdPartyCookies", false)
        textScalePct = sp.getInt("textScalePct", 100)
        privateMode = sp.getBoolean("privateMode", false)
        highContrast = sp.getBoolean("highContrast", false)
        val hist = sp.getString("globalHistory", "") ?: ""
        if (hist.isNotBlank()) {
            globalHistory.clear()
            globalHistory.addAll(hist.split("\n").filter { it.isNotBlank() })
        }
    }

    private fun savePrefs() {
        prefs().edit()
            .putBoolean("darkMode", darkMode)
            .putBoolean("httpsOnly", httpsOnly)
            .putBoolean("allowThirdPartyCookies", allowThirdPartyCookies)
            .putInt("textScalePct", textScalePct)
            .putBoolean("privateMode", privateMode)
            .putBoolean("highContrast", highContrast)
            .apply()
    }

    override fun onPause() {
        savePrefs()
        super.onPause()
        // Deliberately do NOT pause the engine here: on a screen-off
        // virtual display (scrcpy --new-display, physical screen off)
        // onResume may never fire while the activity stays STOPPED,
        // and a latched engine pause blanked every frame. The engine
        // paused flag remains available via nativeSetPaused for hosts
        // that manage their own lifecycle; default stays unpaused.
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
            tab.destroyed = true
            tab.loadGen++
            if (tab.handle != 0L) {
                val h = tab.handle
                val lock = tab.engineLock
                engineExec.execute {
                    synchronized(lock) { nativeDestroy(h) }
                }
            }
        }
        tabs.clear()
        engineExec.shutdown()
        super.onDestroy()
    }

    // --- JNI seam (mobile/feather-android, ADR-007) -----------------------

    private external fun nativeCreate(width: Int, height: Int): Long
    private external fun nativeLoadHtml(handle: Long, html: String): Int
    private external fun nativeLoadUrl(handle: Long, url: String): Int
    private external fun nativeGoBack(handle: Long): Int
    private external fun nativeCanGoBack(handle: Long): Int
    private external fun nativeCurrentUrl(handle: Long): String?
    private external fun nativeTitle(handle: Long): String?
    private external fun nativeLastError(handle: Long): String?
    private external fun nativeRenderInto(handle: Long, out: ByteArray): Int
    private external fun nativeDebugDump(handle: Long, needle: String): String?
    private external fun nativePumpTurn(handle: Long): Int
    // Legacy sentinel (returns null): declared for API stability; render path is nativeRenderInto below.
    private external fun nativeRender(handle: Long): ByteArray?
    private external fun nativeImeCommit(handle: Long, text: String): Int
    private external fun nativeLinkAt(handle: Long, x: Float, y: Float): String?
    private external fun nativeTapAt(handle: Long, x: Float, y: Float): String?
    private external fun nativeFocusedInput(handle: Long): String?
    private external fun nativeSetFocusedInput(handle: Long, value: String): Int
    private external fun nativeSetTextScale(handle: Long, scale: Float): Int
    private external fun nativeSetZoom(handle: Long, scale: Float): Int
    private external fun nativeGetZoom(handle: Long): Float
    private external fun nativePresentScale(handle: Long): Float
    private external fun nativeFind(handle: Long, query: String): String?
    private external fun nativeFindStep(handle: Long, backward: Int): String?
    private external fun nativeClearFind(handle: Long): Int
    private external fun nativeSetColorScheme(handle: Long, value: String): Int
    private external fun nativeSetContrast(handle: Long, value: String): Int
    private external fun nativeReload(handle: Long): Int
    private external fun nativeScrollOffset(handle: Long): Float
    private external fun nativeSetHttpsOnly(handle: Long, on: Int): Int
    private external fun nativeGetHttpsOnly(handle: Long): Int
    private external fun nativeSetThirdPartyCookies(handle: Long, allow: Int): Int
    private external fun nativeFindScroll(handle: Long): Int
    private external fun nativeSetDownloadsEnabled(handle: Long, on: Int): Int
    private external fun nativeDownloads(handle: Long): String?
    private external fun nativeFindRects(handle: Long): String?
    private external fun nativeFetchBytes(handle: Long, url: String): ByteArray?
    private external fun nativeSetSize(handle: Long, width: Int, height: Int): Int
    private external fun nativeSetPaused(handle: Long, paused: Int): Int
    private external fun nativeTouchScroll(handle: Long, dy: Int): Int
    private external fun nativeDestroy(handle: Long): Int

    companion object {
        // nativeLoadUrl codes (mobile/feather-android): 0 ok,
        // -6 blocked scheme, -7 network, -8 invalid URL, -3 other.
        private const val RC_BLOCKED = -6
        private const val RC_NET = -7
        private const val RC_INVALID = -8

        private val SPACES = listOf("Personal", "Research", "Reading", "Work")
        private const val REQ_VOICE = 1001
        private const val REQ_SCAN = 1002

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
