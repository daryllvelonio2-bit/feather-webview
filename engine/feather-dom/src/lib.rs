//! `feather-dom` — arena DOM + events (COMPONENTS.md §feather-dom).
//!
//! Governing specs: WHATWG DOM, `docs/02-technical/DATA-MODEL.md` §1.
//! Arena: `Vec<Node>` with `NodeId = u32` index (single-threaded DOM;
//! stale ids are a bug caught in debug asserts, never a panic in release).
//! Mutations bump `Document::version` so style/layout can invalidate
//! precisely the dirty scope instead of the whole tree.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::fmt;

/// Arena node handle: index into [`Document`]'s node arena.
pub type NodeId = u32;

/// Errors returned by DOM operations.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The node id is no longer valid (stale-id bug; debug-asserted).
    #[error("invalid node id: {0}")]
    InvalidNode(NodeId),
}

/// Node payload kinds (DATA-MODEL §1).
#[derive(Debug, Clone, PartialEq)]
pub enum NodeData {
    /// The document node itself (arena slot 0 of a fresh document).
    Document,
    /// A `<!doctype ...>` node (name recorded lowercased).
    Doctype(String),
    /// An element node.
    Element(ElementData),
    /// Character data.
    Text(String),
    /// A comment node's data (without the `<!-- -->` markers).
    Comment(String),
}

/// Element payload: tag name (lowercased by the parser) + attributes.
///
/// Attributes are stored in source order; duplicate names keep the first
/// value (HTML spec). String interning is a later optimization
/// (PERFORMANCE) and does not change this public shape.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ElementData {
    /// Lowercased tag name (e.g. `"div"`).
    pub tag: String,
    /// `(name, value)` pairs in source order; names lowercased.
    pub attrs: Vec<(String, String)>,
}

/// One arena slot: payload plus tree links.
#[derive(Debug, Clone)]
pub struct Node {
    /// Parent node, `None` only for the document node.
    pub parent: Option<NodeId>,
    /// Child nodes in document order.
    pub children: Vec<NodeId>,
    /// Node payload.
    pub data: NodeData,
}

/// Event propagation phase (COMPONENTS §feather-dom).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventPhase {
    /// Travelling from the document down to the target's ancestors.
    Capture,
    /// Invoking listeners registered on the target itself.
    Target,
    /// Travelling from the target's ancestors back up to the document.
    Bubble,
}

/// A DOM event in flight (A2 core; full WHATWG EventInit lands with B3/P1).
pub struct Event {
    /// Event type string (e.g. `"click"`).
    pub kind: String,
    /// Whether the event propagates past the target (bubble phase).
    pub bubbles: bool,
    /// Set by listeners via [`Event::prevent_default`].
    pub default_prevented: bool,
    /// Propagation phase at the currently invoked listener.
    pub phase: EventPhase,
}

impl Event {
    /// Create an event of `kind`; `bubbles` controls the bubble phase.
    pub fn new(kind: impl Into<String>, bubbles: bool) -> Self {
        Self {
            kind: kind.into(),
            bubbles,
            default_prevented: false,
            phase: EventPhase::Target,
        }
    }

    /// Mark the default action prevented (stops navigation/defaults, FR-B3).
    pub fn prevent_default(&mut self) {
        self.default_prevented = true;
    }
}

impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Event")
            .field("kind", &self.kind)
            .field("bubbles", &self.bubbles)
            .field("default_prevented", &self.default_prevented)
            .field("phase", &self.phase)
            .finish()
    }
}

type Listener = Box<dyn FnMut(&mut Event) + Send>;

/// The in-memory document tree (DATA-MODEL §1).
///
/// Stylesheet rules are owned by `feather-css` (A3) and are not stored
/// here yet. `version` is the mutation counter style/layout invalidate on.
#[derive(Default)]
pub struct Document {
    arena: Vec<Node>,
    /// Event listeners parallel to `arena` (per-node, registration order).
    /// Each entry is `(type, capture, handler)`.
    listeners: Vec<Vec<(String, bool, Listener)>>,
    version: u64,
}

