// Feather iOS host (P5/M3, ADR-006) — SwiftUI shell over the
// `feather-ios` C-ABI seam, mirroring the Android MainActivity surface:
// address bar, back/forward, find, zoom, dark, reload, HTTPS/cookies,
// downloads, link taps, long-press, pinch, drag scroll, pull-reload,
// resize on rotation, Files save for downloads.
// Links `libfeather_ios.a` (built by the ios-simulator CI job).
// NOT compiled on Linux — compile proof is the macos-latest CI job.

import SwiftUI
import UIKit
import Speech
import Vision
import VisionKit
import AVFoundation

typealias FeatherHandle = UnsafeMutableRawPointer

@_silgen_name("feather_create") func feather_create(_ width: UInt32, _ height: UInt32) -> FeatherHandle?
@_silgen_name("feather_destroy") func feather_destroy(_ handle: FeatherHandle?) -> Int32
@_silgen_name("feather_free_string") func feather_free_string(_ ptr: UnsafeMutablePointer<CChar>?)
@_silgen_name("feather_load_url") func feather_load_url(_ handle: FeatherHandle?, _ url: UnsafePointer<CChar>?) -> Int32
@_silgen_name("feather_load_html") func feather_load_html(_ handle: FeatherHandle?, _ html: UnsafePointer<CChar>?) -> Int32
@_silgen_name("feather_render_into") func feather_render_into(_ handle: FeatherHandle?, _ out: UnsafeMutablePointer<UInt8>?, _ len: Int) -> Int32
@_silgen_name("feather_current_url") func feather_current_url(_ handle: FeatherHandle?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_title") func feather_title(_ handle: FeatherHandle?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_last_error") func feather_last_error(_ handle: FeatherHandle?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_touch_scroll") func feather_touch_scroll(_ handle: FeatherHandle?, _ dy: Float) -> Int32
@_silgen_name("feather_set_size") func feather_set_size(_ handle: FeatherHandle?, _ w: UInt32, _ h: UInt32) -> Int32
@_silgen_name("feather_set_zoom") func feather_set_zoom(_ handle: FeatherHandle?, _ scale: Float) -> Int32
@_silgen_name("feather_get_zoom") func feather_get_zoom(_ handle: FeatherHandle?) -> Float
@_silgen_name("feather_link_at") func feather_link_at(_ handle: FeatherHandle?, _ x: Float, _ y: Float) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_find") func feather_find(_ handle: FeatherHandle?, _ query: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_find_step") func feather_find_step(_ handle: FeatherHandle?, _ backward: Int32) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_clear_find") func feather_clear_find(_ handle: FeatherHandle?) -> Int32
@_silgen_name("feather_find_scroll") func feather_find_scroll(_ handle: FeatherHandle?) -> Int32
@_silgen_name("feather_find_rects") func feather_find_rects(_ handle: FeatherHandle?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_set_text_scale") func feather_set_text_scale(_ handle: FeatherHandle?, _ scale: Float) -> Int32
@_silgen_name("feather_set_color_scheme") func feather_set_color_scheme(_ handle: FeatherHandle?, _ value: UnsafePointer<CChar>?) -> Int32
@_silgen_name("feather_set_contrast") func feather_set_contrast(_ handle: FeatherHandle?, _ value: UnsafePointer<CChar>?) -> Int32
@_silgen_name("feather_reload") func feather_reload(_ handle: FeatherHandle?) -> Int32
@_silgen_name("feather_scroll_offset") func feather_scroll_offset(_ handle: FeatherHandle?) -> Float
@_silgen_name("feather_set_https_only") func feather_set_https_only(_ handle: FeatherHandle?, _ on: Int32) -> Int32
@_silgen_name("feather_get_https_only") func feather_get_https_only(_ handle: FeatherHandle?) -> Int32
@_silgen_name("feather_set_third_party_cookies") func feather_set_third_party_cookies(_ handle: FeatherHandle?, _ allow: Int32) -> Int32
@_silgen_name("feather_set_downloads_enabled") func feather_set_downloads_enabled(_ handle: FeatherHandle?, _ on: Int32) -> Int32
@_silgen_name("feather_downloads") func feather_downloads(_ handle: FeatherHandle?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_fetch_bytes") func feather_fetch_bytes(_ handle: FeatherHandle?, _ url: UnsafePointer<CChar>?, _ out: UnsafeMutablePointer<UInt8>?, _ cap: Int) -> Int32
@_silgen_name("feather_ime_commit") func feather_ime_commit(_ handle: FeatherHandle?, _ text: UnsafePointer<CChar>?) -> Int32
@_silgen_name("feather_set_paused") func feather_set_paused(_ handle: FeatherHandle?, _ paused: Int32) -> Int32
@_silgen_name("feather_is_paused") func feather_is_paused(_ handle: FeatherHandle?) -> Int32

private func takeString(_ p: UnsafeMutablePointer<CChar>?) -> String? {
    guard let p else { return nil }
    let s = String(cString: p)
    feather_free_string(p)
    return s
}

/// One browser tab (mirrors Android `Tab`).
final class FeatherTab: ObservableObject {
    let handle: FeatherHandle?
    @Published var url: String = "about:blank"
    @Published var title: String = "New tab"
    @Published var httpsOnly = true
    @Published var allowCookies = false
    @Published var dark = false
    @Published var highContrast = false
    @Published var textScale: Double = 1.0
    @Published var isLoading = false
    @Published var errorMessage: String? = nil
    private let engineLock = NSLock()
    private var loadGen: UInt64 = 0
    var history: [String] = []
    var forwardHistory: [String] = []
    var isPrivate = false
    var surfaceWidth = 1
    var surfaceHeight = 1

    init(width: Int, height: Int) {
        surfaceWidth = max(width, 1)
        surfaceHeight = max(height, 1)
        handle = feather_create(UInt32(surfaceWidth), UInt32(surfaceHeight))
    }

    deinit { feather_destroy(handle) }

    func resize(_ w: Int, _ h: Int) {
        surfaceWidth = max(w, 1); surfaceHeight = max(h, 1)
        _ = feather_set_size(handle, UInt32(surfaceWidth), UInt32(surfaceHeight))
    }

    func load(_ target: String) {
        guard !target.isEmpty else { return }
        if target != url { history.append(url); forwardHistory.removeAll() }
        url = target
        errorMessage = nil
        loadGen &+= 1
        let gen = loadGen
        isLoading = true
        let handle = self.handle
        let lock = self.engineLock
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            lock.lock()
            _ = feather_clear_find(handle)
            let rc = target.withCString { feather_load_url(handle, $0) }
            let err = (rc != 0) ? takeString(feather_last_error(handle)) : nil
            lock.unlock()
            DispatchQueue.main.async {
                guard let self, self.loadGen == gen else { return }
                self.isLoading = false
                if rc == 0 {
                    self.errorMessage = nil
                    self.syncMeta()
                } else {
                    self.errorMessage = err ?? "Load failed (code \(rc))"
                }
            }
        }
    }

    func loadHTML(_ html: String) {
        engineLock.lock()
        _ = feather_load_html(handle, html)
        engineLock.unlock()
        errorMessage = nil
        syncMeta()
    }

    func reload() {
        guard !url.isEmpty, url != "about:blank" else { return }
        loadGen &+= 1
        let gen = loadGen
        isLoading = true
        errorMessage = nil
        let handle = self.handle
        let lock = self.engineLock
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            lock.lock()
            let rc = feather_reload(handle)
            let err = takeString(feather_last_error(handle))
            lock.unlock()
            DispatchQueue.main.async {
                guard let self, self.loadGen == gen else { return }
                self.isLoading = false
                if rc == 0 && (err == nil || err!.isEmpty) {
                    self.syncMeta()
                } else {
                    self.errorMessage = err ?? "Reload failed"
                }
            }
        }
    }

    func isPaused() -> Bool { feather_is_paused(handle) != 0 }

    func goBack() {
        guard let p = history.popLast() else { return }
        forwardHistory.append(url); load(p)
    }

    func goForward() {
        guard let n = forwardHistory.popLast() else { return }
        history.append(url); load(n)
    }

    func syncMeta() {
        if let u = takeString(feather_current_url(handle)), !u.isEmpty { url = u }
        if let t = takeString(feather_title(handle)), !t.isEmpty { title = t }
    }

    func renderImage() -> UIImage? {
        var buf = [UInt8](repeating: 0, count: surfaceWidth * surfaceHeight * 4)
        let rc = buf.withUnsafeMutableBufferPointer { feather_render_into(handle, $0.baseAddress, $0.count) }
        guard rc == 0, let provider = CGDataProvider(data: Data(buf) as CFData),
              let img = CGImage(width: surfaceWidth, height: surfaceHeight, bitsPerComponent: 8,
                                bitsPerPixel: 32, bytesPerRow: surfaceWidth * 4,
                                space: CGColorSpaceCreateDeviceRGB(),
                                bitmapInfo: CGBitmapInfo(rawValue: CGBitmapInfo.byteOrder32Big.rawValue
                                    | CGImageAlphaInfo.premultipliedLast.rawValue),
                                provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
        else { return nil }
        return UIImage(cgImage: img)
    }

    func paintFindHighlights(into image: UIImage) -> UIImage {
        guard let raw = takeString(feather_find_rects(handle)), !raw.isEmpty else { return image }
        let zoom = feather_get_zoom(handle)
        let scroll = feather_scroll_offset(handle)
        let fmt = UIGraphicsImageRendererFormat()
        fmt.scale = image.scale
        let renderer = UIGraphicsImageRenderer(size: image.size, format: fmt)
        return renderer.image { _ in
            image.draw(at: .zero)
            for line in raw.split(separator: "\n", omittingEmptySubsequences: true) {
                let parts = line.split(separator: ",").compactMap { Double($0) }
                guard parts.count == 5 else { continue }
                let rect = CGRect(x: CGFloat(parts[0]) * CGFloat(zoom),
                                   y: CGFloat(parts[1] - Double(scroll)) * CGFloat(zoom),
                                   width: CGFloat(parts[2]) * CGFloat(zoom),
                                   height: CGFloat(parts[3]) * CGFloat(zoom))
                if parts[4] > 0.5 { UIColor.orange.setFill() } else { UIColor.yellow.setFill() }
                UIBezierPath(rect: rect).fill()
            }
        }
    }

    func linkAt(x: CGFloat, y: CGFloat) -> String? {
        takeString(feather_link_at(handle, Float(x), Float(y)))
    }

    func find(_ q: String) -> String {
        takeString(feather_find(handle, q)) ?? "0,0"
    }

    func findStep(backward: Bool) -> String {
        let s = takeString(feather_find_step(handle, backward ? 1 : 0)) ?? "0,0"
        _ = feather_find_scroll(handle)
        return s
    }

    func scroll(by dy: CGFloat) { _ = feather_touch_scroll(handle, Float(dy)) }
    func scrollOffset() -> Float { feather_scroll_offset(handle) }
    func zoom() -> Float { feather_get_zoom(handle) }
    func setZoom(_ z: Float) { _ = feather_set_zoom(handle, z) }
    func setTextScale(_ s: Double) { textScale = s; _ = feather_set_text_scale(handle, Float(s)) }
    func setDark(_ on: Bool) {
        dark = on
        let value = on ? "dark" : "light"
        _ = value.withCString { feather_set_color_scheme(handle, $0) }
    }
    func setContrast(_ on: Bool) {
        highContrast = on
        let value = on ? "more" : "no-preference"
        _ = value.withCString { feather_set_contrast(handle, $0) }
    }
    func setHttps(_ on: Bool) { httpsOnly = on; _ = feather_set_https_only(handle, on ? 1 : 0) }
    func syncHttps() { httpsOnly = feather_get_https_only(handle) != 0 }
    func setCookies(_ allow: Bool) { allowCookies = allow; _ = feather_set_third_party_cookies(handle, allow ? 1 : 0) }
    func setPaused(_ p: Bool) { _ = feather_set_paused(handle, p ? 1 : 0) }

    func downloadsList() -> [String] {
        (takeString(feather_downloads(handle)) ?? "").split(separator: "\n").map(String.init)
    }

    @discardableResult
    func fetchBytes(_ url: String, cap: Int = 32 * 1024 * 1024) -> Data? {
        var buf = [UInt8](repeating: 0, count: cap)
        let n = url.withCString { cUrl in
            buf.withUnsafeMutableBufferPointer { ptr in
                feather_fetch_bytes(handle, cUrl, ptr.baseAddress, cap)
            }
        }
        guard n > 0 else { return nil }
        return Data(buf.prefix(Int(n)))
    }
}

struct FeatherHostView: View {
    @State private var tabs: [FeatherTab] = [FeatherTab(width: 390, height: 844)]
    @State private var activeTabIndex = 0
    @State private var privateMode = false
    private var tab: FeatherTab { tabs[clampedActive] }
    private var clampedActive: Int { min(max(activeTabIndex, 0), max(tabs.count - 1, 0)) }
    @State private var address = ""
    @State private var findQuery = ""
    @State private var findCount = "0,0"
    @State private var zoomScale: Double = 1.0
    @State private var pageImage: UIImage?
    @State private var showingDownloads = false
    @State private var linkMenuURL: String?
    @State private var lastTapPoint: CGPoint = .zero
    @State private var longPressWork: DispatchWorkItem?
    @State private var dragAccum: CGFloat = 0
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                TextField("Search or enter URL", text: $address)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { submitAddress() }
                Button("Go") { submitAddress() }
                VoiceScanHostView { text in
                    address = text
                    submitAddress()
                }
            }.padding(12)
            Text(tab.title).font(.headline).lineLimit(1)
            Text(tab.url).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            GeometryReader { geo in
                surface
                    .onAppear { applySize(geo.size) }
                    .onChange(of: geo.size) { _, newSize in applySize(newSize) }
            }
            tabSwitcher
            controls
        }
        .onAppear {
            tab.resize(Int(UIScreen.main.bounds.width), Int(UIScreen.main.bounds.height))
            refreshRender()
        }
        .onChange(of: scenePhase) { _, phase in
            tab.setPaused(phase != .active)
            if phase == .active, tab.isPaused() == false { refreshRender() }
            if phase == .active, tab.isPaused() { tab.setPaused(false); refreshRender() }
        }
    }

    private var surface: some View {
        Group {
            if let img = pageImage {
                Image(uiImage: img).resizable().scaledToFit()
            } else {
                Color(.systemGray6)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.white)
        .gesture(
            SimultaneousGesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { v in
                        lastTapPoint = v.startLocation
                        if scrollOffsetIsTop && v.translation.height > 0 {
                            dragAccum += v.translation.height
                            if dragAccum > 72 { dragAccum = 0; tab.reload(); refreshRender() }
                        } else {
                            tab.scroll(by: -v.translation.height)
                            refreshRenderThrottled()
                        }
                    }
                    .onEnded { _ in dragAccum = 0 },
                MagnificationGesture()
                    .onChanged { s in
                        let next = (Double(tab.zoom()) * s).clamped(to: 0.25...5.0)
                        tab.setZoom(Float(next)); zoomScale = next
                    }
                    .onEnded { _ in refreshRender() }
            )
        )
        .onTapGesture { pos in
            longPressWork?.cancel(); longPressWork = nil
            guard let u = tab.linkAt(x: pos.x, y: pos.y) else { return }
            navigate(u)
        }
        .onLongPressGesture(minimumDuration: 0.5, pressing: { pressing in
            if pressing {
                longPressWork?.cancel()
                let work = DispatchWorkItem {
                    if let u = tab.linkAt(x: lastTapPoint.x, y: lastTapPoint.y) {
                        linkMenuURL = u
                    }
                }
                longPressWork = work
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.5, execute: work)
            } else {
                longPressWork?.cancel()
                longPressWork = nil
            }
        }) {
            if let u = tab.linkAt(x: lastTapPoint.x, y: lastTapPoint.y) {
                linkMenuURL = u
            }
        }
        .sheet(isPresented: Binding(get: { linkMenuURL != nil }, set: { if !$0 { linkMenuURL = nil } })) {
            VStack(alignment: .leading, spacing: 12) {
                if let u = linkMenuURL {
                    Text(u).lineLimit(2)
                    Button("Open") { navigate(u); linkMenuURL = nil }
                    Button("Copy link") { UIPasteboard.general.string = u; linkMenuURL = nil }
                    Button("Download") { download(u); linkMenuURL = nil }
                }
                Button("Close") { linkMenuURL = nil }
            }.padding()
        }
        .contextMenu {
            if let u = linkMenuURL {
                Button("Open") { navigate(u) }
                Button("Copy link") { UIPasteboard.general.string = u }
                Button("Download") { download(u) }
            }
        }
    }

    private var downloadRows: [(name: String, url: String)] {
        tab.downloadsList().compactMap { line -> (name: String, url: String)? in
            let parts = line.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
            guard parts.count >= 5 else { return nil }
            return (name: parts[0], url: parts[4])
        }
    }

    private var scrollOffsetIsTop: Bool { tab.scrollOffset() <= 0 }

    private var tabSwitcher: some View {
        HStack(spacing: 12) {
            Menu("Tabs (\(tabs.count))") {
                ForEach(Array(tabs.enumerated()), id: \.offset) { idx, one in
                    Button("\(one.isPrivate ? "🔒 " : "")\(one.title)") {
                        activeTabIndex = idx
                        address = one.url
                        refreshRender()
                    }
                }
                Button("New tab") { openNewTab(privateTab: false) }
                Button("New private tab") { openNewTab(privateTab: true) }
                Button("Close tab") { closeActiveTab() }
            }
            Button(privateMode ? "Private: on" : "Private: off") { privateMode.toggle() }
        }
        .padding(.horizontal, 12)
    }

    private func openNewTab(privateTab: Bool) {
        let w = Int(UIScreen.main.bounds.width)
        let h = Int(UIScreen.main.bounds.height)
        let nt = FeatherTab(width: w, height: h)
        nt.isPrivate = privateTab || privateMode
        nt.setHttps(tab.httpsOnly)
        nt.setDark(tab.dark)
        nt.setContrast(tab.highContrast)
        nt.setCookies(tab.allowCookies)
        if nt.isPrivate { nt.setCookies(false) }
        tabs.append(nt)
        activeTabIndex = tabs.count - 1
        address = ""
        refreshRender()
    }

    private func closeActiveTab() {
        guard tabs.count > 1 else { return }
        tabs.remove(at: clampedActive)
        activeTabIndex = min(activeTabIndex, tabs.count - 1)
        address = tab.url
        refreshRender()
    }

    private var controls: some View {
        VStack(spacing: 8) {
            HStack(spacing: 20) {
                Button("‹ Back") { tab.goBack(); refreshRender() }
                Button("Reload") { tab.reload(); refreshRender() }
                Button("Downloads") { showingDownloads = true }
                    .sheet(isPresented: $showDocumentPicker) {
                        if let exportURL {
                            ShareSheet(activityItems: [exportURL])
                        }
                    }
                    .sheet(isPresented: $showingDownloads) {
                        NavigationView {
                            List {
                                ForEach(Array(downloadRows.enumerated()), id: \.offset) { _, row in
                                    Button(row.name) {
                                        showingDownloads = false
                                        download(row.url)
                                    }
                                }
                            }
                            .navigationTitle("Downloads")
                            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { showingDownloads = false } } }
                        }
                    }
                Menu("Aa") {
                    ForEach([1.0, 1.25, 1.5, 1.75, 2.0], id: \.self) { s in
                        Button("Text \(Int(s * 100))%") { tab.setTextScale(s) }
                    }
                    Button(tab.dark ? "Light mode" : "Dark mode") { tab.setDark(!tab.dark); refreshRender() }
                    Button(tab.highContrast ? "High contrast: on" : "High contrast: off") { tab.setContrast(!tab.highContrast); refreshRender() }
                    Button(tab.httpsOnly ? "HTTPS-only: on" : "HTTPS-only: off") { tab.setHttps(!tab.httpsOnly); tab.reload() }
                    Button(tab.allowCookies ? "Cookies: allow" : "Cookies: block") { tab.setCookies(!tab.allowCookies) }
                }
            }
            HStack(spacing: 12) {
                TextField("Find", text: $findQuery).textFieldStyle(.roundedBorder)
                Button("Find") { findCount = tab.find(findQuery); _ = feather_find_scroll(tab.handle); refreshRender() }
                Button("Prev") { findCount = tab.findStep(backward: true); refreshRender() }
                Text(findCount).font(.caption)
                Slider(value: $zoomScale, in: 0.5...2.0) { _ in tab.setZoom(Float(zoomScale)) }
                    .frame(width: 90)
            }
            .padding(.horizontal, 12)
        }
        .padding(12)
    }

    private func applySize(_ size: CGSize) {
        let w = max(Int(size.width), 1)
        let h = max(Int(size.height), 1)
        if w != tab.surfaceWidth || h != tab.surfaceHeight {
            tab.resize(w, h)
            refreshRender()
        }
    }

    private func refreshRender() {
        guard let img = tab.renderImage() else { return }
        pageImage = tab.paintFindHighlights(into: img)
    }

    private func refreshRenderThrottled() { refreshRender() }

    private func submitAddress() {
        let raw = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty else { return }
        let lowered = raw.lowercased()
        if lowered.hasPrefix("javascript:") || lowered.hasPrefix("vbscript:") { return }
        let target: String
        if raw.contains("://") || lowered.hasPrefix("about:") || lowered.hasPrefix("data:") {
            target = raw
        } else if !raw.contains(" ") && raw.contains(".") {
            target = "https://" + raw
        } else {
            target = "https://duckduckgo.com/?q=" +
                (raw.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? raw)
        }
        _ = raw.withCString { feather_ime_commit(tab.handle, $0) }
        address = target
        tab.load(target)
        refreshRender()
    }

    private func navigate(_ u: String) {
        let l = u.lowercased()
        if l.hasPrefix("mailto:") || l.hasPrefix("tel:") || l.hasPrefix("sms:") || l.hasPrefix("geo:") || l.hasPrefix("intent:") {
            if let url = URL(string: u) { UIApplication.shared.open(url) }
        } else {
            tab.load(u)
        }
        refreshRender()
    }

    @State private var exportURL: URL?
    @State private var showDocumentPicker = false

    private func download(_ u: String) {
        _ = feather_set_downloads_enabled(tab.handle, 1)
        DispatchQueue.global(qos: .background).async {
            guard let data = tab.fetchBytes(u) else { return }
            let rawName = (u.split(separator: "/").last.map(String.init) ?? "download")
            let name = rawName.isEmpty ? "download" : rawName
            let url = FileManager.default.temporaryDirectory.appendingPathComponent(name)
            try? data.write(to: url, options: .atomic)
            DispatchQueue.main.async {
                exportURL = url
                showDocumentPicker = true
            }
        }
    }
}

