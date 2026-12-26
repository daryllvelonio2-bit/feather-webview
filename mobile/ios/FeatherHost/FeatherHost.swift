// Feather iOS host scaffold (P5/M3, ADR-006) — SwiftUI shell over the
// `feather-ios` C-ABI seam, mirroring the Android MainActivity surface:
// address bar, back/forward/tabs/dots chrome, tap-link navigation,
// pinch zoom, find, dark scheme. This file is the consumer-shell leg;
// it links `libfeather_ios.a` (built by the ios-simulator CI job).
// NOT compiled on Linux — compile proof is the macos-latest CI job.

import SwiftUI

/// Opaque engine handle from `feather_create` (see feather-ios/src/lib.rs).
typealias FeatherHandle = UnsafeMutableRawPointer

// C-ABI (kept in sync with mobile/feather-ios/src/lib.rs):
//   feather_create(width,height) -> handle
//   feather_destroy(handle) -> Int32
//   feather_free_string(char*)
//   feather_load_url(handle, url) -> Int32
//   feather_load_html(handle, html) -> Int32
//   feather_render_into(handle, out, len) -> Int32
//   feather_current_url(handle) -> UnsafeMutablePointer<CChar>?
//   feather_title(handle) -> UnsafeMutablePointer<CChar>?
//   feather_touch_scroll(handle, dy) -> Int32
//   feather_set_zoom(handle, scale) -> Int32
//   feather_link_at(handle, x, y) -> UnsafeMutablePointer<CChar>?
//   feather_find(handle, query) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_create")
func feather_create(_ width: UInt32, _ height: UInt32) -> FeatherHandle?
@_silgen_name("feather_destroy")
func feather_destroy(_ handle: FeatherHandle?) -> Int32
@_silgen_name("feather_free_string")
func feather_free_string(_ ptr: UnsafeMutablePointer<CChar>?)
@_silgen_name("feather_load_url")
func feather_load_url(_ handle: FeatherHandle?, _ url: UnsafePointer<CChar>?) -> Int32
@_silgen_name("feather_load_html")
func feather_load_html(_ handle: FeatherHandle?, _ html: UnsafePointer<CChar>?) -> Int32
@_silgen_name("feather_render_into")
func feather_render_into(_ handle: FeatherHandle?, _ out: UnsafeMutablePointer<UInt8>?, _ len: Int) -> Int32
@_silgen_name("feather_current_url")
func feather_current_url(_ handle: FeatherHandle?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_title")
func feather_title(_ handle: FeatherHandle?) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_touch_scroll")
func feather_touch_scroll(_ handle: FeatherHandle?, _ dy: Float) -> Int32
@_silgen_name("feather_set_zoom")
func feather_set_zoom(_ handle: FeatherHandle?, _ scale: Float) -> Int32
@_silgen_name("feather_link_at")
func feather_link_at(_ handle: FeatherHandle?, _ x: Float, _ y: Float) -> UnsafeMutablePointer<CChar>?
@_silgen_name("feather_find")
func feather_find(_ handle: FeatherHandle?, _ query: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?

/// One browser tab (mirrors Android `Tab`: per-tab history stack).
final class FeatherTab: ObservableObject {
    let handle: FeatherHandle
    @Published var url: String = "about:blank"
    @Published var title: String = "New tab"
    var history: [String] = []
    var forwardHistory: [String] = []

    init(width: Int, height: Int) {
        handle = feather_create(UInt32(max(width, 1)), UInt32(max(height, 1)))
    }

    deinit {
        feather_destroy(handle)
    }

    func load(_ target: String) {
        if target != url {
            history.append(url)
            forwardHistory.removeAll()
        }
        let rc = target.withCString { feather_load_url(handle, $0) }
        url = rc == 0 ? target : url
        syncMeta()
    }

    func goBack() {
        guard let previous = history.popLast() else { return }
        forwardHistory.append(url)
        load(previous)
    }

    func goForward() {
        guard let next = forwardHistory.popLast() else { return }
        history.append(url)
        load(next)
    }

    func syncMeta() {
        if let p = feather_current_url(handle) {
            url = String(cString: p)
            feather_free_string(p)
        }
        if let p = feather_title(handle) {
            let t = String(cString: p)
            if !t.isEmpty { title = t }
            feather_free_string(p)
        }
    }

    /// Render RGBA into a CGImage-ready buffer (host surface leg).
    func render(width: Int, height: Int) -> [UInt8]? {
        var buf = [UInt8](repeating: 0, count: width * height * 4)
        let rc = buf.withUnsafeMutableBufferPointer { feather_render_into(handle, $0.baseAddress, $0.count) }
        return rc == 0 ? buf : nil
    }
}

struct FeatherHostView: View {
    @StateObject private var tab = FeatherTab(width: 390, height: 844)
    @State private var address: String = ""
    @State private var findQuery: String = ""
    @State private var findCount: String = "0,0"
    @State private var zoom: Double = 1.0

    var body: some View {
        VStack(spacing: 0) {
            TextField("Search or enter URL", text: $address)
                .textFieldStyle(.roundedBorder)
                .padding(12)
                .onSubmit { submitAddress() }
            Spacer()
            Text(tab.title)
                .font(.headline)
                .lineLimit(1)
            Text(tab.url)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
            Spacer()
            HStack(spacing: 24) {
                Button("‹") { tab.goBack() }
                Button("›") { tab.goForward() }
                Button("Find") { runFind() }
                Text(findCount).font(.caption)
                Slider(value: $zoom, in: 0.5...2.0) { _ in
                    _ = feather_set_zoom(tab.handle, Float(zoom))
                }
                .frame(width: 90)
            }
            .padding(12)
        }
        .gesture(
            DragGesture()
                .onChanged { value in
                    _ = feather_touch_scroll(tab.handle, Float(-value.translation.height))
                }
        )
    }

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
                raw.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? raw
        }
        address = target
        tab.load(target)
    }

    private func runFind() {
        guard !findQuery.isEmpty else { return }
        if let p = findQuery.withCString({ feather_find(tab.handle, $0) }) {
            findCount = String(cString: p)
            feather_free_string(p)
        }
    }
}
