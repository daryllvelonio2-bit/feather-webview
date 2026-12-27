//! `feather-html` — WHATWG HTML tokenizer + tree builder (COMPONENTS.md §feather-html).
//!
//! Governing specs: WHATWG HTML §13.2 (tokenization/tree construction),
//! `docs/02-technical/STANDARDS.md`. Error recovery never panics: every
//! deviation follows the spec's "anything else" clauses and parsing
//! continues (fuzz target enforces no-panic/no-OOM).
//!
//! Coverage (A1/P0): data / tag-open / tag-name / attribute states,
//! comment + doctype states, character references (named core set +
//! decimal/hex numeric), rawtext (`script`, `style`) and RCDATA
//! (`title`, `textarea`) content models, and the insertion-mode subset
//! `initial → before-html → before-head → in-head → after-head → in-body`
//! with implicit `html`/`head`/`body` creation and void elements.
//! Basic tables are in scope; full foster parenting lands at P3.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use feather_dom::{Document, NodeData, NodeId};

/// Errors returned by the HTML parser (never panics on hostile input).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Input bytes could not be decoded with the negotiated encoding.
    #[error("encoding error: {0}")]
    Encoding(String),
    /// DOM mutation failed while building the tree.
    #[error("dom error: {0}")]
    Dom(#[from] feather_dom::Error),
}

/// Statistics gathered while parsing one document.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ParseStats {
    /// Total input bytes consumed.
    pub bytes: usize,
    /// Element nodes created.
    pub elements: usize,
    /// Text nodes created (adjacent runs merge in the DOM).
    pub text_nodes: usize,
}

/// WHATWG void elements: never pushed on the open-elements stack.
const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

fn is_void(tag: &str) -> bool {
    VOID_ELEMENTS.contains(&tag)
}

/// Elements whose content is raw text (no tags, no entities) until the
/// matching end tag.
fn is_rawtext(tag: &str) -> bool {
    matches!(tag, "script" | "style")
}

/// Elements whose content is RCDATA (no tags, entities decoded) until the
/// matching end tag.
fn is_rcdata(tag: &str) -> bool {
    matches!(tag, "title" | "textarea")
}

/// Head elements that belong in `<head>` in the `in-head` insertion mode.
fn is_head_element(tag: &str) -> bool {
    matches!(
        tag,
        "base" | "link" | "meta" | "title" | "style" | "script" | "noscript" | "template"
    )
}

/// Core named character references (WHATWG §13.2.4.1 subset used by the
/// common corpus; unknown names stay literal per "anything else").
fn named_reference(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{00A0}',
        "copy" => '\u{00A9}',
        "reg" => '\u{00AE}',
        "trade" => '\u{2122}',
        "hellip" => '\u{2026}',
        "mdash" => '\u{2014}',
        "ndash" => '\u{2013}',
        "laquo" => '\u{00AB}',
        "raquo" => '\u{00BB}',
        "times" => '\u{00D7}',
        "divide" => '\u{00F7}',
        "plusmn" => '\u{00B1}',
        "deg" => '\u{00B0}',
        "micro" => '\u{00B5}',
        "para" => '\u{00B6}',
        "sect" => '\u{00A7}',
        "middot" => '\u{00B7}',
        "bull" => '\u{2022}',
        "euro" => '\u{20AC}',
        "pound" => '\u{00A3}',
        "yen" => '\u{00A5}',
        "cent" => '\u{00A2}',
        "curren" => '\u{00A4}',
        "brvbar" => '\u{00A6}',
        "uml" => '\u{00A8}',
        "ordf" => '\u{00AA}',
        "ordm" => '\u{00BA}',
        "iexcl" => '\u{00A1}',
        "iquest" => '\u{00BF}',
        "szlig" => '\u{00DF}',
        "agrave" => '\u{00E0}',
        "aacute" => '\u{00E1}',
        "acirc" => '\u{00E2}',
        "atilde" => '\u{00E3}',
        "auml" => '\u{00E4}',
        "aring" => '\u{00E5}',
        "aelig" => '\u{00E6}',
        "ccedil" => '\u{00E7}',
        "egrave" => '\u{00E8}',
        "eacute" => '\u{00E9}',
        "ecirc" => '\u{00EA}',
        "euml" => '\u{00EB}',
        "igrave" => '\u{00EC}',
        "iacute" => '\u{00ED}',
        "icirc" => '\u{00EE}',
        "iuml" => '\u{00EF}',
        "ntilde" => '\u{00F1}',
        "ograve" => '\u{00F2}',
        "oacute" => '\u{00F3}',
        "ocirc" => '\u{00F4}',
        "otilde" => '\u{00F5}',
        "ouml" => '\u{00F6}',
        "oslash" => '\u{00F8}',
        "ugrave" => '\u{00F9}',
        "uacute" => '\u{00FA}',
        "ucirc" => '\u{00FB}',
        "uuml" => '\u{00FC}',
        "yacute" => '\u{00FD}',
        "yuml" => '\u{00FF}',
        "Agrave" => '\u{00C0}',
        "Aacute" => '\u{00C1}',
        "Acirc" => '\u{00C2}',
        "Atilde" => '\u{00C3}',
        "Auml" => '\u{00C4}',
        "Aring" => '\u{00C5}',
        "AElig" => '\u{00C6}',
        "Ccedil" => '\u{00C7}',
        "Egrave" => '\u{00C8}',
        "Eacute" => '\u{00C9}',
        "Ecirc" => '\u{00CA}',
        "Euml" => '\u{00CB}',
        "Igrave" => '\u{00CC}',
        "Iacute" => '\u{00CD}',
        "Icirc" => '\u{00CE}',
        "Iuml" => '\u{00CF}',
        "Ntilde" => '\u{00D1}',
        "Ograve" => '\u{00D2}',
        "Oacute" => '\u{00D3}',
        "Ocirc" => '\u{00D4}',
        "Otilde" => '\u{00D5}',
        "Ouml" => '\u{00D6}',
        "Oslash" => '\u{00D8}',
        "Ugrave" => '\u{00D9}',
        "Uacute" => '\u{00DA}',
        "Ucirc" => '\u{00DB}',
        "Uuml" => '\u{00DC}',
        "Yacute" => '\u{00DD}',
        "alpha" => '\u{03B1}',
        "beta" => '\u{03B2}',
        "gamma" => '\u{03B3}',
        "delta" => '\u{03B4}',
        "epsilon" => '\u{03B5}',
        "pi" => '\u{03C0}',
        "sigma" => '\u{03C3}',
        "omega" => '\u{03C9}',
        "Alpha" => '\u{0391}',
        "Beta" => '\u{0392}',
        "Gamma" => '\u{0393}',
        "Delta" => '\u{0394}',
        "Pi" => '\u{03A0}',
        "Sigma" => '\u{03A3}',
        "Omega" => '\u{03A9}',
        "larr" => '\u{2190}',
        "uarr" => '\u{2191}',
        "rarr" => '\u{2192}',
        "darr" => '\u{2193}',
        "harr" => '\u{2194}',
        _ => return None,
    })
}