impl Document {
    /// Deep-copy the arena (nodes/attrs/text) into a fresh document;
    /// listeners are not carried (they close over JS state). Used by
    /// the JS bridge to hand the page document to Boa and adopt
    /// mutations back (FR-B2 round-trip).
    pub fn clone_without_listeners(&self) -> Self {
        // Lane 29 (A2/FR-A2, X3/FR-X2 lossless): pre-size both
        // arenas to the source length so the bridge round-trip
        // performs one allocation per arena instead of geometric
        // growth reallocations. Payload clones are unchanged
        // (tag/attr/text strings deep-copy identically); listener
        // semantics unchanged (empty per node, counts = arena).
        let mut doc = Self {
            arena: Vec::with_capacity(self.arena.len()),
            listeners: Vec::with_capacity(self.listeners.len()),
            version: self.version,
        };
        for node in &self.arena {
            doc.arena.push(node.clone());
            doc.listeners.push(Vec::new());
        }
        doc
    }
}

impl Document {
    /// Create an empty document containing just the document node (id 0).
    pub fn new() -> Self {
        let mut doc = Self {
            arena: Vec::new(),
            listeners: Vec::new(),
            version: 0,
        };
        doc.arena.push(Node {
            parent: None,
            children: Vec::new(),
            data: NodeData::Document,
        });
        doc.listeners.push(Vec::new());
        doc
    }

    /// The document node id (always 0).
    pub fn document_node(&self) -> NodeId {
        0
    }

    /// Mutation counter (bumped by every structural mutation).
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Number of arena slots.
    pub fn node_count(&self) -> usize {
        self.arena.len()
    }

    /// Look up a node, erroring on a stale id (never panics).
    pub fn node(&self, id: NodeId) -> Result<&Node, Error> {
        self.arena.get(id as usize).ok_or(Error::InvalidNode(id))
    }

    /// Parent id, if the node is attached (`None` for the document node
    /// and stale ids). Used by selector matching (A3).
    pub fn parent_of(&self, id: NodeId) -> Option<NodeId> {
        self.arena.get(id as usize).and_then(|n| n.parent)
    }

    /// Child ids in order (empty for stale ids / leaf nodes).
    pub fn children_of(&self, id: NodeId) -> &[NodeId] {
        self.arena
            .get(id as usize)
            .map(|n| n.children.as_slice())
            .unwrap_or(&[])
    }

    /// Mutable lookup (internal mutation paths).
    fn node_mut(&mut self, id: NodeId) -> Result<&mut Node, Error> {
        self.arena
            .get_mut(id as usize)
            .ok_or(Error::InvalidNode(id))
    }

    /// Append a new node with `data` under `parent`; bumps `version`.
    pub fn append_child(&mut self, parent: NodeId, data: NodeData) -> Result<NodeId, Error> {
        self.node(parent)?;
        let id = self.arena.len() as NodeId;
        self.arena.push(Node {
            parent: Some(parent),
            children: Vec::new(),
            data,
        });
        self.listeners.push(Vec::new());
        self.node_mut(parent)?.children.push(id);
        self.version = self.version.wrapping_add(1);
        Ok(id)
    }

    /// Append an element node under `parent`.
    pub fn append_element(
        &mut self,
        parent: NodeId,
        tag: impl Into<String>,
        attrs: Vec<(String, String)>,
    ) -> Result<NodeId, Error> {
        self.append_child(
            parent,
            NodeData::Element(ElementData {
                tag: tag.into(),
                attrs,
            }),
        )
    }

    /// Append character data under `parent`, merging into a trailing text
    /// node when one exists (tokenizers emit many small runs).
    pub fn append_text(&mut self, parent: NodeId, text: &str) -> Result<NodeId, Error> {
        if text.is_empty() {
            return self.node(parent).map(|_| parent);
        }
        let trailing: Option<NodeId> = self
            .node(parent)?
            .children
            .last()
            .copied()
            .filter(|last| matches!(self.node(*last).map(|n| &n.data), Ok(NodeData::Text(_))));
        if let Some(last) = trailing {
            if let NodeData::Text(existing) = &mut self.node_mut(last)?.data {
                existing.push_str(text);
            }
            self.version = self.version.wrapping_add(1);
            return Ok(last);
        }
        self.append_child(parent, NodeData::Text(text.to_owned()))
    }