extension Array {
    func getOrElse(_ index: Int, _ fallback: @autoclosure () -> Element) -> Element {
        indices.contains(index) ? self[index] : fallback()
    }
}

extension Comparable {
    func clamped(to range: ClosedRange<Self>) -> Self { min(max(self, range.lowerBound), range.upperBound) }
}

struct ShareSheet: UIViewControllerRepresentable {
    let activityItems: [Any]
    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: activityItems, applicationActivities: nil)
    }
    func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
}

/// Live speech capture (AVAudioEngine -> SFSpeechRecognizer).
/// Mirrors Android REQ_VOICE: result fills address + submits.
final class VoiceCapture: NSObject, ObservableObject {
    private let recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US"))
    private let engine = AVAudioEngine()
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    @Published var isListening = false
    var onResult: ((String) -> Void)?

    func start() {
        guard let recognizer, recognizer.isAvailable else { return }
        SFSpeechRecognizer.requestAuthorization { [weak self] _ in
            self?.begin()
        }
    }

    private func begin() {
        let session = AVAudioSession.sharedInstance()
        try? session.setCategory(.record, mode: .default, options: .duckOthers)
        try? session.setActive(true, options: .notifyOthersOnDeactivation)
        let req = SFSpeechAudioBufferRecognitionRequest()
        req.requiresOnDeviceRecognition = false
        if #available(iOS 13, *) { req.shouldReportPartialResults = true }
        request = req
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { [weak self] buffer, _ in
            self?.request?.append(buffer)
        }
        engine.prepare()
        try? engine.start()
        isListening = true
        task = recognizer?.recognitionTask(with: req) { [weak self] result, error in
            guard let self else { return }
            if let result, result.isFinal || error != nil {
                let text = result.bestTranscription.formattedString
                self.stop()
                if !text.isEmpty { self.onResult?(text) }
            }
        }
    }