/// Decode a character reference starting at `input[start] == '&'`
/// (`start` is a byte index into `input`).
///
/// Returns `(decoded, consumed_bytes)` where `consumed_bytes` counts
/// input bytes including `&` and the trailing `;` when present. On
/// '"anything else"' (no valid reference) returns `(None, 0)` so the
/// caller emits `&` literally. Numeric references map
/// NUL/out-of-range/surrogates to U+FFFD per spec; missing semicolons
/// still decode for numeric refs.
/// Lane 31: returns the decoded `char` directly (no per-reference
/// `String` allocation) and folds numeric digits into the value in
/// one pass (no digit `String` collect + re-parse). Overflow folds
/// above `char::MAX`, never wraps: long hostile digit runs still map
/// to U+FFFD, exactly as the old `u32::from_str_radix(..).ok()` did.
/// Lane 43: operates on the borrowed input bytes (no `Vec<char>`
/// staging); every byte it inspects is ASCII, so byte-exactness
/// against the old char-wise scan is preserved.
fn decode_reference(input: &str, start: usize) -> (Option<char>, usize) {
    debug_assert_eq!(input.as_bytes().get(start), Some(&b'&'));
    let bytes = input.as_bytes();
    let mut i = start + 1;
    if i >= bytes.len() {
        return (None, 0);
    }
    if bytes[i] == b'#' {
        // Numeric reference: &#123; or &#x1F600;
        i += 1;
        let hex = i < bytes.len() && (bytes[i] == b'x' || bytes[i] == b'X');
        if hex {
            i += 1;
        }
        let digits_start = i;
        let radix: u64 = if hex { 16 } else { 10 };
        let mut value: u64 = 0;
        while i < bytes.len()
            && if hex {
                bytes[i].is_ascii_hexdigit()
            } else {
                bytes[i].is_ascii_digit()
            }
        {
            // Saturate once past char::MAX: the run still advances
            // (so `consumed` matches), but the value can never wrap
            // back into a valid codepoint.
            if value <= u64::from(char::MAX) {
                let digit = (bytes[i] as char).to_digit(radix as u32).unwrap_or(0);
                value = value * radix + u64::from(digit);
            }
            i += 1;
        }
        if i == digits_start {
            return (None, 0);
        }
        let consumed = if i < bytes.len() && bytes[i] == b';' {
            i + 1 - start
        } else {
            i - start
        };
        let ch = u32::try_from(value)
            .ok()
            .and_then(char::from_u32)
            .filter(|c| *c != '\0')
            .unwrap_or('\u{FFFD}');
        return (Some(ch), consumed);
    }
    // Named reference: longest alphanumeric run (spec caps the table
    // lookup at the longest known name; we accept the run then require
    // the terminating ';' — common corpus form).
    let name_start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
        i += 1;
    }
    if i == name_start {
        return (None, 0);
    }
    if i < bytes.len() && bytes[i] == b';' {
        // Probe `named_reference` on the borrowed name slice (ASCII
        // alphanumerics only, so the slice is a valid `&str` name).
        // Names longer than the table's longest entry ("epsilon", 7)
        // cannot match and fall through to None unchanged.
        const MAX_NAME: usize = 7;
        if i - name_start <= MAX_NAME {
            if let Some(ch) = named_reference(&input[name_start..i]) {
                return (Some(ch), i + 1 - start);
            }
        }
    }
    (None, 0)
}

/// One tokenizer output unit fed to the tree builder.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    /// Character data run (entities already decoded unless raw).
    Text(String),
    /// Start tag: `(lowercased tag, attrs in source order, self_closing)`.
    StartTag(String, Vec<(String, String)>, bool),
    /// End tag (lowercased name).
    EndTag(String),
    /// Comment data (between `<!--` and `-->`).
    Comment(String),
    /// Doctype name (lowercased, possibly empty).
    Doctype(String),
    /// End of input.
    Eof,
}

/// WHATWG tokenizer over the borrowed input `&str` (content is UTF-8
/// text; byte input is decoded lossily by [`Parser::parse_bytes`]).
/// `pos` is a byte index kept on a char boundary at all times. Lane
/// 43: no `Vec<char>` staging copy of the whole document (was
/// 4 bytes/char + a collect pass per parse); `peek`/`bump` decode one
/// char from the remaining slice. Never panics: every advance is by
/// the peeked char's `len_utf8`, unterminated constructs end at EOF.
struct Tokenizer<'a> {
    input: &'a str,
    pos: usize,
}