    /// Tag name of an element node (`""` for non-elements/stale ids).
    pub fn tag_name(&self, id: NodeId) -> &str {
        match self.node(id) {
            Ok(node) => match &node.data {
                NodeData::Element(el) => &el.tag,
                _ => "",
            },
            Err(_) => "",
        }
    }

    /// First attribute value of an element (`None` when absent).
    pub fn get_attr(&self, id: NodeId, name: &str) -> Option<&str> {
        match self.node(id) {
            Ok(node) => match &node.data {
                NodeData::Element(el) => el
                    .attrs
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.as_str()),
                _ => None,
            },
            Err(_) => None,
        }
    }

    /// Concatenated text of a node subtree (document order).
    ///
    /// Lane 38 (A2/FR-A2, X3/FR-X2 lossless): exact-size this
    /// subtree's text first (one counting walk over byte lengths,
    /// no allocation) so the result is a single allocation instead
    /// of geometric growth reallocations copying the accumulated
    /// text on every `text_content` call (title, `<style>`/`<script>`
    /// collection, inline layout, reader/find walks). Bytes and
    /// document order are unchanged.
    pub fn text_content(&self, id: NodeId) -> String {
        let mut out = String::with_capacity(self.text_content_len(id));
        self.collect_text(id, &mut out);
        out
    }

    /// Append this subtree's text to `out` (document order),
    /// returning the number of bytes appended. Streaming form of
    /// [`text_content`](Self::text_content) for callers that already
    /// hold a buffer (e.g. `<style>` text collection, layout inline
    /// flush lane 56), so no intermediate `String` is built and
    /// copied. Stale ids and text-free subtrees append nothing and
    /// return `0`.
    pub fn append_text_content(&self, id: NodeId, out: &mut String) -> usize {
        let before = out.len();
        self.collect_text(id, out);
        out.len() - before
    }

    /// Exact byte length of [`text_content`](Self::text_content)
    /// for `id` (text-node payloads only, document order; stale
    /// ids count 0). Counting walk only — allocates nothing.
    /// Public since lane 58 (A4/FR-A3, X3/FR-X2): layout's inline
    /// runs probe emptiness (`> 0`) before streaming a subtree's
    /// text into the line buffer, so the separator-space decision
    /// needs no intermediate `String`.
    pub fn text_content_len(&self, id: NodeId) -> usize {
        let Ok(node) = self.node(id) else {
            return 0;
        };
        match &node.data {
            NodeData::Text(text) => text.len(),
            _ => node.children.iter().fold(0usize, |acc, &child| {
                acc.saturating_add(self.text_content_len(child))
            }),
        }
    }

    fn collect_text(&self, id: NodeId, out: &mut String) {
        let Ok(node) = self.node(id) else {
            return;
        };
        match &node.data {
            NodeData::Text(text) => out.push_str(text),
            // Borrow children in place (lane 15 perf): the previous
            // `children.clone()` allocated a fresh Vec<NodeId> for
            // every non-text node on every textContent/title/reader
            // walk. `collect_text` takes `&self`, so no borrow of the
            // arena can be invalidated by recursion.
            _ => {
                for &child in &node.children {
                    self.collect_text(child, out);
                }
            }
        }
    }

    /// Mutable attribute write for the JS bridge (B2): sets/replaces
    /// `name` on an element node, bumping `version` so style/layout
    /// invalidate. Returns `false` for non-element/stale nodes.
    pub fn set_attr(&mut self, id: NodeId, name: &str, value: &str) -> bool {
        let Ok(node) = self.node_mut(id) else {
            return false;
        };
        match &mut node.data {
            NodeData::Element(el) => {
                if let Some(existing) = el.attrs.iter_mut().find(|(n, _)| n == name) {
                    existing.1 = value.to_owned();
                } else {
                    el.attrs.push((name.to_owned(), value.to_owned()));
                }
                self.version = self.version.wrapping_add(1);
                true
            }
            _ => false,
        }
    }

    /// Remove attribute `name` from an element node, bumping `version`
    /// if it existed. Returns `false` for non-element/stale nodes.
    pub fn remove_attr(&mut self, id: NodeId, name: &str) -> bool {
        let Ok(node) = self.node_mut(id) else {
            return false;
        };
        match &mut node.data {
            NodeData::Element(el) => {
                let before = el.attrs.len();
                el.attrs.retain(|(n, _)| n != name);
                if el.attrs.len() != before {
                    self.version = self.version.wrapping_add(1);
                }
                true
            }
            _ => false,
        }
    }

    /// Replace a node's text content (B2 `textContent` setter):
    /// clears children and installs one text node (or none for "").
    /// Raw character data payload for [`NodeData::Text`] and
    /// [`NodeData::Comment`] nodes (`None` for elements/document).
    pub fn node_data_text(&self, id: NodeId) -> Option<&str> {
        let Ok(node) = self.node(id) else {
            return None;
        };
        match &node.data {
            NodeData::Text(text) | NodeData::Comment(text) => Some(text.as_str()),
            _ => None,
        }
    }

    /// Bumps `version`. Returns `false` for stale ids.
    pub fn set_text_content(&mut self, id: NodeId, text: &str) -> bool {
        let Ok(node) = self.node_mut(id) else {
            return false;
        };
        match &mut node.data {
            NodeData::Text(existing) | NodeData::Comment(existing) => {
                existing.clear();
                existing.push_str(text);
                self.version = self.version.wrapping_add(1);
                return true;
            }
            _ => {}
        }
        node.children.clear();
        if !text.is_empty() {
            let _ = self.append_text(id, text);
        }
        self.version = self.version.wrapping_add(1);
        true
    }

    /// Append `child` under `parent` (B2 `appendChild`): detaches
    /// from any previous parent first. Bumps `version`. Stub-child
    /// guard: appending a node to itself or its descendant fails.
    pub fn append_existing(&mut self, parent: NodeId, child: NodeId) -> bool {
        if self.node(parent).is_err() || self.node(child).is_err() {
            return false;
        }
        // Cycle guard: child must not be an ancestor of parent.
        let mut cursor = Some(parent);
        while let Some(id) = cursor {
            if id == child {
                return false;
            }
            cursor = self.parent_of(id);
        }
        if let Some(old) = self.parent_of(child) {
            if let Ok(old_node) = self.node_mut(old) {
                old_node.children.retain(|c| *c != child);
            }
        }
        if let Ok(child_node) = self.node_mut(child) {
            child_node.parent = Some(parent);
        }
        if let Ok(parent_node) = self.node_mut(parent) {
            if !parent_node.children.contains(&child) {
                parent_node.children.push(child);
            }
        }
        self.version = self.version.wrapping_add(1);
        true
    }

    /// Remove `child` from its parent (detach). Bumps version.
    /// Returns false for stale ids / document node.
    pub fn remove_child(&mut self, child: NodeId) -> bool {
        if child == self.document_node() || self.node(child).is_err() {
            return false;
        }
        let Some(parent) = self.parent_of(child) else {
            return false;
        };
        if let Ok(parent_node) = self.node_mut(parent) {
            parent_node.children.retain(|c| *c != child);
        }
        if let Ok(child_node) = self.node_mut(child) {
            child_node.parent = None;
        }
        self.version = self.version.wrapping_add(1);
        true
    }

    /// Insert `child` under `parent` before `reference` (None = append).
    /// Detaches from any previous parent first (DOM move semantics).
    /// Cycle/stale guarded like [`Self::append_existing`].
    pub fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        reference: Option<NodeId>,
    ) -> bool {
        if self.node(parent).is_err() || self.node(child).is_err() {
            return false;
        }
        let mut cursor = Some(parent);
        while let Some(id) = cursor {
            if id == child {
                return false;
            }
            cursor = self.parent_of(id);
        }
        if let Some(r) = reference {
            if self.parent_of(r) != Some(parent) {
                return false;
            }
        }
        if reference == Some(child) {
            return true;
        }
        if let Some(old) = self.parent_of(child) {
            if let Ok(old_node) = self.node_mut(old) {
                old_node.children.retain(|c| *c != child);
            }
        }
        if let Ok(child_node) = self.node_mut(child) {
            child_node.parent = Some(parent);
        }
        let Ok(parent_node) = self.node_mut(parent) else {
            return false;
        };
        match reference {
            Some(r) => {
                if let Some(pos) = parent_node.children.iter().position(|c| *c == r) {
                    parent_node.children.insert(pos, child);
                } else {
                    parent_node.children.push(child);
                }
            }
            None => {
                if !parent_node.children.contains(&child) {
                    parent_node.children.push(child);
                }
            }
        }
        self.version = self.version.wrapping_add(1);
        true
    }

    /// Replace the child order/list of `id` wholesale (insertAdjacentHTML
    /// reordering backing). Parents of moved children stay `id` when
    /// already children; detached fresh nodes keep their parent.
    pub fn set_children_order(&mut self, id: NodeId, kids: Vec<NodeId>) -> bool {
        if self.node(id).is_err() {
            return false;
        }
        for &k in &kids {
            if let Ok(n) = self.node_mut(k) {
                n.parent = Some(id);
            }
        }
        if let Ok(n) = self.node_mut(id) {
            n.children = kids;
        }
        self.version = self.version.wrapping_add(1);
        true
    }

    /// Clear all children of `id` (innerHTML="" semantics for the
    /// child list; the node itself stays). Bumps version.
    pub fn clear_children(&mut self, id: NodeId) -> bool {
        if self.node(id).is_err() {
            return false;
        }
        let kids: Vec<NodeId> = self.children_of(id).to_vec();
        for kid in kids {
            if let Ok(k) = self.node_mut(kid) {
                k.parent = None;
            }
        }
        if let Ok(n) = self.node_mut(id) {
            n.children.clear();
        }
        self.version = self.version.wrapping_add(1);
        true
    }

    /// Deep-clone subtree `id` into fresh nodes appended under
    /// `new_parent` (cloneNode(deep=true) for elements; new text
    /// node for text). Listeners are not copied (JS handlers live
    /// outside the arena). Returns the new root id.
    pub fn clone_subtree_into(&mut self, id: NodeId, new_parent: NodeId) -> Option<NodeId> {
        let node = self.node(id).ok()?.clone();
        let new_id = match &node.data {
            NodeData::Text(txt) => self.append_text(new_parent, txt).ok()?,
            NodeData::Element(el) => self
                .append_element(new_parent, el.tag.clone(), el.attrs.clone())
                .ok()?,
            NodeData::Comment(c) => self
                .append_child(new_parent, NodeData::Comment(c.clone()))
                .ok()?,
            NodeData::Document | NodeData::Doctype(_) => return None,
        };
        for &child in &node.children {
            let _ = self.clone_subtree_into(child, new_id);
        }
        Some(new_id)
    }

    /// First element (depth-first, document order) with `tag`, if any.
    pub fn find_first_by_tag(&self, tag: &str) -> Option<NodeId> {
        fn walk(doc: &Document, id: NodeId, tag: &str) -> Option<NodeId> {
            let node = doc.node(id).ok()?;
            if doc.tag_name(id).eq_ignore_ascii_case(tag) {
                return Some(id);
            }
            node.children
                .iter()
                .find_map(|&child| walk(doc, child, tag))
        }
        walk(self, self.document_node(), tag)
    }

    /// Document title: text of the first `<title>` element, if present.
    pub fn title(&self) -> Option<String> {
        let id = self.find_first_by_tag("title")?;
        Some(self.text_content(id))
    }

    /// Register `handler` for events of `kind` on `node`.
    ///
    /// `capture = true` runs in the capture phase; `false` runs at target
    /// and (when the event bubbles) in the bubble phase.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidNode`] for a stale id.
    pub fn add_event_listener(
        &mut self,
        node: NodeId,
        kind: impl Into<String>,
        capture: bool,
        handler: Listener,
    ) -> Result<(), Error> {
        self.node(node)?;
        self.listeners[node as usize].push((kind.into(), capture, handler));
        Ok(())
    }

    /// Dispatch `event` at `target`: capture (root → parent), target,
    /// then bubble (parent → root) when `event.bubbles`. Listeners receive
    /// `&mut Event` and may call [`Event::prevent_default`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidNode`] for a stale target id.
    pub fn dispatch_event(&mut self, target: NodeId, event: &mut Event) -> Result<(), Error> {
        self.node(target)?;
        // Ancestor chain from the document down to just above the target.
        let mut chain: Vec<NodeId> = Vec::new();
        let mut cursor = self.node(target)?.parent;
        while let Some(id) = cursor {
            chain.push(id);
            cursor = self.node(id).map(|n| n.parent).unwrap_or(None);
        }
        chain.reverse();

        let kind = event.kind.clone();
        // Capture phase: document down to the target's parent.
        for &id in &chain {
            event.phase = EventPhase::Capture;
            self.invoke(id, &kind, true, event);
        }
        // Target phase: capture and bubble listeners on the target itself.
        event.phase = EventPhase::Target;
        self.invoke(target, &kind, true, event);
        self.invoke(target, &kind, false, event);
        // Bubble phase: parent back up to the document.
        if event.bubbles {
            for &id in chain.iter().rev() {
                event.phase = EventPhase::Bubble;
                self.invoke(id, &kind, false, event);
            }
        }
        Ok(())
    }

    fn invoke(&mut self, node: NodeId, kind: &str, capture: bool, event: &mut Event) {
        let Some(list) = self.listeners.get_mut(node as usize) else {
            return;
        };
        for (listener_kind, is_capture, handler) in list.iter_mut() {
            if listener_kind == kind && *is_capture == capture {
                handler(event);
            }
        }
    }

    /// Indented tree dump (tests / `--dump-dom`; DATA-MODEL §8).
    pub fn dump(&self) -> String {
        // Lane 29 (A2/FR-A2, X3/FR-X2 lossless): stream every node
        // straight into `out` (pre-sized below) instead of one
        // `format!` String per node/attribute plus a `"  ".repeat`
        // indent allocation per node. Output is byte-identical:
        // depth = 2 spaces, doctype/element/attr/text/comment
        // shapes and `{:?}` text rendering unchanged.
        let mut out = String::with_capacity(self.arena.len().saturating_mul(24).max(64));
        self.dump_node(self.document_node(), 0, &mut out);
        out
    }

    fn dump_node(&self, id: NodeId, depth: usize, out: &mut String) {
        let Ok(node) = self.node(id) else {
            return;
        };
        for _ in 0..depth {
            out.push_str("  ");
        }
        match &node.data {
            NodeData::Document => out.push_str("#document\n"),
            NodeData::Doctype(name) => {
                out.push_str("<!doctype ");
                out.push_str(name);
                out.push_str(">\n");
            }
            NodeData::Element(el) => {
                out.push('<');
                out.push_str(&el.tag);
                for (name, value) in &el.attrs {
                    out.push(' ');
                    out.push_str(name);
                    out.push_str("=\"");
                    out.push_str(value);
                    out.push('"');
                }
                out.push_str(">\n");
            }
            NodeData::Text(text) => {
                // `{:?}` on the text is the legacy dump rendering;
                // write it streaming via a formatter-free path is
                // not available for `str`, so keep the debug escape
                // but append it without an indent temp String.
                use std::fmt::Write as _;
                let _ = writeln!(out, "{text:?}");
            }
            NodeData::Comment(text) => {
                out.push_str("<!--");
                out.push_str(text);
                out.push_str("-->\n");
            }
        }
        // Borrowed iteration (lane 15 perf): cloning `children`
        // allocated a Vec<NodeId> per node per dump for no reason —
        // `dump_node` takes `&self` and never mutates the arena.
        for &child in &node.children {
            self.dump_node(child, depth + 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn sample() -> (Document, NodeId, NodeId, NodeId) {
        let mut doc = Document::new();
        let html = doc.append_element(0, "html", vec![]).expect("append html");
        let head = doc.append_element(html, "head", vec![]).expect("head");
        let title_el = doc.append_element(head, "title", vec![]).expect("title");
        doc.append_text(title_el, "Hi").expect("text");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        (doc, html, head, body)
    }

    #[test]
    fn builds_tree_and_reads_title() {
        let (doc, html, head, body) = sample();
        assert_eq!(doc.tag_name(html), "html");
        assert_eq!(doc.tag_name(head), "head");
        assert_eq!(doc.tag_name(body), "body");
        assert_eq!(doc.title().as_deref(), Some("Hi"));
        assert_eq!(doc.node_count(), 6);
        assert!(doc.version() > 0);
    }

    #[test]
    fn attrs_and_text_content() {
        let mut doc = Document::new();
        let div = doc
            .append_element(
                0,
                "div",
                vec![("id".into(), "main".into()), ("hidden".into(), "".into())],
            )
            .expect("div");
        let p = doc.append_element(div, "p", vec![]).expect("p");
        doc.append_text(p, "Hello ").expect("text");
        doc.append_text(p, "world").expect("merge text");
        assert_eq!(doc.get_attr(div, "ID"), Some("main"));
        assert_eq!(doc.get_attr(div, "missing"), None);
        assert_eq!(doc.text_content(div), "Hello world");
        // Merged text stays one node.
        assert_eq!(doc.node(p).expect("p").children.len(), 1);
    }

    #[test]
    fn invalid_ids_error_not_panic() {
        let mut doc = Document::new();
        assert!(matches!(doc.node(99), Err(Error::InvalidNode(99))));
        assert!(matches!(
            doc.append_child(99, NodeData::Text("x".into())),
            Err(Error::InvalidNode(99))
        ));
        assert_eq!(doc.text_content(99), "");
        assert_eq!(doc.title(), None);
    }

    #[test]
    fn dispatch_capture_target_bubble_and_prevent_default() {
        let (mut doc, html, _head, body) = sample();
        // Listeners are Send (HeadlessWebView: Send), so the log must be
        // Arc<Mutex>, not Rc<RefCell>.
        let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&log);
        doc.add_event_listener(
            html,
            "click",
            true,
            Box::new(move |ev: &mut Event| {
                sink.lock()
                    .expect("lock")
                    .push(format!("capture:{:?}", ev.phase));
            }),
        )
        .expect("listener");
        let sink = Arc::clone(&log);
        doc.add_event_listener(
            body,
            "click",
            false,
            Box::new(move |ev: &mut Event| {
                sink.lock()
                    .expect("lock")
                    .push(format!("target:{:?}", ev.phase));
                ev.prevent_default();
            }),
        )
        .expect("listener");
        let sink = Arc::clone(&log);
        doc.add_event_listener(
            html,
            "click",
            false,
            Box::new(move |ev: &mut Event| {
                sink.lock()
                    .expect("lock")
                    .push(format!("bubble:{:?}", ev.phase));
            }),
        )
        .expect("listener");

        let mut ev = Event::new("click", true);
        doc.dispatch_event(body, &mut ev).expect("dispatch");
        assert_eq!(
            *log.lock().expect("lock"),
            vec![
                "capture:Capture".to_string(),
                "target:Target".to_string(),
                "bubble:Bubble".to_string()
            ]
        );
        assert!(ev.default_prevented);
    }

    #[test]
    fn dump_renders_tree() {
        let (doc, _, _, _) = sample();
        let dump = doc.dump();
        assert!(dump.contains("#document"));
        assert!(dump.contains("<html>"));
        assert!(dump.contains("<title>"));
        assert!(dump.contains("\"Hi\""));
    }

    #[test]
    fn lane29_dump_and_clone_without_listeners_lossless() {
        // Lane 29 (A2/FR-A2, X3/FR-X2): streamed dump is
        // byte-identical to the legacy per-node format! shapes,
        // and the pre-sized clone carries payloads/version with
        // empty listeners (no listeners carried, counts match).
        let mut doc = Document::new();
        let doctype = doc
            .append_child(0, NodeData::Doctype("html".into()))
            .expect("doctype");
        let _ = doctype;
        let div = doc
            .append_element(
                0,
                "div",
                vec![("id".into(), "main".into()), ("hidden".into(), "".into())],
            )
            .expect("div");
        let p = doc.append_element(div, "p", vec![]).expect("p");
        doc.append_text(p, "a \"quoted\" \\ text").expect("text");
        let comment = doc
            .append_child(div, NodeData::Comment("note".into()))
            .expect("comment");
        let _ = comment;
        doc.add_event_listener(
            div,
            "click",
            false,
            Box::new(|ev: &mut Event| ev.prevent_default()),
        )
        .expect("listener");

        // Byte-exact legacy dump (indent = 2*depth spaces).
        let expected = concat!(
            "#document\n",
            "  <!doctype html>\n",
            "  <div id=\"main\" hidden=\"\">\n",
            "    <p>\n",
            "      \"a \\\"quoted\\\" \\\\ text\"\n",
            "    <!--note-->\n",
        );
        assert_eq!(doc.dump(), expected);

        let mut cloned = doc.clone_without_listeners();
        assert_eq!(cloned.node_count(), doc.node_count());
        assert_eq!(cloned.version(), doc.version());
        assert_eq!(cloned.dump(), expected);
        assert_eq!(cloned.text_content(div), doc.text_content(div));
        assert_eq!(cloned.get_attr(div, "ID"), Some("main"));
        // Listeners are not carried: dispatching on the clone hits
        // no handler, so default is not prevented there.
        let mut ev = Event::new("click", true);
        cloned.dispatch_event(div, &mut ev).expect("dispatch");
        assert!(!ev.default_prevented);
    }

    #[test]
    fn lane38_text_content_exact_and_streaming_lossless() {
        // Lane 38 (A2/FR-A2, X3/FR-X2): exact-sized text_content and
        // the streaming append_text_content are byte-identical to
        // the legacy String::new()+grow collection, including the
        // counted length, multi-byte text, empty/stale ids, and
        // text-free (comment/element-only) subtrees.
        let mut doc = Document::new();
        let div = doc.append_element(0, "div", vec![]).expect("div");
        let p = doc.append_element(div, "p", vec![]).expect("p");
        doc.append_text(p, "Hello, ").expect("text1");
        let span = doc.append_element(div, "span", vec![]).expect("span");
        doc.append_text(span, "wörld 🦀").expect("text2");
        doc.append_child(div, NodeData::Comment("excluded".into()))
            .expect("comment");
        let empty_el = doc.append_element(div, "br", vec![]).expect("empty");

        let expected = "Hello, wörld 🦀";
        assert_eq!(doc.text_content(div), expected);
        assert_eq!(doc.text_content_len(div), expected.len());
        assert_eq!(doc.text_content_len(99), 0);
        assert_eq!(doc.text_content(99), "");
        assert_eq!(doc.text_content(empty_el), "");
        assert_eq!(doc.text_content_len(empty_el), 0);

        // Streaming form: appends in place, returns bytes appended,
        // and is byte-identical to text_content.
        let mut buf = String::from("[");
        let n = doc.append_text_content(div, &mut buf);
        assert_eq!(n, expected.len());
        buf.push(']');
        assert_eq!(buf, format!("[{expected}]"));
        assert_eq!(doc.append_text_content(empty_el, &mut buf), 0);
        assert_eq!(doc.append_text_content(99, &mut buf), 0);
        assert_eq!(buf, format!("[{expected}]"));
        // Title still resolves through the exact-size path.
        let mut doc2 = Document::new();
        let head = doc2.append_element(0, "head", vec![]).expect("head");
        let title = doc2.append_element(head, "title", vec![]).expect("title");
        doc2.append_text(title, "Exact").expect("title text");
        assert_eq!(doc2.title().as_deref(), Some("Exact"));
    }

    #[test]
    fn set_text_content_updates_text_and_comment_in_place() {
        let mut doc = Document::new();
        let div = doc.append_element(0, "div", vec![]).expect("div");
        let t = doc.append_text(div, "before").expect("text");
        let c = doc
            .append_child(div, NodeData::Comment("c0".into()))
            .expect("comment");

        assert_eq!(doc.node_data_text(div), None);
        assert_eq!(doc.node_data_text(t), Some("before"));
        assert_eq!(doc.node_data_text(c), Some("c0"));

        let v0 = doc.version();
        assert!(doc.set_text_content(t, "after"));
        assert!(doc.set_text_content(c, "c1"));
        assert_eq!(doc.version(), v0 + 2);
        assert_eq!(doc.node_data_text(t), Some("after"));
        assert_eq!(doc.node_data_text(c), Some("c1"));
        assert!(doc.children_of(t).is_empty());
        assert!(doc.children_of(c).is_empty());
        assert_eq!(doc.text_content(div), "after");
        assert!(!doc.set_text_content(999, "nope"));
    }
}