    func stop() {
        engine.stop()
        engine.inputNode.removeTap(onBus: 0)
        request?.endAudio()
        task?.cancel()
        request = nil
        task = nil
        isListening = false
    }
}

/// QR/barcode scan presentation (VisionKit DataScannerViewController).
final class ScanCoordinator: NSObject, DataScannerViewControllerDelegate {
    var onResult: ((String) -> Void)?

    func dataScanner(_ scanner: DataScannerViewController, didAdd addedItems: [RecognizedItem], allItems: [RecognizedItem]) {
        for item in addedItems {
            if case .barcode(let payload) = item,
               let value = payload.payloadStringValue, !value.isEmpty {
                onResult?(value)
                scanner.stopScanning()
                return
            }
        }
    }

    func dataScanner(_ scanner: DataScannerViewController, didError error: Error) {
        scanner.stopScanning()
    }
}

struct VoiceScanHostView: View {
    @StateObject private var voice = VoiceCapture()
    @State private var scanCoordinator = ScanCoordinator()
    @State private var showingScanner = false

    var onText: (String) -> Void

    var body: some View {
        HStack(spacing: 12) {
            Button(voice.isListening ? "■ Stop" : "🎤") {
                if voice.isListening {
                    voice.stop()
                } else {
                    voice.onResult = { text in
                        onText(text)
                    }
                    voice.start()
                }
            }
            Button("▦") { showingScanner = true }
                .disabled(!DataScannerViewController.isSupported)
        }
        .sheet(isPresented: $showingScanner) {
            ScanView(coordinator: scanCoordinator) { text in
                showingScanner = false
                onText(text)
            }
        }
        .onAppear {
            scanCoordinator.onResult = { text in
                showingScanner = false
                onText(text)
            }
        }
    }
}

struct ScanView: UIViewControllerRepresentable {
    let coordinator: ScanCoordinator
    var onResult: (String) -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode()], qualityLevel: .balanced,
                                                    recognizesMultipleItems: false, isHighFrameRateTrackingEnabled: false,
                                                    isHighlightingEnabled: true)
        scanner.delegate = coordinator
        coordinator.onResult = { text in
            onResult(text)
        }
        return scanner
    }

    func updateUIViewController(_ uiViewController: DataScannerViewController, context: Context) {
        try? uiViewController.startScanning()
    }
}

@main
struct FeatherApp: App {
    var body: some Scene {
        WindowGroup { FeatherHostView() }
    }
}