impl<'a> Tokenizer<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    fn peek(&self) -> Option<char> {
        self.input[self.pos..].chars().next()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        // `offset` counts chars (legacy contract), not bytes.
        self.input[self.pos..].chars().nth(offset)
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn starts_with(&self, needle: &str) -> bool {
        self.input[self.pos..].starts_with(needle)
    }

    fn starts_with_ci(&self, needle: &str) -> bool {
        // `needle` is ASCII (`doctype`); `eq_ignore_ascii_case` on the
        // borrowed prefix preserves the previous char-wise semantics
        // exactly (a non-ASCII char never equals an ASCII byte under it).
        let rest = &self.input.as_bytes()[self.pos..];
        if rest.len() < needle.len() {
            return false;
        }
        rest[..needle.len()]
            .iter()
            .zip(needle.bytes())
            .all(|(a, b)| a.eq_ignore_ascii_case(&b))
    }

    /// Next token. Rawtext/RCDATA content is driven by the tree builder
    /// (it knows the matching end tag), not through here.
    fn next_token(&mut self) -> Token {
        match self.peek() {
            None => Token::Eof,
            Some('<') => self.tag_open(),
            Some(_) => self.data_text(),
        }
    }

    /// Data state: consume until `<` or EOF, decoding character refs.
    fn data_text(&mut self) -> Token {
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            match ch {
                '<' => break,
                '&' => {
                    let (decoded, consumed) = decode_reference(self.input, self.pos);
                    match decoded {
                        Some(text) => {
                            out.push(text);
                            self.pos += consumed;
                        }
                        None => {
                            out.push('&');
                            self.pos += 1;
                        }
                    }
                }
                _ => {
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
        Token::Text(out)
    }

    /// Tag-open state after consuming `<`.
    fn tag_open(&mut self) -> Token {
        debug_assert_eq!(self.peek(), Some('<'));
        self.pos += 1; // consume '<'
        match self.peek() {
            None => Token::Text("<".into()),
            Some('!') => {
                self.pos += 1;
                if self.starts_with("--") {
                    self.pos += 2;
                    self.comment()
                } else if self.starts_with_ci("doctype") {
                    self.pos += "doctype".len();
                    self.doctype()
                } else {
                    // Bogus comment (e.g. `<!x>`): consume to `>`.
                    Token::Comment(self.bogus_comment())
                }
            }
            Some('/') => {
                self.pos += 1;
                match self.peek() {
                    // `</>` is dropped entirely per spec (anything else).
                    Some('>') => {
                        self.pos += 1;
                        self.next_token()
                    }
                    Some(_) => self.end_tag(),
                    None => Token::Text("</".into()),
                }
            }
            Some('?') => {
                // `<?...>` is a bogus comment in HTML.
                Token::Comment(self.bogus_comment_from("?"))
            }
            Some(ch) if ch.is_ascii_alphabetic() => self.start_tag(),
            Some(_) => {
                // '<' followed by anything else is literal text.
                Token::Text("<".into())
            }
        }
    }

    /// Comment state after `<!--`: consume until `-->` (or EOF).
    fn comment(&mut self) -> Token {
        let mut out = String::new();
        loop {
            // Bulk-consume up to the next `--` (the only terminator
            // start), then check terminators once per candidate
            // instead of probing `starts_with` at every char. Output
            // is byte-identical to the previous per-char loop.
            while let Some(ch) = self.peek() {
                if ch == '-' && self.peek_at(1) == Some('-') {
                    break;
                }
                out.push(ch);
                self.pos += ch.len_utf8();
            }
            if self.peek().is_none() {
                return Token::Comment(out);
            }
            if self.starts_with("-->") {
                self.pos += 3;
                return Token::Comment(out);
            }
            if self.starts_with("--!>") {
                self.pos += 4;
                return Token::Comment(out);
            }
            // `--` not followed by `>`/`!>` is comment data: emit the
            // first dash and rescan from the second (a run like
            // `---!>` must still terminate with only the leading
            // dashes before the final `--!>` in the output).
            out.push('-');
            self.pos += 1;
        }
    }

    /// Bogus comment: consume until `>` (or EOF), returning the data.
    fn bogus_comment(&mut self) -> String {
        let mut out = String::new();
        while let Some(ch) = self.bump() {
            if ch == '>' {
                break;
            }
            out.push(ch);
        }
        out
    }

    fn bogus_comment_from(&mut self, prefix: &str) -> String {
        let mut out = prefix.to_owned();
        out.push_str(&self.bogus_comment());
        out
    }

    /// Doctype state after `<!doctype`: skip to the name, read it
    /// (lowercased), then skip the rest of the declaration.
    fn doctype(&mut self) -> Token {
        while let Some(c) = self.peek().filter(|c| c.is_whitespace()) {
            self.pos += c.len_utf8();
        }
        let mut name = String::new();
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || ch == '>' {
                break;
            }
            name.push(ch.to_ascii_lowercase());
            self.pos += ch.len_utf8();
        }
        while let Some(ch) = self.bump() {
            if ch == '>' {
                break;
            }
        }
        Token::Doctype(name)
    }

    /// Start-tag state: name, then attributes until `>` or EOF.
    fn start_tag(&mut self) -> Token {
        let mut name = String::new();
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || ch == '/' || ch == '>' {
                break;
            }
            name.push(ch.to_ascii_lowercase());
            self.pos += ch.len_utf8();
        }
        let mut attrs: Vec<(String, String)> = Vec::new();
        let mut self_closing = false;
        loop {
            // Before-attribute-name: skip whitespace.
            while let Some(c) = self.peek().filter(|c| c.is_whitespace()) {
                self.pos += c.len_utf8();
            }
            match self.peek() {
                None => break,
                Some('>') => {
                    self.pos += 1;
                    break;
                }
                Some('/') => {
                    self.pos += 1;
                    if self.peek() == Some('>') {
                        self.pos += 1;
                        self_closing = true;
                        break;
                    }
                    // Stray solidus: ignore and keep scanning attributes.
                }
                Some(_) => {
                    let (attr_name, attr_value) = self.attribute();
                    // Duplicate attribute names: first occurrence wins.
                    if !attrs.iter().any(|(n, _)| *n == attr_name) {
                        attrs.push((attr_name, attr_value));
                    }
                }
            }
        }
        Token::StartTag(name, attrs, self_closing)
    }

    /// One attribute: name (lowercased) up to `=`, whitespace, `/`, `>`,
    /// then an optional value (double-quoted, single-quoted, unquoted).
    fn attribute(&mut self) -> (String, String) {
        let mut name = String::new();
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || ch == '=' || ch == '/' || ch == '>' {
                break;
            }
            name.push(ch.to_ascii_lowercase());
            self.pos += ch.len_utf8();
        }
        // After attribute name: skip whitespace; value only after `=`.
        while let Some(c) = self.peek().filter(|c| c.is_whitespace()) {
            self.pos += c.len_utf8();
        }
        let mut value = String::new();
        if self.peek() == Some('=') {
            self.pos += 1;
            while let Some(c) = self.peek().filter(|c| c.is_whitespace()) {
                self.pos += c.len_utf8();
            }
            value = self.attribute_value();
        }
        (name, value)
    }

    fn attribute_value(&mut self) -> String {
        match self.peek() {
            Some('"') => {
                self.pos += 1;
                self.quoted_value('"')
            }
            Some('\'') => {
                self.pos += 1;
                self.quoted_value('\'')
            }
            _ => {
                // Unquoted: until whitespace or `>`; decode references.
                let mut out = String::new();
                while let Some(ch) = self.peek() {
                    if ch.is_whitespace() || ch == '>' {
                        break;
                    }
                    if ch == '&' {
                        let (decoded, consumed) = decode_reference(self.input, self.pos);
                        match decoded {
                            Some(text) => {
                                out.push(text);
                                self.pos += consumed;
                                continue;
                            }
                            None => {
                                out.push('&');
                                self.pos += 1;
                                continue;
                            }
                        }
                    }
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
                out
            }
        }
    }

    fn quoted_value(&mut self, quote: char) -> String {
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            if ch == quote {
                self.pos += 1;
                break;
            }
            if ch == '&' {
                let (decoded, consumed) = decode_reference(self.input, self.pos);
                match decoded {
                    Some(text) => {
                        out.push(text);
                        self.pos += consumed;
                        continue;
                    }
                    None => {
                        out.push('&');
                        self.pos += 1;
                        continue;
                    }
                }
            }
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        out
    }

    /// End-tag state after `</name`: read the name, skip to `>`.
    fn end_tag(&mut self) -> Token {
        let mut name = String::new();
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || ch == '/' || ch == '>' {
                break;
            }
            name.push(ch.to_ascii_lowercase());
            self.pos += ch.len_utf8();
        }
        while let Some(ch) = self.bump() {
            if ch == '>' {
                break;
            }
        }
        Token::EndTag(name)
    }
}

/// Insertion modes (WHATWG tree construction, P0 subset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Initial,
    BeforeHtml,
    BeforeHead,
    InHead,
    AfterHead,
    InBody,
}

/// The HTML parser: tokenizer + tree builder emitting DOM mutations.
///
/// ```no_run
/// use feather_dom::Document;
/// use feather_html::Parser;
///
/// let mut doc = Document::new();
/// Parser::new().parse("<title>Hi</title><p>x</p>", &mut doc).expect("parse");
/// assert_eq!(doc.title().as_deref(), Some("Hi"));
/// ```
#[derive(Debug, Default, Clone, Copy)]
pub struct Parser;

impl Parser {
    /// Create a parser (stateless; reuse freely).
    pub fn new() -> Self {
        Self
    }

