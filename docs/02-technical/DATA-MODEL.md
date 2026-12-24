# Data Model — Feather

## 1. DOM (in-memory, transient per document)

```rust
struct Document {
    arena: Vec<Node>,            // NodeId = index
    root: NodeId,                // <html>
    head: Option<NodeId>, body: Option<NodeId>,
    stylesheet_rules: Vec<CssRule>,
    version: u64,                // mutation counter
    url: Url, title: Option<String>,
}
enum NodeData {
    Document, Element(ElementData), Text(String), Comment(String), Doctype,
}
struct ElementData { tag: InternedStr, attrs: SmallVec<[(InternedStr, String); 4]>, children: Vec<NodeId> /*via arena links*/ }
```
Parent/child/sibling navigation via stored `parent: Option<NodeId>` + child list on parent node.
Stale-ID policy: single-threaded; debug builds assert ID validity.

## 2. Styles

```rust
struct ComputedStyle { /* resolved values, boxed/shared where large */
    display, position, width/height (LengthOrAuto), margin/padding [4],
    font_family, font_size, font_weight, color, background, borders,
    flex_props, text_align, line_height, visibility, opacity, ...
}
```
Stored per element in `Vec<Option<ComputedStyle>>` parallel to arena (style cache),
invalidated by version + selector-match dirtiness.

## 3. Layout

```rust
struct LayoutBox { kind: Block|Inline|Flex|Text, rect: Rect<f32>, children: Vec<LayoutBox>, node: NodeId }
```
Transient: rebuilt on relayout; retained only between paint requests.

## 4. Paint

```rust
enum PaintOp { Fill{rect,color}, Border{rect,widths,colors}, TextRun{x,y,runs}, Image{rect,src:Arc<Image>} }
struct PaintList { ops: Vec<PaintOp>, damage: Rect }
```

## 5. Persistent Data (profile dir, P3+)

**Ownership split (ENGINE-BOUNDARY / ADR-005):** rows marked *(engine)* are
persisted by the engine only when an embedder configures `data_dir`; rows
marked *(shell)* are owned solely by the browser app (`browser/`) and never
touch engine code.

| Store | Owner | Format (choice) | Contents |
|---|---|---|---|
| Cookies | engine | JSON | name,value,domain,path,expires,secure,http_only |
| Cache | engine | files + index.json | response bodies keyed by hash(url+headers) |
| LocalStorage | engine (P4) | per-origin JSON files | key→string, origin-scoped |
| History | shell | SQLite (`rusqlite` only — JSONL alternative removed) | url, title, visit_count, last_visit (unix ms) |
| Bookmarks | shell | JSON tree | name, url, folder, added_at |
| Settings | shell | TOML | zoom, JS on/off, UA, themes, privacy toggles |

Rules: atomic writes (tmp+rename); corrupt file → backup `.bak` + fresh start + log;
version field in every file (`schema: 1`) with migration functions.

## 6. Networking State

```rust
struct LoadState { url, status, headers, bytes_received, redirect_chain: Vec<Url>, via_cache: bool }
struct CacheEntry { url, etag, last_modified, expires, body: Vec<u8> }
```

## 7. IDs & Versioning

`NodeId(u32)`, `TabId(u64)` monotonic; `document.version` u64. Cache keys: SHA-256(url NUL canonical-headers) hex.

## 8. Serialization Boundaries

Only across: IPC (JSON), persistence (above), tests (DOM dump = indented tree text). Internal structs are not serde by default.