    /// Parse `input` into `doc` (which must be a fresh [`Document`]).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Dom`] if a DOM mutation fails (stale ids cannot
    /// occur for a fresh document). Malformed HTML never errors: it
    /// recovers per WHATWG and continues.
    pub fn parse(&self, input: &str, doc: &mut Document) -> Result<ParseStats, Error> {
        let mut builder = TreeBuilder::new(doc);
        let mut tokenizer = Tokenizer::new(input);
        builder.run(&mut tokenizer)?;
        Ok(builder.stats(input.len()))
    }

    /// Parse raw `bytes` (UTF-8; invalid sequences decode lossily to
    /// U+FFFD per WHATWG Encoding, never an error for A1 scope).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Dom`] on DOM mutation failure (see [`Parser::parse`]).
    pub fn parse_bytes(&self, bytes: &[u8], doc: &mut Document) -> Result<ParseStats, Error> {
        let text = String::from_utf8_lossy(bytes);
        self.parse(&text, doc)
    }
}

/// Tree builder: consumes tokens, maintains the open-elements stack and
/// the current insertion mode, and mutates the [`Document`].
struct TreeBuilder<'a> {
    doc: &'a mut Document,
    mode: Mode,
    /// Open elements stack (top = current node). The document node is
    /// never on the stack; `html` is always the bottom once created.
    stack: Vec<NodeId>,
    html_el: Option<NodeId>,
    head_el: Option<NodeId>,
    body_el: Option<NodeId>,
    /// Rawtext/RCDATA element currently open, awaiting its content tokens.
    raw_open: Option<String>,
    elements: usize,
    text_nodes: usize,
}

impl<'a> TreeBuilder<'a> {
    fn new(doc: &'a mut Document) -> Self {
        Self {
            doc,
            mode: Mode::Initial,
            stack: Vec::new(),
            html_el: None,
            head_el: None,
            body_el: None,
            raw_open: None,
            elements: 0,
            text_nodes: 0,
        }
    }

    fn stats(&self, bytes: usize) -> ParseStats {
        ParseStats {
            bytes,
            elements: self.elements,
            text_nodes: self.text_nodes,
        }
    }

    fn current(&self) -> NodeId {
        self.stack.last().copied().unwrap_or(0)
    }

    fn run(&mut self, tokenizer: &mut Tokenizer<'_>) -> Result<(), Error> {
        loop {
            // Rawtext/RCDATA: the tree builder drives these tokens
            // directly because only it knows the matching end tag.
            if let Some(tag) = self.raw_open.clone() {
                let text = self.consume_raw(tokenizer, &tag);
                if !text.is_empty() {
                    self.text_nodes += 1;
                    let parent = self.current();
                    self.doc.append_text(parent, &text)?;
                }
                // Pop the raw element (consume_raw ate its end tag too).
                if self
                    .stack
                    .last()
                    .map(|&id| self.doc.tag_name(id) == tag.as_str())
                    .unwrap_or(false)
                {
                    self.stack.pop();
                }
                self.raw_open = None;
                continue;
            }
            match tokenizer.next_token() {
                Token::Eof => break,
                Token::Text(text) => self.text_token(text)?,
                Token::StartTag(tag, attrs, self_closing) => {
                    self.start_tag(tag, attrs, self_closing)?;
                }
                Token::EndTag(tag) => self.end_tag(&tag)?,
                Token::Comment(data) => {
                    let parent = self.current();
                    self.doc.append_child(parent, NodeData::Comment(data))?;
                }
                Token::Doctype(name) => {
                    if self.mode == Mode::Initial {
                        let parent = self.doc.document_node();
                        self.doc.append_child(parent, NodeData::Doctype(name))?;
                        self.mode = Mode::BeforeHtml;
                    }
                }
            }
        }
        // EOF always yields a full skeleton (spec stop-parsing): imply
        // html/head/body even for empty or doctype-only inputs.
        self.ensure_body()?;
        Ok(())
    }

    /// Consume rawtext/RCDATA content for `tag` until its end tag.
    /// RCDATA decodes references; rawtext does not. The matching end
    /// tag (any attributes skipped) is consumed; EOF ends silently.
    fn consume_raw(&mut self, tokenizer: &mut Tokenizer<'_>, tag: &str) -> String {
        let rcdata = is_rcdata(tag);
        let mut out = String::new();
        loop {
            match tokenizer.peek() {
                None => break,
                Some('<') => {
                    if tokenizer.peek_at(1) == Some('/') && self.matches_raw_end(tokenizer, tag) {
                        // Consume the end tag (through `>`).
                        while let Some(ch) = tokenizer.bump() {
                            if ch == '>' {
                                break;
                            }
                        }
                        break;
                    }
                    out.push('<');
                    tokenizer.pos += 1;
                }
                Some('&') if rcdata => {
                    let (decoded, consumed) = decode_reference(tokenizer.input, tokenizer.pos);
                    match decoded {
                        Some(text) => {
                            out.push(text);
                            tokenizer.pos += consumed;
                        }
                        None => {
                            out.push('&');
                            tokenizer.pos += 1;
                        }
                    }
                }
                Some(ch) => {
                    out.push(ch);
                    tokenizer.pos += ch.len_utf8();
                }
            }
        }
        out
    }

    fn matches_raw_end(&self, tokenizer: &Tokenizer<'_>, tag: &str) -> bool {
        // At `</`: the name must match `tag` case-insensitively and be
        // followed by whitespace, '/', '>', or EOF. `tag` is ASCII, so
        // compare byte-wise against the borrowed input.
        let rest = &tokenizer.input.as_bytes()[tokenizer.pos + 2..];
        if rest.len() < tag.len() {
            return false;
        }
        if !rest[..tag.len()].eq_ignore_ascii_case(tag.as_bytes()) {
            return false;
        }
        match rest.get(tag.len()) {
            None => true,
            Some(&b) => {
                let ch = b as char;
                ch.is_whitespace() || ch == '/' || ch == '>'
            }
        }
    }

    fn ensure_html(&mut self) -> Result<NodeId, Error> {
        if let Some(html) = self.html_el {
            return Ok(html);
        }
        let doc_node = self.doc.document_node();
        let html = self.doc.append_element(doc_node, "html", vec![])?;
        self.elements += 1;
        self.html_el = Some(html);
        self.stack.push(html);
        if self.mode == Mode::Initial || self.mode == Mode::BeforeHtml {
            self.mode = Mode::BeforeHead;
        }
        Ok(html)
    }

    fn ensure_head(&mut self) -> Result<NodeId, Error> {
        let html = self.ensure_html()?;
        if let Some(head) = self.head_el {
            return Ok(head);
        }
        let head = self.doc.append_element(html, "head", vec![])?;
        self.elements += 1;
        self.head_el = Some(head);
        if self.mode == Mode::BeforeHead || self.mode == Mode::Initial {
            self.mode = Mode::InHead;
        }
        Ok(head)
    }

    fn ensure_body(&mut self) -> Result<NodeId, Error> {
        let html = self.ensure_html()?;
        let head = self.ensure_head()?;
        if let Some(body) = self.body_el {
            return Ok(body);
        }
        // Pop head (and anything above it) before opening body.
        while let Some(&top) = self.stack.last() {
            if top == head || top == html {
                break;
            }
            self.stack.pop();
        }
        if self.stack.last() == Some(&head) {
            self.stack.pop();
        }
        let body = self.doc.append_element(html, "body", vec![])?;
        self.elements += 1;
        self.body_el = Some(body);
        self.stack.push(body);
        self.mode = Mode::InBody;
        Ok(body)
    }

    fn push_element(
        &mut self,
        parent: NodeId,
        tag: &str,
        attrs: Vec<(String, String)>,
    ) -> Result<NodeId, Error> {
        let id = self.doc.append_element(parent, tag, attrs)?;
        self.elements += 1;
        Ok(id)
    }

    fn text_token(&mut self, text: String) -> Result<(), Error> {
        if text.is_empty() {
            return Ok(());
        }
        // Whitespace-only text before body content is ignored in the
        // before-html/before-head/in-head modes (spec); keep it simple:
        // route everything through ensure_body in InBody, else append
        // to the current node when one exists.
        match self.mode {
            Mode::InBody => {
                self.text_nodes += 1;
                let parent = self.current();
                self.doc.append_text(parent, &text)?;
            }
            Mode::InHead => {
                // Text inside title/style/script is handled by the raw
                // path; other non-whitespace implies body content,
                // whitespace stays in head.
                if text.trim().is_empty() {
                    if let Some(head) = self.head_el {
                        self.doc.append_text(head, &text)?;
                    }
                } else {
                    self.ensure_body()?;
                    self.text_nodes += 1;
                    let parent = self.current();
                    self.doc.append_text(parent, &text)?;
                }
            }
            Mode::AfterHead => {
                if text.trim().is_empty() {
                    if let Some(html) = self.html_el {
                        self.doc.append_text(html, &text)?;
                    }
                } else {
                    self.ensure_body()?;
                    self.text_nodes += 1;
                    let parent = self.current();
                    self.doc.append_text(parent, &text)?;
                }
            }
            _ => {
                if !text.trim().is_empty() {
                    self.ensure_body()?;
                    self.text_nodes += 1;
                    let parent = self.current();
                    self.doc.append_text(parent, &text)?;
                }
            }
        }
        Ok(())
    }

    fn start_tag(
        &mut self,
        tag: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    ) -> Result<(), Error> {
        // Mode transitions with implied elements ("anything else" arms).
        match self.mode {
            Mode::Initial | Mode::BeforeHtml | Mode::BeforeHead => {
                if tag == "html" {
                    if self.html_el.is_none() {
                        let doc_node = self.doc.document_node();
                        let html = self.doc.append_element(doc_node, "html", attrs)?;
                        self.elements += 1;
                        self.html_el = Some(html);
                        self.stack.push(html);
                        self.mode = Mode::BeforeHead;
                    }
                    return Ok(());
                }
                if tag == "head" {
                    let html = self.ensure_html()?;
                    let head = self.push_element(html, "head", attrs)?;
                    self.head_el = Some(head);
                    self.stack.push(head);
                    self.mode = Mode::InHead;
                    return Ok(());
                }
                if is_head_element(&tag) {
                    let head = self.ensure_head()?;
                    self.stack.push(head);
                    self.mode = Mode::InHead;
                    // Fall through to InHead handling below with the
                    // head now on the stack.
                    return self.start_in_head(tag, attrs, self_closing);
                }
                // Anything else: imply html/head/body, then in-body.
                self.ensure_body()?;
                self.start_in_body(tag, attrs, self_closing)
            }
            Mode::InHead => self.start_in_head(tag, attrs, self_closing),
            Mode::AfterHead => {
                if tag == "body" {
                    let html = self.ensure_html()?;
                    let body = self.push_element(html, "body", attrs)?;
                    self.body_el = Some(body);
                    self.stack.push(body);
                    self.mode = Mode::InBody;
                    return Ok(());
                }
                self.ensure_body()?;
                self.start_in_body(tag, attrs, self_closing)
            }
            Mode::InBody => self.start_in_body(tag, attrs, self_closing),
        }
    }

    fn start_in_head(
        &mut self,
        tag: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    ) -> Result<(), Error> {
        if !is_head_element(&tag) {
            // Body content implies body (spec: anything else in-head
            // closes head and reprocesses in-body).
            self.ensure_body()?;
            return self.start_in_body(tag, attrs, self_closing);
        }
        let head = self.ensure_head()?;
        let parent = if self.stack.last() == Some(&head) {
            head
        } else {
            self.current()
        };
        if is_rawtext(&tag) || is_rcdata(&tag) {
            let id = self.push_element(parent, &tag, attrs)?;
            self.stack.push(id);
            self.raw_open = Some(tag);
            return Ok(());
        }
        let id = self.push_element(parent, &tag, attrs)?;
        if !is_void(&tag) && !self_closing {
            self.stack.push(id);
        }
        Ok(())
    }

    fn start_in_body(
        &mut self,
        tag: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    ) -> Result<(), Error> {
        if tag == "html" || tag == "body" || tag == "head" {
            // Stray structural tags in body: ignore (spec merges attrs
            // onto the existing element; attribute merge lands later).
            return Ok(());
        }
        // Auto-close `<p>` when a block-level start tag arrives, and
        // `<li>`/`<dt>`/`<dd>`/`<option>` siblings (common corpus forms).
        self.autoclose_for(&tag);
        let parent = self.current();
        let id = self.push_element(parent, &tag, attrs)?;
        if is_void(&tag) {
            return Ok(());
        }
        if is_rawtext(&tag) || is_rcdata(&tag) {
            self.stack.push(id);
            self.raw_open = Some(tag);
            return Ok(());
        }
        if !self_closing {
            self.stack.push(id);
        }
        Ok(())
    }

    fn autoclose_for(&mut self, tag: &str) {
        let p_closers = [
            "address",
            "article",
            "aside",
            "blockquote",
            "div",
            "dl",
            "fieldset",
            "figure",
            "footer",
            "form",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "header",
            "hr",
            "main",
            "nav",
            "ol",
            "p",
            "pre",
            "section",
            "table",
            "ul",
        ];
        const BUTTON_SCOPE: &[&str] = &[
            "applet", "button", "caption", "html", "marquee", "object", "table", "td", "template",
            "th",
        ];
        const LIST_ITEM_SCOPE: &[&str] = &[
            "applet", "button", "caption", "html", "marquee", "menu", "object", "ol", "table",
            "td", "template", "th", "ul",
        ];
        const DL_SCOPE: &[&str] = &[
            "applet", "button", "caption", "dl", "html", "marquee", "object", "table", "td",
            "template", "th",
        ];
        const OPTION_SCOPE: &[&str] = &["datalist", "html", "optgroup", "select", "template"];
        const TABLE_SCOPE: &[&str] = &["html", "table", "tbody", "template", "tfoot", "thead"];
        const ROW_SCOPE: &[&str] = &["html", "table", "tbody", "template", "tfoot", "thead", "tr"];
        if p_closers.contains(&tag) {
            self.pop_to_tag_in_scope("p", BUTTON_SCOPE);
        }
        match tag {
            "li" => self.pop_to_tag_in_scope("li", LIST_ITEM_SCOPE),
            "dt" | "dd" => {
                self.pop_to_tag_in_scope("dt", DL_SCOPE);
                self.pop_to_tag_in_scope("dd", DL_SCOPE);
            }
            "option" => self.pop_to_tag_in_scope("option", OPTION_SCOPE),
            "tr" => {
                self.pop_to_tag_in_scope("tr", TABLE_SCOPE);
                self.pop_to_tag_in_scope("td", TABLE_SCOPE);
                self.pop_to_tag_in_scope("th", TABLE_SCOPE);
            }
            "td" | "th" => {
                self.pop_to_tag_in_scope("td", ROW_SCOPE);
                self.pop_to_tag_in_scope("th", ROW_SCOPE);
            }
            _ => {}
        }
    }

    /// Pop open elements until one with `tag` has been popped, stopping
    /// at any HTML scope boundary so nested lists/tables/dropdowns/etc.
    /// never close an ancestor element in an outer scope.
    fn pop_to_tag_in_scope(&mut self, tag: &str, scope_boundaries: &[&str]) {
        for idx in (0..self.stack.len()).rev() {
            let name = self.doc.tag_name(self.stack[idx]);
            if name == tag {
                self.stack.truncate(idx);
                return;
            }
            if scope_boundaries.contains(&name) {
                return;
            }
        }
    }

    fn end_tag(&mut self, tag: &str) -> Result<(), Error> {
        match tag {
            "" => return Ok(()),
            "body" | "html" => {
                // Keep the skeleton; later content still appends to body.
                self.mode = Mode::InBody;
                return Ok(());
            }
            "head" => {
                if let Some(head) = self.head_el {
                    self.pop_through(head);
                    self.mode = Mode::AfterHead;
                }
                return Ok(());
            }
            _ => {}
        }
        if is_void(tag) {
            return Ok(()); // e.g. `</br>` is dropped (spec treats as start
                           // tag only in the famous `</br>` case; P0 subset drops all).
        }
        // Pop up to and including the matching open element, if any.
        let mut found_at: Option<usize> = None;
        for (idx, &id) in self.stack.iter().enumerate().rev() {
            if self.doc.tag_name(id) == tag {
                found_at = Some(idx);
                break;
            }
        }
        if let Some(idx) = found_at {
            self.stack.truncate(idx);
        }
        // Unmatched end tags are ignored ("anything else").
        Ok(())
    }

    fn pop_through(&mut self, target: NodeId) {
        while let Some(top) = self.stack.pop() {
            if top == target {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str) -> (Document, ParseStats) {
        let mut doc = Document::new();
        let stats = Parser::new().parse(input, &mut doc).expect("parse");
        (doc, stats)
    }

    fn has_tag(doc: &Document, tag: &str) -> bool {
        doc.dump().contains(&format!("<{tag}>")) || doc.dump().contains(&format!("<{tag} "))
    }

    #[test]
    fn parse_stats_default_is_empty() {
        assert_eq!(ParseStats::default().bytes, 0);
    }

    #[test]
    fn title_and_paragraph() {
        let (doc, _) = parse("<title>Hi</title><p>Hello</p>");
        assert_eq!(doc.title().as_deref(), Some("Hi"));
        assert!(has_tag(&doc, "html"));
        assert!(has_tag(&doc, "head"));
        assert!(has_tag(&doc, "body"));
        assert!(has_tag(&doc, "p"));
        assert!(doc.dump().contains("\"Hello\""));
    }

    #[test]
    fn implicit_skeleton_from_bare_text() {
        let (doc, _) = parse("just text");
        assert!(has_tag(&doc, "html"));
        assert!(has_tag(&doc, "head"));
        assert!(has_tag(&doc, "body"));
        assert!(doc.dump().contains("\"just text\""));
    }

    #[test]
    fn explicit_structure_and_attributes() {
        let (doc, _) = parse(
            "<!doctype html><html lang=\"en\"><head><title>T</title></head><body class='main'><p id=x>Hi</p></body></html>",
        );
        assert_eq!(doc.title().as_deref(), Some("T"));
        let html = doc.find_first_by_tag("html").expect("html");
        assert_eq!(doc.get_attr(html, "lang"), Some("en"));
        let body = doc.find_first_by_tag("body").expect("body");
        assert_eq!(doc.get_attr(body, "class"), Some("main"));
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.get_attr(p, "id"), Some("x"));
        let dump = doc.dump();
        assert!(dump.contains("<!doctype html>"), "dump: {dump}");
    }

    #[test]
    fn void_elements_are_not_pushed() {
        let (doc, _) = parse("<p>a<br>b<img src=\"x.png\"></p>");
        assert!(has_tag(&doc, "br"));
        assert!(has_tag(&doc, "img"));
        // following text still lands inside <p>, not inside <br>/<img>
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.text_content(p), "ab");
    }

    #[test]
    fn character_references_decode() {
        let (doc, _) = parse("<p>fish &amp; chips &lt;3 &#65;&#x42; &unknown;</p>");
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.text_content(p), "fish & chips <3 AB &unknown;");
    }

    #[test]
    fn lane31_reference_decoding_is_allocation_free_and_lossless() {
        // Lane 31 (feather-html): `decode_reference` now returns the
        // decoded char (no per-reference String) and folds numeric
        // digits in one pass (no digit-String collect + re-parse),
        // while staying byte-identical to the old implementation:
        // - named refs decode incl. the 7-char longest table entry;
        // - longer names never match (skip-copy path) and stay literal;
        // - numeric overflow (huge digit runs) saturates to U+FFFD,
        //   never wraps back into a valid codepoint;
        // - NUL/surrogate/out-of-range still map to U+FFFD; missing
        //   semicolons still decode for numeric refs only.
        let cases: &[(&str, &str)] = &[
            ("<p>&amp;&lt;&gt;&quot;&apos;</p>", "&<>\"'"),
            ("<p>&epsilon;&Alpha;&alpha;</p>", "\u{03B5}\u{0391}\u{03B1}"),
            ("<p>&epsilonx;&unknown;</p>", "&epsilonx;&unknown;"),
            ("<p>&#65;&#x42;&#X43;</p>", "ABC"),
            ("<p>&#0;&#xD800;&#x110000;</p>", "\u{FFFD}\u{FFFD}\u{FFFD}"),
            ("<p>&#1114112;</p>", "\u{FFFD}"),
            ("<p>&#99999999999999999999999999999999999;</p>", "\u{FFFD}"),
            (
                "<p>&#xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF;</p>",
                "\u{FFFD}",
            ),
            ("<p>&#65x</p>", "Ax"),
            ("<p>&amp x</p>", "&amp x"),
            ("<p>&#;a</p>", "&#;a"),
            ("<p title=\"&amp;&#65;\">x</p>", "x"),
        ];
        for (input, expected) in cases {
            let (doc, _) = parse(input);
            let p = doc.find_first_by_tag("p").expect("p");
            assert_eq!(doc.text_content(p), *expected, "case {input:?}");
        }
        // Attribute values decode through the same path (both quoted
        // and unquoted forms share `decode_reference`).
        let (doc, _) = parse("<p title=\"&amp;&#65;&#x42;&epsilon;\">x</p>");
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.get_attr(p, "title"), Some("&AB\u{03B5}"));
        let (doc, _) = parse("<p title=&amp;>x</p>");
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.get_attr(p, "title"), Some("&"));
        // RCDATA (title) decodes through the same path.
        let (doc, _) = parse("<title>&lt;a&gt; &#65;</title><p>x</p>");
        assert_eq!(doc.title().as_deref(), Some("<a> A"));
    }

    #[test]
    fn lane31_direct_decode_reference_pins() {
        // Pin the internal contract directly: consumed counts input
        // bytes incl. `&` and `;`; unknown/long names return (None, 0).
        // (Lane 43: byte-indexed input — ASCII refs have identical
        // byte/char counts; a multibyte-lookalike name run still
        // returns (None, 0).)
        let input = "&epsilon;&#x1F600;&unknown;&";
        assert_eq!(decode_reference(input, 0), (Some('\u{03B5}'), 9));
        assert_eq!(decode_reference(input, 9), (Some('\u{1F600}'), 9));
        assert_eq!(decode_reference(input, 18), (None, 0));
        assert_eq!(decode_reference(input, 27), (None, 0));
        // `&` immediately followed by a multibyte char: the name run
        // is empty (non-ASCII bytes are not alphanumeric ASCII), so
        // (None, 0) — the caller emits `&` literally, as before.
        assert_eq!(decode_reference("&é;x", 0), (None, 0));
    }

    #[test]
    fn lane43_byte_tokenizer_lossless_multibyte() {
        // Lane 43 (A1/FR-A1, X3/FR-X2): the tokenizer walks the
        // borrowed `&str` by byte offset instead of a staged
        // `Vec<char>`. Multibyte text/tags/attrs (which the old
        // char/index pairing handled by construction) must stay
        // byte-identical through every state:
        // - multibyte data text and char refs still decode;
        // - tag/attr names with multibyte chars lower-case ASCII-only
        //   (to_ascii_lowercase), values keep multibyte verbatim;
        // - comments/doctype/bogus comments keep multibyte bytes;
        // - rawtext/RCDATA end-tag matching still splits correctly
        //   after multibyte content; multibyte whitespace is skipped
        //   exactly like the char-wise loop did (is_whitespace).
        let (doc, _) = parse("<p title=\"café 🦀\">日本語 &amp; é</p>");
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.get_attr(p, "title"), Some("café 🦀"));
        assert_eq!(doc.text_content(p), "日本語 & é");

        // Multibyte in tag name/attr name: ASCII folding only.
        let (doc, _) = parse("<DİV CLÄSS=\"Box\">Hi</DİV>");
        let div = doc.find_first_by_tag("dİv").expect("multibyte tag");
        assert_eq!(doc.get_attr(div, "clÄss"), Some("Box"));
        assert_eq!(doc.text_content(div), "Hi");

        // Unquoted multibyte attr value + quoted ref decode.
        let (doc, _) = parse("<p title=café data-x=\"café\">x</p>");
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.get_attr(p, "title"), Some("café"));
        assert_eq!(doc.get_attr(p, "data-x"), Some("café"));

        // Comments (incl. dash-run terminator) with multibyte data.
        let (doc, _) = parse("<!-- café 🦀 --!><p>x</p>");
        assert!(doc.dump().contains("<!-- café 🦀 -->"), "{}", doc.dump());
        let (doc, _) = parse("<!--日本語--><p>x</p>");
        assert!(doc.dump().contains("<!--日本語-->"), "{}", doc.dump());

        // Doctype with multibyte name; whitespace skip incl. NBSP
        // (U+00A0 is_whitespace, 2-byte) before the name.
        let (doc, _) = parse("<!doctype\u{A0}html><p>x</p>");
        assert!(doc.dump().contains("<!doctype html>"), "{}", doc.dump());

        // Bogus comment with multibyte data.
        let (doc, _) = parse("<!café><p>x</p>");
        assert!(doc.dump().contains("<!--café-->"), "{}", doc.dump());

        // Rawtext/RCDATA split after multibyte content.
        let (doc, _) = parse("<script>if (é) { go(\"</p>\"🦀); }</script><p>after</p>");
        let script = doc.find_first_by_tag("script").expect("script");
        assert_eq!(doc.text_content(script), "if (é) { go(\"</p>\"🦀); }");
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.text_content(p), "after");
        let (doc, _) = parse("<title>café &amp; 🦀</title><p>x</p>");
        assert_eq!(doc.title().as_deref(), Some("café & 🦀"));

        // Multibyte whitespace between attrs and before `>`.
        let (doc, _) = parse("<p\u{A0}id=\"a\"\u{2003}>x</p>");
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.get_attr(p, "id"), Some("a"));
        assert_eq!(doc.text_content(p), "x");

        // Hostile multibyte/truncated inputs never panic and still
        // yield the skeleton with following content intact.
        for case in [
            "<p>é",
            "<p title=\"é",
            "<!--é",
            "<script>é</scr",
            "<p>🦀🦀</p",
            "&é;&amp",
            "é<p>x</p>",
        ] {
            let (doc, _) = parse(case);
            assert!(has_tag(&doc, "html"), "case {case:?}: {}", doc.dump());
            let _ = doc.dump();
        }
        let (doc, _) = parse("é🦀<p>x</p>");
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.text_content(p), "x");
    }

    #[test]
    fn rawtext_script_keeps_markup_as_text() {
        let (doc, _) = parse("<script>if (a < b) { go(\"</p>\"); }</script><p>after</p>");
        let script = doc.find_first_by_tag("script").expect("script");
        assert_eq!(doc.text_content(script), "if (a < b) { go(\"</p>\"); }");
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.text_content(p), "after");
    }

    #[test]
    fn rcdata_title_decodes_entities_no_tags() {
        let (doc, _) = parse("<title>a &amp; <b>not tags</b></title><p>x</p>");
        assert_eq!(doc.title().as_deref(), Some("a & <b>not tags</b>"));
    }

    #[test]
    fn comments_and_doctype() {
        let (doc, _) = parse("<!--note--><p>x</p>");
        let dump = doc.dump();
        assert!(dump.contains("<!--note-->"), "dump: {dump}");
    }

    #[test]
    fn comment_terminators_and_dash_runs() {
        // Lane 16 (feather-html): the bulk `--` scan must stay
        // byte-identical to the old per-char probe loop, including
        // the `--!>` terminator and dash runs before it.
        let cases: &[(&str, &str)] = &[
            ("<!--a--><p>x</p>", "<!--a-->"),
            ("<!--a -- b--><p>x</p>", "<!--a -- b-->"),
            ("<!--a--!><p>x</p>", "<!--a-->"),
            ("<!--a---!><p>x</p>", "<!--a--->"),
            ("<!--a----><p>x</p>", "<!--a---->"),
            ("<!----><p>x</p>", "<!---->"),
            ("<!--unterminated", "<!--unterminated-->"),
        ];
        for (input, expected) in cases {
            let (doc, _) = parse(input);
            let dump = doc.dump();
            assert!(
                dump.contains(expected),
                "case {input:?}: expected {expected:?} in dump: {dump}"
            );
        }
    }

    #[test]
    fn doctype_case_insensitive_match_only() {
        // `starts_with_ci("doctype")` is now byte-wise; mixed-case
        // doctypes still parse, and a near-miss stays a bogus comment.
        let (doc, _) = parse("<!DoCtYpE html><p>x</p>");
        assert!(doc.dump().contains("<!doctype html>"), "{}", doc.dump());
        let (doc, _) = parse("<!doctyp html><p>x</p>");
        assert!(doc.dump().contains("\"x\""), "{}", doc.dump());
    }

    #[test]
    fn mismatched_and_stray_end_tags_recover() {
        let (doc, _) = parse("<div><p>one</div></span><p>two");
        let dump = doc.dump();
        assert!(
            dump.contains("\"one\"") && dump.contains("\"two\""),
            "dump: {dump}"
        );
    }

    #[test]
    fn autoclose_paragraphs_and_list_items() {
        let (doc, _) = parse("<p>first<p>second<ul><li>a<li>b</ul>");
        let dump = doc.dump();
        assert!(
            dump.contains("\"first\"") && dump.contains("\"second\""),
            "dump: {dump}"
        );
        assert!(
            dump.contains("\"a\"") && dump.contains("\"b\""),
            "dump: {dump}"
        );
    }

    #[test]
    fn nested_divs_keep_parent_child_structure() {
        let (doc, _) = parse("<div class=col><div class=a>a</div><div class=b>b</div></div>");
        let col = doc.find_first_by_tag("div").expect("outer div");
        let children: Vec<_> = doc
            .children_of(col)
            .iter()
            .filter(|&&id| doc.tag_name(id) == "div")
            .collect();
        assert_eq!(children.len(), 2, "dump: {}", doc.dump());
        assert_eq!(doc.get_attr(*children[0], "class"), Some("a"));
        assert_eq!(doc.get_attr(*children[1], "class"), Some("b"));
    }

    #[test]
    fn duplicate_attributes_first_wins() {
        let (doc, _) = parse("<p id=\"first\" id=\"second\">x</p>");
        let p = doc.find_first_by_tag("p").expect("p");
        assert_eq!(doc.get_attr(p, "id"), Some("first"));
    }

    #[test]
    fn uppercase_tags_and_attrs_lowercased() {
        let (doc, _) = parse("<DIV CLASS=\"Box\">Hi</DIV>");
        let div = doc.find_first_by_tag("div").expect("div");
        assert_eq!(doc.get_attr(div, "class"), Some("Box"));
        assert_eq!(doc.text_content(div), "Hi");
    }

    #[test]
    fn hostile_inputs_never_panic() {
        let cases = [
            "",
            "<",
            "</",
            "</>",
            "<!",
            "<!--unterminated",
            "<div",
            "<p attr=",
            "<p attr='unterminated",
            "&#xZZ; &#; &;",
            "<script>unterminated",
            "<title>unterminated",
            "\u{0}<p>\u{0}</p>",
        ];
        for case in cases {
            let (doc, _) = parse(case);
            // Must complete and always yield a skeleton.
            assert!(has_tag(&doc, "html"), "case {case:?}: {}", doc.dump());
            let _ = doc.dump();
        }
    }

    #[test]
    fn deeply_nested_does_not_overflow() {
        let mut input = String::from("<div>");
        for _ in 0..200 {
            input.push_str("<div>");
        }
        input.push_str("deep");
        let (doc, _) = parse(&input);
        assert!(doc.dump().contains("\"deep\""));
    }

    #[test]
    fn parse_bytes_is_lossy_not_error() {
        let mut doc = Document::new();
        let stats = Parser::new()
            .parse_bytes(b"<p>\xff\xfe</p>", &mut doc)
            .expect("bytes parse");
        assert!(stats.bytes > 0);
        assert!(has_tag(&doc, "p"));
    }

    #[test]
    fn self_closing_nonvoid_honored() {
        let (doc, _) = parse("<div/><p>after</p>");
        let dump = doc.dump();
        assert!(dump.contains("\"after\""), "dump: {dump}");
    }

    #[test]
    fn nested_list_item_does_not_close_outer_dropdown() {
        // GitHub header regression: nested <ul><li> inside a closed
        // dropdown previously popped the outer <li>, closing the
        // dropdown, menu, and <header> and ejecting Secure /
        // Developers / Documentation straight into <body>.
        let html = concat!(
            "<header><div class='menu'><ul>",
            "<li><div class='container'><button>Products</button>",
            "<div class='dropdown'><ul class='groups'>",
            "<li class='cell'><ul><li>Codespaces</li></ul></li>",
            "<li class='cell'><span>Secure</span><ul><li>Vulnerability</li></ul></li>",
            "</ul></div></div></li>",
            "<li><button>Developers</button><div class='dropdown'><ul><li>Documentation</li></ul></div></li>",
            "</ul></div></header>",
        );
        let (doc, _) = parse(html);
        fn has_ancestor_class(doc: &Document, needle_text: &str, class_sub: &str) -> bool {
            for idx in 0..1000usize {
                let Ok(node) = doc.node(idx) else { break };
                if let NodeData::Text(t) = &node.data {
                    if t.contains(needle_text) {
                        let mut cur = doc.parent_of(idx);
                        while let Some(pid) = cur {
                            if doc
                                .get_attr(pid, "class")
                                .is_some_and(|c| c.contains(class_sub))
                            {
                                return true;
                            }
                            cur = doc.parent_of(pid);
                        }
                        return false;
                    }
                }
            }
            false
        }
        assert!(
            has_ancestor_class(&doc, "Secure", "dropdown"),
            "Secure escaped .dropdown: {}",
            doc.dump()
        );
        assert!(
            has_ancestor_class(&doc, "Vulnerability", "dropdown"),
            "Vulnerability escaped .dropdown: {}",
            doc.dump()
        );
        assert!(
            has_ancestor_class(&doc, "Documentation", "dropdown"),
            "Documentation escaped .dropdown: {}",
            doc.dump()
        );
        assert!(
            has_ancestor_class(&doc, "Developers", "menu"),
            "Developers escaped .menu: {}",
            doc.dump()
        );
    }

    #[test]
    fn nested_table_and_p_respect_scope_boundaries() {
        let html = "<p>outer<table><tr><td><p>inner<div>after</div></td></tr></table><p>tail</p>";
        let (doc, _) = parse(html);
        let dump = doc.dump();
        assert!(dump.contains("\"after\""), "dump: {dump}");
        assert!(dump.contains("\"tail\""), "dump: {dump}");
    }
}
