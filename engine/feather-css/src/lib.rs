//! `feather-css` — CSS parser, cascade and values (COMPONENTS.md §feather-css).
//!
//! Governing specs: CSS2.1 + Cascade/Values/Box/Flexbox per
//! `docs/02-technical/STANDARDS.md`. Error recovery is tolerant: a bad
//! declaration is dropped, a bad rule is skipped, never a panic.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use feather_dom::{Document, NodeData, NodeId};

/// Preferred color scheme reported by `prefers-color-scheme` media
/// queries (A13/FR-A13, Media Queries 5). Host-owned: a page can
/// observe the scheme through `@media` matching but can never set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorScheme {
    /// Light scheme (`prefers-color-scheme: light`). Default.
    #[default]
    Light,
    /// Dark scheme (`prefers-color-scheme: dark`).
    Dark,
}

impl ColorScheme {
    /// The scheme for an explicit host value (`"light"`/`"dark"`,
    /// ASCII case-insensitive, surrounding whitespace ignored).
    /// Unknown/empty values resolve to [`ColorScheme::Light`].
    pub fn from_host_value(value: &str) -> Self {
        if value.trim().eq_ignore_ascii_case("dark") {
            Self::Dark
        } else {
            Self::Light
        }
    }

    /// The media-query keyword for this scheme.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// Preferred contrast reported by `prefers-contrast` media queries
/// (G3 follow-up, ACCESSIBILITY §2, Media Queries 5). Host-owned: a
/// page can observe the preference through `@media` matching but can
/// never set it. Mirrors [`ColorScheme`] (A13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContrastPreference {
    /// No preference (`prefers-contrast: no-preference`). Default.
    #[default]
    NoPreference,
    /// High contrast (`prefers-contrast: more`): the user asked the
    /// host/browser for stronger contrast.
    More,
    /// The UA is applying its own contrast adjustments
    /// (`prefers-contrast: custom`).
    Custom,
}

impl ContrastPreference {
    /// The preference for an explicit host value (`"no-preference"` /
    /// `"more"` / `"custom"`, ASCII case-insensitive, surrounding
    /// whitespace ignored). Unknown/empty values resolve to
    /// [`ContrastPreference::NoPreference`].
    pub fn from_host_value(value: &str) -> Self {
        if value.trim().eq_ignore_ascii_case("more") {
            Self::More
        } else if value.trim().eq_ignore_ascii_case("custom") {
            Self::Custom
        } else {
            Self::NoPreference
        }
    }

    /// The media-query keyword for this preference.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoPreference => "no-preference",
            Self::More => "more",
            Self::Custom => "custom",
        }
    }

    /// Whether the host reports a contrast increase
    /// (`prefers-contrast: more` matches; `no-preference`/`custom` do
    /// not — `custom` means the UA adjusts contrast itself).
    pub fn is_more(self) -> bool {
        matches!(self, Self::More)
    }
}

/// Errors returned by the CSS parser (parsing never fails hard; this is
/// kept for API symmetry and future strict modes).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Stylesheet text could not be parsed.
    #[error("css parse error: {0}")]
    Parse(String),
}

/// Cascade origin (lowest to highest priority tier).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// User-agent stylesheet.
    UserAgent = 0,
    /// Author stylesheet.
    Author = 1,
    /// Inline `style` attribute.
    Inline = 2,
    /// Author `!important` (beats inline non-important).
    AuthorImportant = 3,
    /// Inline `!important` (highest P0 tier).
    InlineImportant = 4,
}

/// One compound selector: optional type/universal + simple selectors.
#[derive(Debug, Clone, PartialEq)]
pub struct Compound {
    /// Type name (lowercased) or `"*"` / `None` for universal.
    pub tag: Option<String>,
    /// `#id` requirements.
    pub ids: Vec<String>,
    /// `.class` requirements.
    pub classes: Vec<String>,
    /// `[attr]`, `[attr=value]` (case-sensitive value per CSS2.1),
    /// plus the substring/prefix/suffix/token/dash operators
    /// (`*=`, `^=`, `$=`, `~=`, `|=`) — value `None` is bare presence.
    pub attrs: Vec<(String, Option<String>, AttrOp)>,
    /// Pseudo-classes: `first-child`, `last-child`, `nth-child(n|odd|even)`, `hover` (never matches statically).
    pub pseudos: Vec<Pseudo>,
}

/// Attribute-selector match operator (Selectors 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttrOp {
    /// `[attr]` — presence only (value `None`).
    Exists,
    /// `[attr=value]` — exact match.
    Equals,
    /// `[attr~=value]` — whitespace-separated token contains value.
    IncludesToken,
    /// `[attr|=value]` — equals value or starts with `value-`.
    DashPrefix,
    /// `[attr^=value]` — starts with value.
    Prefix,
    /// `[attr$=value]` — ends with value.
    Suffix,
    /// `[attr*=value]` — contains value.
    Substring,
}

/// Supported pseudo-classes.
#[derive(Debug, Clone, PartialEq)]
pub enum Pseudo {
    FirstChild,
    LastChild,
    /// `:nth-child(An+B)` coeffs `(A, B)`.
    NthChild(i32, i32),
    /// Dynamic states never match in static computation.
    Hover,
    /// `:where(<selectors>)` — matches when any inner selector
    /// matches (full combinators preserved). Zero specificity per spec.
    Where(Vec<Selector>),
    /// `:not(<selectors>)` — matches when NO inner selector matches.
    Not(Vec<Selector>),
    /// `:is(<selectors>)` — like `:where` but inner specificity counts.
    Is(Vec<Selector>),
    /// `:has(<selectors>)` — matches when any descendant matches an
    /// inner compound (descendant-relative form; leading `>` also
    /// supported). Specificity counts the inner candidates.
    Has(Vec<Compound>, bool),
    /// `:empty` — no element children and no non-empty text.
    Empty,
    /// Attribute-presence state pseudos mapped to real attributes:
    /// `:open` -> `open`, `:popover-open` -> `popover` present with a
    /// non-`manual`?? No: popover-open matches when the element has a
    /// `popover` attribute AND is open; this engine has no popover
    /// open-state tracking, so `:popover-open` is modeled as
    /// `popover` + `open`-style presence via `PopoverOpen` below.
    /// `:checked` -> `checked` attr, `:disabled` -> `disabled` attr,
    /// `:enabled` -> no `disabled` attr on form controls.
    Open,
    /// `:popover-open` — element with `popover` attr that is open.
    /// Static model: has `popover` attribute (UA sheet hides closed
    /// popovers via `[popover]`; authors show via `:popover-open`
    /// rules). Matching on presence here would resurrect closed
    /// popovers, so this instead requires `open` OR a `data-open`
    /// marker — see compound_matches.
    PopoverOpen,
    /// `:checked` — `checked` attribute present.
    Checked,
    /// `:disabled` — `disabled` attribute present.
    Disabled,
    /// `:enabled` — form control without `disabled`.
    Enabled,
    /// `:focus-visible` / `:focus-within` / `:active` / `:visited` —
    /// dynamic states that never match in static computation (same
    /// contract as `Hover`); kept so the rest of the compound still
    /// parses and can match structurally on its other clauses.
    Never,
}

/// Combinator between two compounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combinator {
    /// `A B` descendant.
    Descendant,
    /// `A > B` child.
    Child,
    /// `A + B` adjacent sibling.
    Adjacent,
    /// `A ~ B` general sibling.
    GeneralSibling,
}

/// A full selector: compounds left-to-right with combinators between.
#[derive(Debug, Clone, PartialEq)]
pub struct Selector {
    /// `(compound, combinator-to-previous)`; first combinator is `None`.
    pub parts: Vec<(Compound, Option<Combinator>)>,
    /// Specificity `(ids, classes+attrs+pseudos, types)`.
    pub specificity: (u32, u32, u32),
}

/// One `property: value` with importance flag.
#[derive(Debug, Clone, PartialEq)]
pub struct Declaration {
    /// Lowercased property name.
    pub property: String,
    /// Raw value text (trimmed, `!important` stripped).
    pub value: String,
    /// `!important` present.
    pub important: bool,
}

/// One style rule: selector list + declaration block.
#[derive(Debug, Clone, PartialEq)]
pub struct CssRule {
    /// Comma-separated selectors.
    pub selectors: Vec<Selector>,
    /// Declarations in source order (shorthands already expanded).
    pub declarations: Vec<Declaration>,
}

/// A parsed stylesheet: ordered rules (source order matters).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stylesheet {
    /// Rules in source order.
    pub rules: Vec<CssRule>,
    /// `@keyframes` rules by name (A9; empty pre-P4).
    pub keyframes: Vec<Keyframes>,
}

impl Stylesheet {
    /// Append another parsed stylesheet's rules and keyframes in source
    /// order without re-parsing the existing sheet.
    pub fn merge(&mut self, mut other: Stylesheet) {
        self.rules.append(&mut other.rules);
        self.keyframes.append(&mut other.keyframes);
    }
}

/// RGBA color (8-bit channels).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Color {
    /// Red 0..255.
    pub r: u8,
    /// Green 0..255.
    pub g: u8,
    /// Blue 0..255.
    pub b: u8,
    /// Alpha 0..255 (255 = opaque).
    pub a: u8,
}

impl Color {
    /// Opaque rgb color helper.
    pub fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
}

/// CSS length value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Length {
    /// Absolute pixels.
    Px(f32),
    /// Font-relative em (× element font-size).
    Em(f32),
    /// Root-relative rem (× root font-size).
    Rem(f32),
    /// Percentage of the containing block (context-dependent).
    Percent(f32),
    /// Viewport-width percentage.
    Vw(f32),
    /// Viewport-height percentage.
    Vh(f32),
    /// `auto` keyword.
    Auto,
    /// `none` keyword (max-width etc.).
    NoneKw,
    /// `fit-content` sizing keyword (shrink-to-fit; optional clamp
    /// arg ignored in P0 subset — `fit-content(200px)` parses as
    /// fit-content).
    FitContent,
    /// `min-content` sizing keyword.
    MinContent,
    /// `max-content` sizing keyword.
    MaxContent,
}

impl Length {
    /// Resolve to pixels given em base, viewport height/width in px.
    /// Percentages return `None` (containing-block dependent, resolved
    /// at layout); `Auto`/`NoneKw` also `None`.
    pub fn value_px(self, font_size: f32, viewport_h: f32, viewport_w: f32) -> Option<f32> {
        match self {
            Length::Px(v) => Some(v),
            Length::Em(v) => Some(v * font_size),
            Length::Rem(v) => Some(v * font_size),
            Length::Vw(v) => Some(v * viewport_w / 100.0),
            Length::Vh(v) => Some(v * viewport_h / 100.0),
            Length::Percent(_)
            | Length::Auto
            | Length::NoneKw
            | Length::FitContent
            | Length::MinContent
            | Length::MaxContent => None,
        }
    }
}

/// `display` computed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    /// `none`.
    None,
    /// `block`.
    Block,
    /// `inline`.
    Inline,
    /// `inline-block`.
    InlineBlock,
    /// `flex` container.
    Flex,
    /// `inline-flex`.
    InlineFlex,
    /// `grid` container (equal-track row-wrapping subset).
    Grid,
    /// `inline-grid`.
    InlineGrid,
    /// `table` container.
    Table,
    /// `table-row`.
    TableRow,
    /// `table-cell`.
    TableCell,
    /// `contents` — the element generates no box; children join the
    /// parent formatting context (transparent wrapper, React/Primer
    /// idiom). Layout treats it as fully transparent.
    Contents,
}

/// `box-sizing` computed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxSizing {
    /// Width/height apply to the content box.
    ContentBox,
    /// Width/height apply to the border box.
    BorderBox,
}

/// `float` computed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Float {
    None,
    Left,
    Right,
}

/// `clear` computed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clear {
    None,
    Left,
    Right,
    Both,
}

/// `position` computed value (P0: static/relative; absolute/fixed later).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

/// `flex-direction` computed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

/// `flex-wrap` computed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexWrap {
    NoWrap,
    Wrap,
}

/// `justify-content` computed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JustifyContent {
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// `align-items` computed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignItems {
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
}

/// `align-self` computed value (`auto` inherits `align-items`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignSelf {
    Auto,
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
}

/// 2D affine matrix `[a c e; b d f]` (CSS Transforms).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine2 {
    /// a
    pub a: f32,
    /// b
    pub b: f32,
    /// c
    pub c: f32,
    /// d
    pub d: f32,
    /// e (tx)
    pub e: f32,
    /// f (ty)
    pub f: f32,
}

impl Affine2 {
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };
    /// self * other (apply other first, then self).
    #[allow(clippy::should_implement_trait)]
    pub fn mul(self, o: Self) -> Self {
        Self {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }
    pub fn translate(tx: f32, ty: f32) -> Self {
        Self {
            e: tx,
            f: ty,
            ..Self::IDENTITY
        }
    }
    pub fn scale(sx: f32, sy: f32) -> Self {
        Self {
            a: sx,
            d: sy,
            ..Self::IDENTITY
        }
    }
    pub fn rotate_deg(deg: f32) -> Self {
        let r = deg.to_radians();
        let (s, c) = r.sin_cos();
        Self {
            a: c,
            b: s,
            c: -s,
            d: c,
            e: 0.0,
            f: 0.0,
        }
    }
    pub fn skew_x_deg(deg: f32) -> Self {
        Self {
            c: deg.to_radians().tan(),
            ..Self::IDENTITY
        }
    }
    pub fn skew_y_deg(deg: f32) -> Self {
        Self {
            b: deg.to_radians().tan(),
            ..Self::IDENTITY
        }
    }
    /// Combined `skew(ax, ay)` (CSS Transforms 1): one matrix with both
    /// shear terms, `a=1, d=1, c=tan(ax), b=tan(ay)`. This is NOT
    /// `skewX(ax) * skewY(ay)`: composing the two single-axis matrices
    /// would also set `d = 1 - tan(ax)*tan(ay)`, which the spec matrix
    /// does not. `ay` omitted means 0 (identical to `skewX(ax)`).
    pub fn skew_deg(ax_deg: f32, ay_deg: f32) -> Self {
        Self {
            b: ay_deg.to_radians().tan(),
            c: ax_deg.to_radians().tan(),
            ..Self::IDENTITY
        }
    }
    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }
    /// Inverse affine, or `None` when singular/non-finite (callers skip
    /// the op, mirroring CSS dropping a degenerate transform).
    pub fn inverted(&self) -> Option<Self> {
        let det = self.a * self.d - self.b * self.c;
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        let inv = 1.0 / det;
        let m = Self {
            a: self.d * inv,
            b: -self.b * inv,
            c: -self.c * inv,
            d: self.a * inv,
            e: (self.c * self.f - self.d * self.e) * inv,
            f: (self.b * self.e - self.a * self.f) * inv,
        };
        if [m.a, m.b, m.c, m.d, m.e, m.f].iter().all(|v| v.is_finite()) {
            Some(m)
        } else {
            None
        }
    }
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }
}

impl Default for Affine2 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// One parsed transform function (CSS Transforms 1 subset, A9).
#[derive(Debug, Clone, PartialEq)]
pub enum TransformFn {
    Matrix(Affine2),
    Translate(Length, Length),
    TranslateX(Length),
    TranslateY(Length),
    Scale(f32, f32),
    ScaleX(f32),
    ScaleY(f32),
    Rotate(f32),
    SkewX(f32),
    SkewY(f32),
    /// `skew(ax, ay)`; `ay` defaults to 0 when omitted (CSS Transforms 1).
    /// Kept distinct from `SkewX`/`SkewY` so the composed matrix matches
    /// the spec (`d` stays 1) instead of `skewX * skewY` (`d` sheared).
    Skew(f32, f32),
}

impl TransformFn {
    fn to_affine(&self, font_size: f32, bw: f32, bh: f32) -> Option<Affine2> {
        let px = |l: Length, base: f32| -> f32 {
            match l {
                Length::Percent(p) => base * p / 100.0,
                _ => l.value_px(font_size, 0.0, 0.0).unwrap_or(0.0),
            }
        };
        Some(match self {
            TransformFn::Matrix(m) => *m,
            TransformFn::Translate(x, y) => Affine2::translate(px(*x, bw), px(*y, bh)),
            TransformFn::TranslateX(x) => Affine2::translate(px(*x, bw), 0.0),
            TransformFn::TranslateY(y) => Affine2::translate(0.0, px(*y, bh)),
            TransformFn::Scale(sx, sy) => Affine2::scale(*sx, *sy),
            TransformFn::ScaleX(sx) => Affine2::scale(*sx, 1.0),
            TransformFn::ScaleY(sy) => Affine2::scale(1.0, *sy),
            TransformFn::Rotate(d) => Affine2::rotate_deg(*d),
            TransformFn::SkewX(d) => Affine2::skew_x_deg(*d),
            TransformFn::SkewY(d) => Affine2::skew_y_deg(*d),
            TransformFn::Skew(ax, ay) => Affine2::skew_deg(*ax, *ay),
        })
    }
}

/// Ordered transform-function list; compose with `to_affine`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TransformList(pub Vec<TransformFn>);

impl TransformList {
    pub fn is_none(&self) -> bool {
        self.0.is_empty()
    }
    /// Compose left-to-right: `f g` means apply g then f (CSS order).
    pub fn to_affine(&self, font_size: f32, bw: f32, bh: f32) -> Affine2 {
        let mut m = Affine2::IDENTITY;
        for f in &self.0 {
            if let Some(a) = f.to_affine(font_size, bw, bh) {
                m = m.mul(a);
            }
        }
        m
    }
    /// Interpolate two lists component-wise; lengths mismatch => snap to `to` at t>=0.5 else `from`.
    pub fn interpolate(
        from: &Self,
        to: &Self,
        t: f32,
        font_size: f32,
        bw: f32,
        bh: f32,
    ) -> Affine2 {
        let t = t.clamp(0.0, 1.0);
        if from.0.len() != to.0.len() {
            return if t < 0.5 {
                from.to_affine(font_size, bw, bh)
            } else {
                to.to_affine(font_size, bw, bh)
            };
        }
        let lerped = |a: f32, b: f32| a + (b - a) * t;
        let mut m = Affine2::IDENTITY;
        for (x, y) in from.0.iter().zip(to.0.iter()) {
            let step = match (x, y) {
                (TransformFn::Matrix(a), TransformFn::Matrix(b)) => Affine2 {
                    a: lerped(a.a, b.a),
                    b: lerped(a.b, b.b),
                    c: lerped(a.c, b.c),
                    d: lerped(a.d, b.d),
                    e: lerped(a.e, b.e),
                    f: lerped(a.f, b.f),
                },
                (TransformFn::Translate(ax, ay), TransformFn::Translate(bx, by)) => {
                    let p = |u: Length, v: Length, base: f32| {
                        let r = |l: Length| match l {
                            Length::Percent(p) => base * p / 100.0,
                            _ => l.value_px(font_size, 0.0, 0.0).unwrap_or(0.0),
                        };
                        lerped(r(u), r(v))
                    };
                    Affine2::translate(p(*ax, *bx, bw), p(*ay, *by, bh))
                }
                (TransformFn::TranslateX(ax), TransformFn::TranslateX(bx)) => {
                    let r = |l: Length| match l {
                        Length::Percent(p) => bw * p / 100.0,
                        _ => l.value_px(font_size, 0.0, 0.0).unwrap_or(0.0),
                    };
                    Affine2::translate(lerped(r(*ax), r(*bx)), 0.0)
                }
                (TransformFn::TranslateY(ay), TransformFn::TranslateY(by)) => {
                    let r = |l: Length| match l {
                        Length::Percent(p) => bh * p / 100.0,
                        _ => l.value_px(font_size, 0.0, 0.0).unwrap_or(0.0),
                    };
                    Affine2::translate(0.0, lerped(r(*ay), r(*by)))
                }
                (TransformFn::Scale(ax, ay), TransformFn::Scale(bx, by)) => {
                    Affine2::scale(lerped(*ax, *bx), lerped(*ay, *by))
                }
                (TransformFn::ScaleX(ax), TransformFn::ScaleX(bx)) => {
                    Affine2::scale(lerped(*ax, *bx), 1.0)
                }
                (TransformFn::ScaleY(ay), TransformFn::ScaleY(by)) => {
                    Affine2::scale(1.0, lerped(*ay, *by))
                }
                (TransformFn::Rotate(a), TransformFn::Rotate(b)) => {
                    Affine2::rotate_deg(lerped(*a, *b))
                }
                (TransformFn::SkewX(a), TransformFn::SkewX(b)) => {
                    Affine2::skew_x_deg(lerped(*a, *b))
                }
                (TransformFn::SkewY(a), TransformFn::SkewY(b)) => {
                    Affine2::skew_y_deg(lerped(*a, *b))
                }
                (TransformFn::Skew(ax, ay), TransformFn::Skew(bx, by)) => {
                    Affine2::skew_deg(lerped(*ax, *bx), lerped(*ay, *by))
                }
                _ => {
                    return if t < 0.5 {
                        from.to_affine(font_size, bw, bh)
                    } else {
                        to.to_affine(font_size, bw, bh)
                    }
                }
            };
            m = m.mul(step);
        }
        m
    }
}

/// Case-insensitive trimmed-keyword equality without allocating a
/// lowercased copy (X3 lossless: same result as the former
/// `trim().to_ascii_lowercase()` + match).
fn kw_eq(value: &str, keyword: &str) -> bool {
    value.trim().eq_ignore_ascii_case(keyword)
}

fn kw_matches(value: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|k| kw_eq(value, k))
}

/// `strip_prefix` for an ASCII prefix matched case-insensitively.
fn strip_ascii_case_insensitive_prefix<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    if value.len() >= prefix.len() && value[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&value[prefix.len()..])
    } else {
        None
    }
}

fn strip_ascii_case_insensitive_suffix<'a>(value: &'a str, suffix: &str) -> Option<&'a str> {
    if value.len() >= suffix.len()
        && value[value.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
    {
        Some(&value[..value.len() - suffix.len()])
    } else {
        None
    }
}

/// Timing function (A9 subset; cubic-bezier).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum TimingFunction {
    Linear,
    #[default]
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicBezier(f32, f32, f32, f32),
}

impl TimingFunction {
    pub fn parse(v: &str) -> Option<Self> {
        Some(match v.trim() {
            s if s.eq_ignore_ascii_case("linear") => Self::Linear,
            s if s.eq_ignore_ascii_case("ease") => Self::Ease,
            s if s.eq_ignore_ascii_case("ease-in") => Self::EaseIn,
            s if s.eq_ignore_ascii_case("ease-out") => Self::EaseOut,
            s if s.eq_ignore_ascii_case("ease-in-out") => Self::EaseInOut,
            s => {
                let inner =
                    strip_ascii_case_insensitive_prefix(s, "cubic-bezier(")?.strip_suffix(')')?;
                let mut it = inner
                    .split(',')
                    .filter_map(|p| p.trim().parse::<f32>().ok());
                Self::CubicBezier(it.next()?, it.next()?, it.next()?, it.next()?)
            }
        })
    }
    fn points(&self) -> Option<(f32, f32, f32, f32)> {
        Some(match self {
            TimingFunction::Linear => return None,
            TimingFunction::Ease => (0.25, 0.1, 0.25, 1.0),
            TimingFunction::EaseIn => (0.42, 0.0, 1.0, 1.0),
            TimingFunction::EaseOut => (0.0, 0.0, 0.58, 1.0),
            TimingFunction::EaseInOut => (0.42, 0.0, 0.58, 1.0),
            TimingFunction::CubicBezier(a, b, c, d) => (*a, *b, *c, *d),
        })
    }
    /// Eased progress for linear progress `t` in \[0,1\].
    pub fn apply(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let Some((x1, y1, x2, y2)) = self.points() else {
            return t;
        };
        // Newton solve x(u)=t, 24 iterations, then return y(u).
        let bx = |u: f32| {
            3.0 * (1.0 - u) * (1.0 - u) * u * x1 + 3.0 * (1.0 - u) * u * u * x2 + u * u * u
        };
        let by = |u: f32| {
            3.0 * (1.0 - u) * (1.0 - u) * u * y1 + 3.0 * (1.0 - u) * u * u * y2 + u * u * u
        };
        let dbx = |u: f32| {
            3.0 * (1.0 - u) * (1.0 - u) * x1
                + 6.0 * (1.0 - u) * u * (x2 - x1)
                + 3.0 * u * u * (1.0 - x2)
        };
        let mut u = t;
        for _ in 0..24 {
            let err = bx(u) - t;
            if err.abs() < 1e-6 {
                break;
            }
            let d = dbx(u);
            if d.abs() < 1e-9 {
                break;
            }
            u = (u - err / d).clamp(0.0, 1.0);
        }
        by(u).clamp(0.0, 1.0)
    }
}

/// One `transition` component (A9 subset).
#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub property: String,
    pub duration_ms: f32,
    pub delay_ms: f32,
    pub timing: TimingFunction,
}

/// Keyframe stop (opacity + transform only, A9 subset).
#[derive(Debug, Clone, PartialEq)]
pub struct KeyframeStop {
    pub offset: f32,
    pub opacity: Option<f32>,
    pub transform: Option<TransformList>,
}

/// Named `@keyframes` rule (A9 subset).
#[derive(Debug, Clone, PartialEq)]
pub struct Keyframes {
    pub name: String,
    pub stops: Vec<KeyframeStop>,
}

/// `animation` shorthand value (A9 subset).
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationSpec {
    pub name: String,
    pub duration_ms: f32,
    pub delay_ms: f32,
    pub timing: TimingFunction,
    pub iteration_count: f32,
    pub fill_mode: String,
}

/// `direction` (G4): ltr/rtl.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

impl Direction {
    fn parse(v: &str) -> Option<Self> {
        if kw_eq(v, "rtl") {
            Some(Self::Rtl)
        } else if kw_eq(v, "ltr") {
            Some(Self::Ltr)
        } else {
            None
        }
    }
}

/// `border-style` subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderStyle {
    None,
    Solid,
    Dashed,
    Dotted,
    Double,
}

/// One outer box shadow (`box-shadow` P0 subset).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadow {
    /// Horizontal offset in px.
    pub offset_x: f32,
    /// Vertical offset in px.
    pub offset_y: f32,
    /// Blur radius in px.
    pub blur_radius: f32,
    /// Spread radius in px.
    pub spread_radius: f32,
    /// Shadow color (premultiplied alpha applied by paint).
    pub color: Color,
}

impl Float {
    fn parse(v: &str) -> Option<Self> {
        if kw_eq(v, "none") {
            Some(Self::None)
        } else if kw_eq(v, "left") {
            Some(Self::Left)
        } else if kw_eq(v, "right") {
            Some(Self::Right)
        } else {
            None
        }
    }
}

impl Clear {
    fn parse(v: &str) -> Option<Self> {
        if kw_eq(v, "none") {
            Some(Self::None)
        } else if kw_eq(v, "left") {
            Some(Self::Left)
        } else if kw_eq(v, "right") {
            Some(Self::Right)
        } else if kw_eq(v, "both") {
            Some(Self::Both)
        } else {
            None
        }
    }
}

impl Position {
    fn parse(v: &str) -> Option<Self> {
        if kw_eq(v, "static") {
            Some(Self::Static)
        } else if kw_eq(v, "relative") {
            Some(Self::Relative)
        } else if kw_eq(v, "absolute") {
            Some(Self::Absolute)
        } else if kw_eq(v, "fixed") {
            Some(Self::Fixed)
        } else if kw_eq(v, "sticky") {
            Some(Self::Sticky)
        } else {
            None
        }
    }
}

impl FlexDirection {
    fn parse(v: &str) -> Option<Self> {
        if kw_eq(v, "row") {
            Some(Self::Row)
        } else if kw_eq(v, "row-reverse") {
            Some(Self::RowReverse)
        } else if kw_eq(v, "column") {
            Some(Self::Column)
        } else if kw_eq(v, "column-reverse") {
            Some(Self::ColumnReverse)
        } else {
            None
        }
    }
}

impl FlexWrap {
    fn parse(v: &str) -> Option<Self> {
        if kw_eq(v, "nowrap") {
            Some(Self::NoWrap)
        } else if kw_eq(v, "wrap") {
            Some(Self::Wrap)
        } else {
            None
        }
    }
}

impl JustifyContent {
    fn parse(v: &str) -> Option<Self> {
        if kw_eq(v, "flex-start") || kw_eq(v, "start") {
            Some(Self::FlexStart)
        } else if kw_eq(v, "flex-end") || kw_eq(v, "end") {
            Some(Self::FlexEnd)
        } else if kw_eq(v, "center") {
            Some(Self::Center)
        } else if kw_eq(v, "space-between") {
            Some(Self::SpaceBetween)
        } else if kw_eq(v, "space-around") {
            Some(Self::SpaceAround)
        } else if kw_eq(v, "space-evenly") {
            Some(Self::SpaceEvenly)
        } else {
            None
        }
    }
}

impl AlignItems {
    fn parse(v: &str) -> Option<Self> {
        if kw_eq(v, "stretch") {
            Some(Self::Stretch)
        } else if kw_eq(v, "flex-start") || kw_eq(v, "start") {
            Some(Self::FlexStart)
        } else if kw_eq(v, "flex-end") || kw_eq(v, "end") {
            Some(Self::FlexEnd)
        } else if kw_eq(v, "center") {
            Some(Self::Center)
        } else {
            None
        }
    }
}

impl AlignSelf {
    fn parse(v: &str) -> Option<Self> {
        if kw_eq(v, "auto") {
            Some(Self::Auto)
        } else if kw_eq(v, "stretch") {
            Some(Self::Stretch)
        } else if kw_eq(v, "flex-start") || kw_eq(v, "start") {
            Some(Self::FlexStart)
        } else if kw_eq(v, "flex-end") || kw_eq(v, "end") {
            Some(Self::FlexEnd)
        } else if kw_eq(v, "center") {
            Some(Self::Center)
        } else {
            None
        }
    }
}

impl Display {
    fn parse(v: &str) -> Option<Self> {
        if kw_eq(v, "none") {
            Some(Self::None)
        } else if kw_eq(v, "block") {
            Some(Self::Block)
        } else if kw_eq(v, "inline") {
            Some(Self::Inline)
        } else if kw_eq(v, "inline-block") {
            Some(Self::InlineBlock)
        } else if kw_eq(v, "flex") {
            Some(Self::Flex)
        } else if kw_eq(v, "inline-flex") {
            Some(Self::InlineFlex)
        } else if kw_eq(v, "grid") {
            Some(Self::Grid)
        } else if kw_eq(v, "inline-grid") {
            Some(Self::InlineGrid)
        } else if kw_eq(v, "table") {
            Some(Self::Table)
        } else if kw_eq(v, "table-row") {
            Some(Self::TableRow)
        } else if kw_eq(v, "table-cell") {
            Some(Self::TableCell)
        } else if kw_eq(v, "contents") {
            Some(Self::Contents)
        } else if kw_eq(v, "flow-root") {
            // flow-root establishes a BFC; closest available analog
            // here is block (no float escaping — forgiving subset).
            Some(Self::Block)
        } else {
            None
        }
    }
}

/// One named grid area parsed from `grid-template-areas`.
#[derive(Debug, Clone, PartialEq)]
pub struct GridArea {
    pub name: String,
    pub col_start: usize,
    pub col_end: usize,
    pub row_start: usize,
    pub row_end: usize,
}

/// Computed style for one element (DATA-MODEL §2, P0 subset).
#[derive(Debug, Clone, PartialEq)]
pub struct ComputedStyle {
    /// `display`.
    pub display: Display,
    /// `color`.
    pub color: Color,
    /// `background-color`.
    pub background_color: Color,
    /// First `url(...)` of `background-image`/`background` (raw
    /// reference, unresolved), if any (CSS Images 3 leg).
    pub background_image_url: Option<String>,
    /// `background-position` x/y offsets in px (for CSS sprite cropping).
    pub background_position_x: f32,
    /// `background-position` y offset in px (for CSS sprite cropping).
    pub background_position_y: f32,
    /// `background-size` first-axis percentage (e.g. `100%` -> `Some(1.0)`).
    pub background_size_pct_w: Option<f32>,
    /// `font-size`.
    pub font_size: f32,
    /// `font-weight` (400 normal, 700 bold typical).
    pub font_weight: u16,
    /// `font-family` raw value.
    pub font_family: String,
    /// `line-height` multiplier (unitless) or px length.
    pub line_height: f32,
    /// `text-align`: left/right/center/justify.
    pub text_align: String,
    /// `visibility`: visible/hidden.
    pub visibility: String,
    /// `pointer-events: none` suppresses hit-testing on this element.
    pub pointer_events_none: bool,
    /// `white-space` (normalized keyword; default `normal`).
    pub white_space: String,
    /// `width`.
    pub width: Length,
    /// `height`.
    pub height: Length,
    /// `margin-top/right/bottom/left`.
    pub margin_top: Length,
    /// Margin right.
    pub margin_right: Length,
    /// Margin bottom.
    pub margin_bottom: Length,
    /// Margin left.
    pub margin_left: Length,
    /// `padding-top/right/bottom/left`.
    pub padding_top: Length,
    /// Padding right.
    pub padding_right: Length,
    /// Padding bottom.
    pub padding_bottom: Length,
    /// Padding left.
    pub padding_left: Length,
    /// `box-sizing`.
    pub box_sizing: BoxSizing,
    /// `float`.
    pub float: Float,
    /// `clear`.
    pub clear: Clear,
    /// `position`.
    pub position: Position,
    /// Relative offsets top/right/bottom/left.
    pub top: Length,
    /// Relative offset right.
    pub right: Length,
    /// Relative offset bottom.
    pub bottom: Length,
    /// Relative offset left.
    pub left: Length,
    /// `flex-direction`.
    pub flex_direction: FlexDirection,
    /// `flex-wrap`.
    pub flex_wrap: FlexWrap,
    /// `justify-content`.
    pub justify_content: JustifyContent,
    /// `align-items`.
    pub align_items: AlignItems,
    pub justify_items: AlignItems,
    /// `align-self`.
    pub align_self: AlignSelf,
    /// `flex-grow`.
    pub flex_grow: f32,
    /// `flex-shrink`.
    pub flex_shrink: f32,
    /// `flex-basis`.
    pub flex_basis: Length,
    /// Border widths top/right/bottom/left (0 = no border).
    pub border_width: [Length; 4],
    /// Border styles top/right/bottom/left.
    pub border_style: [BorderStyle; 4],
    /// Border colors top/right/bottom/left (`None` = currentColor).
    pub border_color: [Option<Color>; 4],
    /// `opacity` (0.0–1.0).
    pub opacity: f32,
    /// `box-shadow` (outer, single shadow P0).
    pub box_shadow: Option<BoxShadow>,
    /// `transform` list (A9); empty = none.
    pub transform: TransformList,
    /// `transform-origin` fractions (default 0.5,0.5).
    pub transform_origin: (f32, f32),
    /// `transition` list (A9).
    pub transitions: Vec<Transition>,
    /// `animation` (A9).
    pub animation: Option<AnimationSpec>,
    /// `direction` (G4, inherited).
    pub direction: Direction,
    /// `unicode-bidi` raw (G4-lite; stored, bidi-lite only).
    pub unicode_bidi: String,
    /// `min-width` / `max-width` / `min-height` / `max-height`.
    pub min_width: Length,
    pub max_width: Length,
    pub min_height: Length,
    pub max_height: Length,
    /// Flex/grid `row-gap` and `column-gap`.
    pub row_gap: Length,
    pub column_gap: Length,
    /// `border-radius` (uniform px approximation).
    pub border_radius: f32,
    /// Whether `overflow` clips descendants (`hidden`/`clip`/`scroll`/`auto`).
    pub overflow_hidden: bool,
    /// True when `clip`/`clip-path` fully clips the element's own
    /// box (the sr-only idiom: `clip: rect(0,0,0,0)` /
    /// `clip-path: inset(50%)`): no descendant text paints.
    /// Non-inherited; only fully-clipping values set it.
    pub clip_hidden: bool,
    /// `text-indent` (inherited; strongly negative values hide text).
    pub text_indent: Length,
    /// Visual `text-decoration: underline`.
    pub underline: bool,
    /// Visual `text-decoration: line-through`.
    pub line_through: bool,
    /// `z-index` stacking order (`None` = auto / 0).
    pub z_index: Option<i32>,
    /// Column count parsed from `grid-template-columns` (0 = auto).
    pub grid_columns: usize,
    /// Parsed track sizing definitions for `grid-template-columns`.
    pub grid_template_columns: Vec<GridTrack>,
    /// `grid-column-start` line (1-based, negative from end).
    pub grid_column_start: Option<i32>,
    /// `grid-column-end` line (1-based, negative from end).
    pub grid_column_end: Option<i32>,
    /// `grid-column: span N` item span.
    pub grid_column_span: Option<i32>,
    /// Named `grid-column-start` / `grid-column-end` (area refs).
    pub grid_column_start_name: Option<String>,
    pub grid_column_end_name: Option<String>,
    /// Parsed `grid-template-areas` rectangles.
    pub grid_template_areas: Vec<GridArea>,
    /// CSS `aspect-ratio` (`width / height`), if explicitly set.
    pub aspect_ratio: Option<f32>,
}

/// One parsed track entry from `grid-template-columns`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GridTrack {
    /// `auto` / `min-content` / `max-content` / `fit-content(...)`.
    Auto,
    /// Fixed length (`px`, `rem`, `em`, etc.).
    Fixed(Length),
    /// Flexible fraction (`<N>fr`).
    Fr(f32),
}

/// Default UA display per tag (very small P0 table).
pub fn ua_display(tag: &str) -> Display {
    if kw_matches(
        tag,
        &[
            "head", "title", "meta", "link", "base", "script", "style", "template", "defs",
            "clippath", "mask", "symbol", "datalist",
        ],
    ) {
        return Display::None;
    }
    if kw_eq(tag, "svg") {
        return Display::InlineBlock;
    }
    if kw_matches(tag, &["table", "thead", "tbody", "tfoot"]) {
        return Display::Table;
    }
    if kw_eq(tag, "tr") {
        return Display::TableRow;
    }
    if kw_matches(tag, &["td", "th"]) {
        return Display::TableCell;
    }
    if kw_matches(
        tag,
        &[
            "html",
            "body",
            "div",
            "center",
            "p",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "ul",
            "ol",
            "li",
            "dl",
            "dt",
            "dd",
            "section",
            "article",
            "aside",
            "header",
            "footer",
            "main",
            "nav",
            "blockquote",
            "pre",
            "form",
            "fieldset",
            "figure",
            "figcaption",
            "details",
            "summary",
            "dialog",
            "caption",
            "address",
            "hgroup",
            "search",
            "menu",
            "noscript",
            "hr",
        ],
    ) {
        return Display::Block;
    }
    if kw_matches(tag, &["button", "input", "select", "textarea", "img"]) {
        return Display::InlineBlock;
    }
    Display::Inline
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            color: Color::rgb(0, 0, 0),
            background_color: Color {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            background_image_url: None,
            background_position_x: 0.0,
            background_position_y: 0.0,
            background_size_pct_w: None,
            font_size: 16.0,
            font_weight: 400,
            font_family: String::new(),
            line_height: 1.2,
            text_align: "left".to_string(),
            visibility: "visible".to_string(),
            pointer_events_none: false,
            white_space: "normal".to_string(),
            width: Length::Auto,
            height: Length::Auto,
            margin_top: Length::Px(0.0),
            margin_right: Length::Px(0.0),
            margin_bottom: Length::Px(0.0),
            margin_left: Length::Px(0.0),
            padding_top: Length::Px(0.0),
            padding_right: Length::Px(0.0),
            padding_bottom: Length::Px(0.0),
            padding_left: Length::Px(0.0),
            box_sizing: BoxSizing::ContentBox,
            float: Float::None,
            clear: Clear::None,
            position: Position::Static,
            top: Length::Auto,
            right: Length::Auto,
            bottom: Length::Auto,
            left: Length::Auto,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            justify_items: AlignItems::Stretch,
            align_self: AlignSelf::Auto,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Length::Auto,
            border_width: [Length::Px(0.0); 4],
            border_style: [BorderStyle::None; 4],
            border_color: [None; 4],
            opacity: 1.0,
            box_shadow: None,
            transform: TransformList::default(),
            transform_origin: (0.5, 0.5),
            transitions: Vec::new(),
            animation: None,
            direction: Direction::Ltr,
            unicode_bidi: "normal".to_string(),
            min_width: Length::Auto,
            max_width: Length::NoneKw,
            min_height: Length::Auto,
            max_height: Length::NoneKw,
            row_gap: Length::Px(0.0),
            column_gap: Length::Px(0.0),
            border_radius: 0.0,
            overflow_hidden: false,
            clip_hidden: false,
            text_indent: Length::Px(0.0),
            underline: false,
            line_through: false,
            z_index: None,
            grid_columns: 0,
            grid_template_columns: Vec::new(),
            grid_column_start: None,
            grid_column_end: None,
            grid_column_span: None,
            grid_column_start_name: None,
            grid_column_end_name: None,
            grid_template_areas: Vec::new(),
            aspect_ratio: None,
        }
    }
}

/// Parse a named/hex/rgb/hsl color (subset). `None` = unparseable.
pub fn parse_color(value: &str) -> Option<Color> {
    let v = value.trim();
    if let Some(hex) = v.strip_prefix('#') {
        let h = hex.trim();
        let parse_pair = |s: &str| u8::from_str_radix(s, 16).ok();
        return match h.len() {
            3 => {
                let r = parse_pair(&h[0..1])? * 17;
                let g = parse_pair(&h[1..2])? * 17;
                let b = parse_pair(&h[2..3])? * 17;
                Some(Color::rgb(r, g, b))
            }
            4 => {
                let r = parse_pair(&h[0..1])? * 17;
                let g = parse_pair(&h[1..2])? * 17;
                let b = parse_pair(&h[2..3])? * 17;
                let a = parse_pair(&h[3..4])? * 17;
                Some(Color { r, g, b, a })
            }
            6 => {
                let r = parse_pair(&h[0..2])?;
                let g = parse_pair(&h[2..4])?;
                let b = parse_pair(&h[4..6])?;
                Some(Color::rgb(r, g, b))
            }
            8 => {
                let r = parse_pair(&h[0..2])?;
                let g = parse_pair(&h[2..4])?;
                let b = parse_pair(&h[4..6])?;
                let a = parse_pair(&h[6..8])?;
                Some(Color { r, g, b, a })
            }
            _ => None,
        };
    }
    if let Some(inner) = strip_ascii_case_insensitive_prefix(v, "rgb(")
        .or_else(|| strip_ascii_case_insensitive_prefix(v, "rgba("))
        .and_then(|s| s.strip_suffix(')'))
    {
        if inner.contains(',') {
            let mut it = inner.split(',').map(str::trim);
            let p0 = it.next()?;
            let p1 = it.next()?;
            let p2 = it.next()?;
            let p3 = it.next();
            if it.next().is_some() {
                return None;
            }
            let ch = [parse_channel(p0)?, parse_channel(p1)?, parse_channel(p2)?];
            let a = if let Some(ap) = p3 {
                let alpha = parse_alpha(ap)?;
                (alpha * 255.0).round() as u8
            } else {
                255
            };
            return Some(Color {
                r: ch[0],
                g: ch[1],
                b: ch[2],
                a,
            });
        }
        // CSS Color 4 space-separated: `rgb(240 246 252)` / `rgb(240 246 252 / 0.8)`.
        let (rgb_part, alpha_part) = match inner.split_once('/') {
            Some((l, r)) => (l, Some(r.trim())),
            None => (inner, None),
        };
        let mut it = rgb_part.split_whitespace();
        let (Some(p0), Some(p1), Some(p2), None) = (it.next(), it.next(), it.next(), it.next())
        else {
            return None;
        };
        let ch = [parse_channel(p0)?, parse_channel(p1)?, parse_channel(p2)?];
        let a = if let Some(ap) = alpha_part {
            (parse_alpha(ap)? * 255.0).round() as u8
        } else {
            255
        };
        return Some(Color {
            r: ch[0],
            g: ch[1],
            b: ch[2],
            a,
        });
    }
    if let Some(inner) = strip_ascii_case_insensitive_prefix(v, "hsl(")
        .or_else(|| strip_ascii_case_insensitive_prefix(v, "hsla("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let (hsl_part, alpha_part) = if inner.contains(',') {
            let mut it = inner.split(',').map(str::trim);
            let p0 = it.next()?;
            let p1 = it.next()?;
            let p2 = it.next()?;
            let p3 = it.next();
            if it.next().is_some() {
                return None;
            }
            let h: f32 = p0.parse().ok()?;
            let s: f32 = p1.trim_end_matches('%').parse::<f32>().ok()? / 100.0;
            let l: f32 = p2.trim_end_matches('%').parse::<f32>().ok()? / 100.0;
            let mut c = hsl_to_rgb(h, s, l);
            if let Some(ap) = p3 {
                c.a = (parse_alpha(ap)? * 255.0).round() as u8;
            }
            return Some(c);
        } else {
            match inner.split_once('/') {
                Some((l, r)) => (l, Some(r.trim())),
                None => (inner, None),
            }
        };
        let mut it = hsl_part.split_whitespace();
        let (Some(p0), Some(p1), Some(p2), None) = (it.next(), it.next(), it.next(), it.next())
        else {
            return None;
        };
        let h: f32 = p0.trim_end_matches("deg").parse().ok()?;
        let s: f32 = p1.trim_end_matches('%').parse::<f32>().ok()? / 100.0;
        let l: f32 = p2.trim_end_matches('%').parse::<f32>().ok()? / 100.0;
        let mut c = hsl_to_rgb(h, s, l);
        if let Some(ap) = alpha_part {
            c.a = (parse_alpha(ap)? * 255.0).round() as u8;
        }
        return Some(c);
    }
    if let Some(c) = parse_oklch_lab(v) {
        return Some(c);
    }
    if let Some(c) = parse_color_mix(v) {
        return Some(c);
    }
    if let Some(inner) =
        strip_ascii_case_insensitive_prefix(v, "light-dark(").and_then(|s| s.strip_suffix(')'))
    {
        let mut depth = 0i32;
        for (idx, ch) in inner.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => depth = (depth - 1).max(0),
                ',' if depth == 0 => {
                    return parse_color(&inner[..idx]);
                }
                _ => {}
            }
        }
        return None;
    }
    named_color(v)
}

/// Parse CSS Color 5 `color-mix(in <space>, <c1> [<p1>%], <c2> [<p2>%])`.
/// Interpolates with premultiplied alpha so mixing against `transparent`
/// yields the exact expected translucent tint (e.g. StyleX borders).
fn parse_color_mix(v: &str) -> Option<Color> {
    let inner = strip_ascii_case_insensitive_prefix(v, "color-mix(")?.strip_suffix(')')?;
    let mut parts = Vec::with_capacity(3);
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in inner.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(inner[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(inner[start..].trim());
    if parts.len() != 3 {
        return None;
    }
    let space = parts[0].trim();
    strip_ascii_case_insensitive_prefix(space, "in ")?;
    let parse_stop = |raw: &str| -> Option<(Color, Option<f32>)> {
        let toks = split_top_level_whitespace(raw);
        match toks.as_slice() {
            [c] => Some((parse_color(c)?, None)),
            [a, b] => {
                if let Some(p) = a.strip_suffix('%') {
                    let pct = p.trim().parse::<f32>().ok()?.clamp(0.0, 100.0) / 100.0;
                    Some((parse_color(b)?, Some(pct)))
                } else if let Some(p) = b.strip_suffix('%') {
                    let pct = p.trim().parse::<f32>().ok()?.clamp(0.0, 100.0) / 100.0;
                    Some((parse_color(a)?, Some(pct)))
                } else {
                    None
                }
            }
            _ => None,
        }
    };
    let (c1, p1_opt) = parse_stop(parts[1])?;
    let (c2, p2_opt) = parse_stop(parts[2])?;
    let (p1, p2) = match (p1_opt, p2_opt) {
        (None, None) => (0.5, 0.5),
        (Some(a), None) => (a, (1.0 - a).max(0.0)),
        (None, Some(b)) => ((1.0 - b).max(0.0), b),
        (Some(a), Some(b)) => (a, b),
    };
    let sum = p1 + p2;
    if sum <= 0.0 {
        return None;
    }
    let (w1, w2, alpha_mult) = if sum < 1.0 {
        (p1 / sum, p2 / sum, sum)
    } else {
        (p1 / sum, p2 / sum, 1.0)
    };
    let a1 = c1.a as f32 / 255.0;
    let a2 = c2.a as f32 / 255.0;
    let a_pre = (a1 * w1 + a2 * w2).clamp(0.0, 1.0);
    let (r, g, b) = if a_pre > 0.0 {
        let r_p = (c1.r as f32 * a1 * w1 + c2.r as f32 * a2 * w2) / a_pre;
        let g_p = (c1.g as f32 * a1 * w1 + c2.g as f32 * a2 * w2) / a_pre;
        let b_p = (c1.b as f32 * a1 * w1 + c2.b as f32 * a2 * w2) / a_pre;
        (
            r_p.round().clamp(0.0, 255.0) as u8,
            g_p.round().clamp(0.0, 255.0) as u8,
            b_p.round().clamp(0.0, 255.0) as u8,
        )
    } else {
        (0, 0, 0)
    };
    let a = (a_pre * alpha_mult * 255.0).round().clamp(0.0, 255.0) as u8;
    Some(Color { r, g, b, a })
}

/// Parse `oklch()/oklab()/lab()/lch()` (CSS Color 4 subsets with
/// space-separated components and optional `/ alpha`) into sRGB,
/// gamma-encoded like the reference conversions:
/// oklab -> lms (cbrt) -> linear sRGB -> gamma; lab/lch go through
/// XYZ D65 -> linear sRGB -> gamma. Out-of-gamut clamps (forgiving).
fn parse_oklch_lab(v: &str) -> Option<Color> {
    let lower = v;
    let (kind, inner) = if let Some(i) = strip_ascii_case_insensitive_prefix(lower, "oklch(") {
        ("oklch", i.strip_suffix(')')?)
    } else if let Some(i) = strip_ascii_case_insensitive_prefix(lower, "oklab(") {
        ("oklab", i.strip_suffix(')')?)
    } else if let Some(i) = strip_ascii_case_insensitive_prefix(lower, "lab(") {
        ("lab", i.strip_suffix(')')?)
    } else if let Some(i) = strip_ascii_case_insensitive_prefix(lower, "lch(") {
        ("lch", i.strip_suffix(')')?)
    } else {
        return None;
    };
    let (main, alpha) = match inner.split_once('/') {
        Some((l, r)) => (l.trim(), Some(r.trim())),
        None => (inner.trim(), None),
    };
    let mut it = main.split_whitespace();
    let a_raw = it.next()?;
    let a: f32 = if let Some(pct) = a_raw.strip_suffix('%') {
        pct.parse::<f32>().ok()? / 100.0
    } else {
        a_raw.parse().ok()?
    };
    let b: f32 = it.next()?.parse().ok()?;
    let cthird = it.next()?;
    if it.next().is_some() {
        return None;
    }
    let alpha8 = match alpha {
        Some(ap) => (parse_alpha(ap)? * 255.0).round() as u8,
        None => 255,
    };
    let to8 = |x: f32| -> u8 { (x.clamp(0.0, 1.0) * 255.0).round() as u8 };
    let gamma = |lin: f32| -> f32 {
        if lin <= 0.0031308 {
            12.92 * lin
        } else {
            1.055 * lin.powf(1.0 / 2.4) - 0.055
        }
    };
    let lin_to_color = |r: f32, g: f32, b: f32| Color {
        r: to8(gamma(r)),
        g: to8(gamma(g)),
        b: to8(gamma(b)),
        a: alpha8,
    };
    match kind {
        "oklch" | "oklab" => {
            let (l_val, ca, cb) = if kind == "oklch" {
                // Components: L C H — chroma is the 2nd component
                // (parsed into `b`), hue the 3rd (`cthrid`).
                let chroma: f32 = b;
                let hue_deg: f32 = cthird.trim_end_matches("deg").parse().ok().unwrap_or(0.0);
                let hr = hue_deg.to_radians();
                (a, chroma * hr.cos(), chroma * hr.sin())
            } else {
                let c2: f32 = cthird.parse().ok()?;
                (a, b, c2)
            };
            let l = l_val;
            let l_ = l + 0.396_337_8 * ca + 0.215_803_8 * cb;
            let m_ = l - 0.105_561_35 * ca - 0.063_854_17 * cb;
            let s_ = l - 0.089_484_18 * ca - 1.291_485_5 * cb;
            let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
            let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3;
            let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3;
            let bl = -0.004_196_09 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
            Some(lin_to_color(r, g, bl))
        }
        "lab" | "lch" => {
            // L: percent form was normalized to 0-1 above; lab scale
            // is 0-100. Plain numbers >1 are already on 0-100 scale.
            let lp = if a <= 1.0 { a * 100.0 } else { a };
            let (la, lb) = if kind == "lch" {
                let chroma: f32 = b;
                let hue_deg: f32 = cthird.trim_end_matches("deg").parse().ok().unwrap_or(0.0);
                let hr = hue_deg.to_radians();
                (chroma * hr.cos(), chroma * hr.sin())
            } else {
                let c2: f32 = cthird.parse().ok()?;
                (b, c2)
            };
            let fy = (lp + 16.0) / 116.0;
            let fx = fy + la / 500.0;
            let fz = fy - lb / 200.0;
            let f = |t: f32| -> f32 {
                if t > 6.0 / 29.0 {
                    t * t * t
                } else {
                    3.0 * (6.0 / 29.0) * (6.0 / 29.0) * (t - 16.0 / 116.0)
                }
            };
            // D65 white point.
            let (xn, yn, zn) = (0.950_47f32, 1.0f32, 1.088_83f32);
            let (x, y, z) = (xn * f(fx), yn * f(fy), zn * f(fz));
            let r = 3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z;
            let g = -0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z;
            let bl = 0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z;
            Some(lin_to_color(r, g, bl))
        }
        _ => None,
    }
    .map(|mut c: Color| {
        c.a = alpha8;
        c
    })
}

fn parse_alpha(p: &str) -> Option<f32> {
    if let Some(pct) = p.strip_suffix('%') {
        Some((pct.parse::<f32>().ok()? / 100.0).clamp(0.0, 1.0))
    } else {
        Some(p.parse::<f32>().ok()?.clamp(0.0, 1.0))
    }
}

fn parse_channel(p: &str) -> Option<u8> {
    if let Some(pct) = p.strip_suffix('%') {
        let v: f32 = pct.parse().ok()?;
        Some((v.clamp(0.0, 100.0) * 255.0 / 100.0).round() as u8)
    } else {
        let v: i32 = p.parse().ok()?;
        Some(v.clamp(0, 255) as u8)
    }
}

fn hsl_to_rgb(h_deg: f32, s: f32, l: f32) -> Color {
    let h = (h_deg.rem_euclid(360.0)) / 60.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = if h < 1.0 {
        (c, x, 0.0)
    } else if h < 2.0 {
        (x, c, 0.0)
    } else if h < 3.0 {
        (0.0, c, x)
    } else if h < 4.0 {
        (0.0, x, c)
    } else if h < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let to = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    Color::rgb(to(r), to(g), to(b))
}

fn named_color(v: &str) -> Option<Color> {
    let rgb = if kw_eq(v, "black") {
        (0, 0, 0)
    } else if kw_eq(v, "white") {
        (255, 255, 255)
    } else if kw_eq(v, "red") {
        (255, 0, 0)
    } else if kw_eq(v, "green") {
        (0, 128, 0)
    } else if kw_eq(v, "blue") {
        (0, 0, 255)
    } else if kw_eq(v, "yellow") {
        (255, 255, 0)
    } else if kw_eq(v, "cyan") || kw_eq(v, "aqua") {
        (0, 255, 255)
    } else if kw_eq(v, "magenta") || kw_eq(v, "fuchsia") {
        (255, 0, 255)
    } else if kw_eq(v, "gray") || kw_eq(v, "grey") {
        (128, 128, 128)
    } else if kw_eq(v, "silver") {
        (192, 192, 192)
    } else if kw_eq(v, "maroon") {
        (128, 0, 0)
    } else if kw_eq(v, "olive") {
        (128, 128, 0)
    } else if kw_eq(v, "lime") {
        (0, 255, 0)
    } else if kw_eq(v, "teal") {
        (0, 128, 128)
    } else if kw_eq(v, "navy") {
        (0, 0, 128)
    } else if kw_eq(v, "purple") {
        (128, 0, 128)
    } else if kw_eq(v, "orange") {
        (255, 165, 0)
    } else if kw_eq(v, "pink") {
        (255, 192, 203)
    } else if kw_eq(v, "brown") {
        (165, 42, 42)
    } else if kw_eq(v, "slate") || kw_eq(v, "gray-500") {
        (100, 116, 139)
    } else if kw_eq(v, "darkgray") || kw_eq(v, "darkgrey") {
        (169, 169, 169)
    } else if kw_eq(v, "lightgray") || kw_eq(v, "lightgrey") {
        (211, 211, 211)
    } else if kw_eq(v, "dimgray") || kw_eq(v, "dimgrey") {
        (105, 105, 105)
    } else if kw_eq(v, "gold") {
        (255, 215, 0)
    } else if kw_eq(v, "violet") {
        (238, 130, 238)
    } else if kw_eq(v, "indigo") {
        (75, 0, 130)
    } else if kw_eq(v, "coral") {
        (255, 127, 80)
    } else if kw_eq(v, "salmon") {
        (250, 128, 114)
    } else if kw_eq(v, "khaki") {
        (240, 230, 140)
    } else if kw_eq(v, "beige") {
        (245, 245, 220)
    } else if kw_eq(v, "ivory") {
        (255, 255, 240)
    } else if kw_eq(v, "crimson") {
        (220, 20, 60)
    } else if kw_eq(v, "tomato") {
        (255, 99, 71)
    } else if kw_eq(v, "transparent") {
        return Some(Color {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        });
    } else {
        return None;
    };
    let (r, g, b) = rgb;
    Some(Color::rgb(r, g, b))
}

thread_local! {
    /// `(viewport_height, viewport_width)` used when resolving `calc()`
    /// expressions whose terms contain `vw`/`vh` units. Set by
    /// `compute_styles_with_viewport`; direct callers/tests keep the
    /// historical 1280x800 reference viewport.
    static CALC_VIEWPORT: std::cell::Cell<(f32, f32)> =
        const { std::cell::Cell::new((800.0, 1280.0)) };
}

fn calc_viewport() -> (f32, f32) {
    CALC_VIEWPORT.with(|c| c.get())
}

/// Parse a length (`px/em/rem/%/vw/vh`, bare `0`, `auto`, `none`).
pub fn parse_length(value: &str) -> Option<Length> {
    let v = value.trim();
    if kw_eq(v, "auto") {
        return Some(Length::Auto);
    }
    if kw_eq(v, "none") {
        return Some(Length::NoneKw);
    }
    if kw_eq(v, "fit-content") || v.to_ascii_lowercase().starts_with("fit-content(") {
        return Some(Length::FitContent);
    }
    if kw_eq(v, "min-content") {
        return Some(Length::MinContent);
    }
    if kw_eq(v, "max-content") {
        return Some(Length::MaxContent);
    }
    if v.len() > 6 && v[..5].eq_ignore_ascii_case("calc(") && v.ends_with(')') {
        let (vh, vw) = calc_viewport();
        let px = eval_calc_px(&v[5..v.len() - 1], 16.0, vh, vw)?;
        return Some(Length::Px(px));
    }
    let (num, unit) = split_number_unit(v)?;
    let n: f32 = num.parse().ok()?;
    if unit.eq_ignore_ascii_case("px") || unit.is_empty() {
        Some(Length::Px(n))
    } else if unit.eq_ignore_ascii_case("em") {
        Some(Length::Em(n))
    } else if unit.eq_ignore_ascii_case("rem") {
        Some(Length::Rem(n))
    } else if unit == "%" {
        Some(Length::Percent(n))
    } else if unit.eq_ignore_ascii_case("vw")
        || unit.eq_ignore_ascii_case("dvw")
        || unit.eq_ignore_ascii_case("svw")
        || unit.eq_ignore_ascii_case("lvw")
    {
        Some(Length::Vw(n))
    } else if unit.eq_ignore_ascii_case("vh")
        || unit.eq_ignore_ascii_case("dvh")
        || unit.eq_ignore_ascii_case("svh")
        || unit.eq_ignore_ascii_case("lvh")
    {
        Some(Length::Vh(n))
    } else {
        None
    }
}

/// Minimal recursive-descent CSS `calc()` evaluator resolving to px.
fn eval_calc_px(expr: &str, font_size: f32, vh: f32, vw: f32) -> Option<f32> {
    struct P<'a> {
        b: &'a [u8],
        s: &'a str,
        i: usize,
        fs: f32,
        vh: f32,
        vw: f32,
        depth: u8,
    }
    impl<'a> P<'a> {
        fn ws(&mut self) {
            while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
        }
        fn parse_expr(&mut self) -> Option<f32> {
            let mut val = self.parse_term()?;
            loop {
                self.ws();
                let op = self.b.get(self.i).copied();
                match op {
                    Some(b'+') => {
                        self.i += 1;
                        val += self.parse_term()?;
                    }
                    Some(b'-') => {
                        self.i += 1;
                        val -= self.parse_term()?;
                    }
                    _ => break,
                }
            }
            if val.is_finite() {
                Some(val)
            } else {
                None
            }
        }
        fn parse_term(&mut self) -> Option<f32> {
            let mut val = self.parse_factor()?;
            loop {
                self.ws();
                match self.b.get(self.i).copied() {
                    Some(b'*') => {
                        self.i += 1;
                        val *= self.parse_factor()?;
                    }
                    Some(b'/') => {
                        self.i += 1;
                        let d = self.parse_factor()?;
                        if d == 0.0 {
                            return None;
                        }
                        val /= d;
                    }
                    _ => break,
                }
            }
            Some(val)
        }
        fn parse_factor(&mut self) -> Option<f32> {
            self.ws();
            if self.depth > 12 {
                return None;
            }
            if self.b.get(self.i) == Some(&b'(') {
                self.i += 1;
                self.depth += 1;
                let v = self.parse_expr()?;
                self.depth -= 1;
                self.ws();
                if self.b.get(self.i) == Some(&b')') {
                    self.i += 1;
                }
                return Some(v);
            }
            let start = self.i;
            if self.b.get(self.i).is_some_and(|c| *c == b'-' || *c == b'+') {
                self.i += 1;
            }
            while self
                .b
                .get(self.i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'.' || *c == b'%')
            {
                self.i += 1;
            }
            if self.i == start {
                return None;
            }
            let tok = &self.s[start..self.i];
            let (num, unit) = split_number_unit(tok)?;
            let n: f32 = num.parse().ok()?;
            let px = if unit.is_empty() || unit.eq_ignore_ascii_case("px") {
                n
            } else if unit.eq_ignore_ascii_case("em") {
                n * self.fs
            } else if unit.eq_ignore_ascii_case("rem") {
                n * 16.0
            } else if unit.eq_ignore_ascii_case("vw") {
                n * self.vw / 100.0
            } else if unit.eq_ignore_ascii_case("vh") {
                n * self.vh / 100.0
            } else {
                return None;
            };
            Some(px)
        }
    }
    let mut p = P {
        b: expr.as_bytes(),
        s: expr,
        i: 0,
        fs: font_size,
        vh,
        vw,
        depth: 0,
    };
    let out = p.parse_expr()?;
    p.ws();
    if p.i == p.b.len() && out.is_finite() {
        Some(out)
    } else {
        None
    }
}

fn split_number_unit(v: &str) -> Option<(&str, &str)> {
    let bytes = v.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
        i += 1;
    }
    let mut seen_digit = false;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
        if bytes[i].is_ascii_digit() {
            seen_digit = true;
        }
        i += 1;
    }
    if !seen_digit {
        return None;
    }
    Some((&v[..i], &v[i..]))
}

/// Expand `margin`/`padding` (1–4 values) into TRBL declarations.
pub fn expand_box_shorthand(property: &str, value: &str, important: bool) -> Vec<Declaration> {
    // Speedup (lane 22): parse the 1–4 lengths into a fixed array
    // instead of two collecting Vecs (parts + vals); any unparseable
    // token or a count outside 1..=4 still drops the declaration.
    let mut vals = [Length::Px(0.0); 4];
    let mut count = 0usize;
    for part in value.split_whitespace() {
        if count >= 4 {
            return Vec::new();
        }
        let Some(len) = parse_length(part) else {
            return Vec::new();
        };
        vals[count] = len;
        count += 1;
    }
    if count == 0 {
        return Vec::new();
    }
    let (t, r, b, l) = match count {
        1 => (vals[0], vals[0], vals[0], vals[0]),
        2 => (vals[0], vals[1], vals[0], vals[1]),
        3 => (vals[0], vals[1], vals[2], vals[1]),
        _ => (vals[0], vals[1], vals[2], vals[3]),
    };
    let fmt = |len: Length| match len {
        Length::Px(v) => format!("{v}px"),
        Length::Em(v) => format!("{v}em"),
        Length::Rem(v) => format!("{v}rem"),
        Length::Percent(v) => format!("{v}%"),
        Length::Vw(v) => format!("{v}vw"),
        Length::Vh(v) => format!("{v}vh"),
        Length::Auto => "auto".to_string(),
        Length::NoneKw => "none".to_string(),
        Length::FitContent => "fit-content".to_string(),
        Length::MinContent => "min-content".to_string(),
        Length::MaxContent => "max-content".to_string(),
    };
    vec![
        Declaration {
            property: format!("{property}-top"),
            value: fmt(t),
            important,
        },
        Declaration {
            property: format!("{property}-right"),
            value: fmt(r),
            important,
        },
        Declaration {
            property: format!("{property}-bottom"),
            value: fmt(b),
            important,
        },
        Declaration {
            property: format!("{property}-left"),
            value: fmt(l),
            important,
        },
    ]
}

/// Expand a logical box shorthand (`margin-inline`, `padding-block`, …)
/// into its two longhands (`-start`/`-end`); 1 value sets both, 2 values
/// set start then end. Anything else expands to nothing (bad decl dropped).
pub fn expand_logical_box_shorthand(
    property: &str,
    value: &str,
    important: bool,
) -> Vec<Declaration> {
    // Speedup (lane 22): fixed-array parse, no collecting Vecs (same
    // shape as `expand_box_shorthand`); bad/>2-value decls drop.
    let mut vals = [Length::Px(0.0); 2];
    let mut count = 0usize;
    for part in value.split_whitespace() {
        if count >= 2 {
            return Vec::new();
        }
        let Some(len) = parse_length(part) else {
            return Vec::new();
        };
        vals[count] = len;
        count += 1;
    }
    if count == 0 {
        return Vec::new();
    }
    let (start, end) = if count == 1 {
        (vals[0], vals[0])
    } else {
        (vals[0], vals[1])
    };
    vec![
        Declaration {
            property: format!("{property}-start"),
            value: format_length(start),
            important,
        },
        Declaration {
            property: format!("{property}-end"),
            value: format_length(end),
            important,
        },
    ]
}

/// Physical `(box, side)` a logical longhand maps to under `direction`
/// (horizontal writing mode, the only mode this engine lays out):
/// `inline-start` is left under ltr / right under rtl, `inline-end` the
/// opposite; `block-start`/`block-end` are top/bottom regardless.
/// Returns `None` for non-logical properties or unsupported boxes.
fn logical_physical(property: &str, direction: Direction) -> Option<(&'static str, &'static str)> {
    // Border longhands are `border-{logical}-{width,style,color}` (and
    // the `border-{logical}` shorthand's expanded form), where the
    // logical side is NOT the suffix — e.g. `border-inline-start-width`.
    if let Some(rest) = property.strip_prefix("border-") {
        for logical in ["inline-start", "inline-end", "block-start", "block-end"] {
            let prefix: &'static str = if rest == logical {
                "border"
            } else if let Some(kind) = rest.strip_prefix(logical).and_then(|r| r.strip_prefix('-'))
            {
                match kind {
                    "width" => "border-width",
                    "style" => "border-style",
                    "color" => "border-color",
                    _ => continue,
                }
            } else {
                continue;
            };
            let side: &'static str = match logical {
                "block-start" => "top",
                "block-end" => "bottom",
                "inline-start" => {
                    if direction == Direction::Rtl {
                        "right"
                    } else {
                        "left"
                    }
                }
                _ => {
                    if direction == Direction::Rtl {
                        "left"
                    } else {
                        "right"
                    }
                }
            };
            return Some((prefix, side));
        }
        return None;
    }
    let (prefix, logical) = if let Some(p) = property.strip_suffix("-inline-start") {
        (p, "inline-start")
    } else if let Some(p) = property.strip_suffix("-inline-end") {
        (p, "inline-end")
    } else if let Some(p) = property.strip_suffix("-block-start") {
        (p, "block-start")
    } else if let Some(p) = property.strip_suffix("-block-end") {
        (p, "block-end")
    } else {
        return None;
    };
    let prefix: &'static str = match prefix {
        "margin" => "margin",
        "padding" => "padding",
        "inset" => "inset",
        "border" => "border",
        "border-width" => "border-width",
        "border-style" => "border-style",
        "border-color" => "border-color",
        _ => return None,
    };
    let side: &'static str = match logical {
        "block-start" => "top",
        "block-end" => "bottom",
        "inline-start" => {
            if direction == Direction::Rtl {
                "right"
            } else {
                "left"
            }
        }
        _ => {
            if direction == Direction::Rtl {
                "left"
            } else {
                "right"
            }
        }
    };
    Some((prefix, side))
}

/// Strip CSS comments `/* ... */` (unterminated → drop to EOF).
/// String-aware (GitHub/Primer fidelity): `/*` inside a quoted string
/// (e.g. `content:"/*"`, data-URI payloads) must NOT start a comment,
/// or everything to the next `*/` — potentially megabytes of later
/// rules, including closed-dropdown visibility rules — is silently
/// dropped. Quotes/escapes are tracked; comment bodies are skipped
/// without string tracking (CSS comments do not nest strings).
fn strip_comments(css: &str) -> String {
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut seg_start = 0usize;
    let mut i = 0usize;
    let mut in_str: u8 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str != 0 {
            if b == b'\\' {
                i += 1;
            } else if b == in_str {
                in_str = 0;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_str = b;
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            out.push_str(&css[seg_start..i]);
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            seg_start = i;
            continue;
        }
        i += 1;
    }
    out.push_str(&css[seg_start..]);
    out
}

/// Advance `i` past a CSS string starting at the quote byte at `i`
/// (backslash escapes honored). Returns the index just past the
/// closing quote (or EOF for an unterminated string).
fn skip_css_string(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    i
}

/// Advance byte index `i` in `s` past Unicode whitespace (the same
/// `char::is_whitespace` predicate the old `Vec<char>` stylesheet /
/// keyframes scans used), staying on char boundaries. Allocation-free;
/// production callers only land `i` on boundaries (scans stop at ASCII
/// delimiters or EOF), and the first char is decoded only while it is
/// whitespace, so multibyte content is never stepped into.
fn skip_css_ws(s: &str, mut i: usize) -> usize {
    while i < s.len() {
        let c = match s[i..].chars().next() {
            Some(c) => c,
            None => break,
        };
        if c.is_whitespace() {
            i += c.len_utf8();
        } else {
            break;
        }
    }
    i
}

/// Byte offset of a trailing `!important` in `value` (the last
/// occurrence, ASCII-case-insensitive — the same match the old
/// lowercased-copy `rfind` found), or `None`. Allocation-free.
fn find_important_suffix(value: &str) -> Option<usize> {
    const NEEDLE: &[u8] = b"!important";
    let bytes = value.as_bytes();
    if bytes.len() < NEEDLE.len() {
        return None;
    }
    let mut end = bytes.len();
    while end >= NEEDLE.len() {
        let start = end - NEEDLE.len();
        if bytes[start..end].eq_ignore_ascii_case(NEEDLE) {
            return Some(start);
        }
        end -= 1;
    }
    None
}

/// Parse a declaration block (`a: b; c: d !important`) tolerantly.
pub fn parse_declarations(block: &str) -> Vec<Declaration> {
    let mut out = Vec::new();
    for piece in block.split(';') {
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        let Some(colon) = piece.find(':') else {
            continue; // drop bad declaration, keep the rule
        };
        let raw_prop = piece[..colon].trim();
        let property = if raw_prop.starts_with("--") {
            raw_prop.to_owned()
        } else {
            raw_prop.to_ascii_lowercase()
        };
        if property.is_empty() {
            continue;
        }
        // Speedup (lane 22): find a trailing `!important` in the
        // trimmed value slice with an ASCII-case-insensitive backward
        // scan instead of lowercasing the whole value into a second
        // String on every declaration. The owned value is allocated
        // once, directly from the pre-`!` slice (no second
        // trim+to_string copy either).
        let raw_value = piece[colon + 1..].trim();
        let (value_slice, important) = match find_important_suffix(raw_value) {
            Some(pos) => (raw_value[..pos].trim_end(), true),
            None => (raw_value, false),
        };
        let value = value_slice.to_string();
        // Deferred `var()` in shorthands: a shorthand whose value
        // contains `var(...)` cannot be expanded at parse time (the
        // variables resolve per-element in the cascade). Keep the
        // shorthand declaration verbatim (property = shorthand name)
        // and expand it in `compute_styles` after `resolve_css_vars`
        // has run, preserving cascade order by taking the shorthand
        // winner's order for every longhand it produces. Without
        // this, `margin: var(--x)`, `border: 1px solid var(--c)`,
        // `background: var(--bg)` etc. — the dominant Primer/Tailwind
        // idiom — were silently dropped at parse time.
        let is_shorthand = matches!(
            property.as_str(),
            "margin"
                | "padding"
                | "margin-inline"
                | "margin-block"
                | "padding-inline"
                | "padding-block"
                | "inset"
                | "inset-inline"
                | "inset-block"
                | "border"
                | "border-top"
                | "border-right"
                | "border-bottom"
                | "border-left"
                | "border-width"
                | "border-style"
                | "border-color"
                | "border-inline"
                | "border-block"
                | "border-inline-start"
                | "border-inline-end"
                | "border-block-start"
                | "border-block-end"
                | "flex"
                | "flex-flow"
        );
        if is_shorthand && value.contains("var(") {
            out.push(Declaration {
                property,
                value,
                important,
            });
            continue;
        }
        match property.as_str() {
            "margin" | "padding" => {
                out.extend(expand_box_shorthand(&property, &value, important));
            }
            "margin-inline" | "margin-block" | "padding-inline" | "padding-block" => {
                out.extend(expand_logical_box_shorthand(&property, &value, important));
            }
            "inset" => {
                // Physical box shorthand over inset longhands (top/right/
                // bottom/left apply_declaration keys).
                for d in expand_box_shorthand("inset", &value, important) {
                    out.push(Declaration {
                        property: d.property.trim_start_matches("inset-").to_string(),
                        value: d.value,
                        important: d.important,
                    });
                }
            }
            "inset-inline"
            | "inset-block"
            | "border-inline"
            | "border-block"
            | "border-inline-start"
            | "border-inline-end"
            | "border-block-start"
            | "border-block-end" => {
                out.extend(expand_logical_inset_border(&property, &value, important));
            }
            "border" | "border-top" | "border-right" | "border-bottom" | "border-left" => {
                out.extend(expand_border_shorthand(&property, &value, important));
            }
            "border-width" | "border-style" | "border-color" => {
                out.extend(expand_border_sides(&property, &value, important));
            }
            "flex" => {
                out.extend(expand_flex_shorthand(&value, important));
            }
            "flex-flow" => {
                out.extend(expand_flex_flow_shorthand(&value, important));
            }
            _ => out.push(Declaration {
                property,
                value,
                important,
            }),
        }
    }
    out
}

/// Whether `property` is a shorthand expanded by `expand_shorthand`
/// (the deferred-`var()` set kept verbatim at parse time).
fn is_var_shorthand_property(property: &str) -> bool {
    matches!(
        property,
        "margin"
            | "padding"
            | "margin-inline"
            | "margin-block"
            | "padding-inline"
            | "padding-block"
            | "inset"
            | "inset-inline"
            | "inset-block"
            | "border"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-width"
            | "border-style"
            | "border-color"
            | "border-inline"
            | "border-block"
            | "border-inline-start"
            | "border-inline-end"
            | "border-block-start"
            | "border-block-end"
            | "flex"
            | "flex-flow"
    )
}

/// Expand one shorthand declaration into longhands using the same
/// expanders parse-time expansion uses. Unknown properties (or a
/// value with no `var(` left that still fails to parse) expand to
/// nothing — the declaration is dropped, never partially applied.
fn expand_shorthand(property: &str, value: &str, important: bool) -> Vec<Declaration> {
    match property {
        "margin" | "padding" => expand_box_shorthand(property, value, important),
        "margin-inline" | "margin-block" | "padding-inline" | "padding-block" => {
            expand_logical_box_shorthand(property, value, important)
        }
        "inset" => expand_box_shorthand("inset", value, important)
            .into_iter()
            .map(|d| Declaration {
                property: d.property.trim_start_matches("inset-").to_string(),
                value: d.value,
                important: d.important,
            })
            .collect(),
        "inset-inline"
        | "inset-block"
        | "border-inline"
        | "border-block"
        | "border-inline-start"
        | "border-inline-end"
        | "border-block-start"
        | "border-block-end" => expand_logical_inset_border(property, value, important),
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" => {
            expand_border_shorthand(property, value, important)
        }
        "border-width" | "border-style" | "border-color" => {
            expand_border_sides(property, value, important)
        }
        "flex" => expand_flex_shorthand(value, important),
        "flex-flow" => expand_flex_flow_shorthand(value, important),
        _ => Vec::new(),
    }
}

/// Format a parsed color back to a declaration value.
fn format_color(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a)
}

fn parse_border_style(value: &str) -> Option<BorderStyle> {
    if kw_eq(value, "none") || kw_eq(value, "hidden") {
        Some(BorderStyle::None)
    } else if kw_eq(value, "solid") {
        Some(BorderStyle::Solid)
    } else if kw_eq(value, "dashed") {
        Some(BorderStyle::Dashed)
    } else if kw_eq(value, "dotted") {
        Some(BorderStyle::Dotted)
    } else if kw_eq(value, "double") {
        Some(BorderStyle::Double)
    } else {
        None
    }
}

fn parse_border_width(value: &str) -> Option<Length> {
    if kw_eq(value, "thin") {
        Some(Length::Px(1.0))
    } else if kw_eq(value, "medium") {
        Some(Length::Px(3.0))
    } else if kw_eq(value, "thick") {
        Some(Length::Px(5.0))
    } else {
        parse_length(value).filter(|l| {
            !matches!(l, Length::Px(v) | Length::Em(v) | Length::Rem(v) | Length::Percent(v)
                | Length::Vw(v) | Length::Vh(v) if *v < 0.0)
        })
    }
}

fn format_length(len: Length) -> String {
    match len {
        Length::Px(v) => format!("{v}px"),
        Length::Em(v) => format!("{v}em"),
        Length::Rem(v) => format!("{v}rem"),
        Length::Percent(v) => format!("{v}%"),
        Length::Vw(v) => format!("{v}vw"),
        Length::Vh(v) => format!("{v}vh"),
        Length::Auto => "auto".to_string(),
        Length::NoneKw => "none".to_string(),
        Length::FitContent => "fit-content".to_string(),
        Length::MinContent => "min-content".to_string(),
        Length::MaxContent => "max-content".to_string(),
    }
}

/// Split a CSS value on ASCII whitespace outside parentheses so
/// functional colors like `rgba(0, 0, 0, 0.2)` stay intact.
fn split_top_level_whitespace(value: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (i, ch) in value.char_indices() {
        if ch.is_ascii_whitespace() && depth == 0 {
            if let Some(s) = start.take() {
                out.push(&value[s..i]);
            }
            continue;
        }
        if start.is_none() {
            start = Some(i);
        }
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push(&value[s..]);
    }
    out
}

/// Expand `border`, `border-top` etc. into width/style/color declarations.
fn expand_border_shorthand(property: &str, value: &str, important: bool) -> Vec<Declaration> {
    let mut width: Option<Length> = None;
    let mut style: Option<BorderStyle> = None;
    let mut color: Option<Color> = None;
    for token in split_top_level_whitespace(value) {
        // Speedup (lane 22): compare in place instead of allocating a
        // lowercased copy of every token just for this one check.
        if style.is_none() {
            if let Some(s) = parse_border_style(token) {
                style = Some(s);
                continue;
            }
        }
        if width.is_none() {
            if let Some(w) = parse_border_width(token) {
                width = Some(w);
                continue;
            }
        }
        if color.is_none() && !token.eq_ignore_ascii_case("currentcolor") {
            if let Some(c) = parse_color(token) {
                color = Some(c);
            }
        }
    }
    let sides: &[&str] = match property {
        "border" => &["top", "right", "bottom", "left"],
        "border-top" => &["top"],
        "border-right" => &["right"],
        "border-bottom" => &["bottom"],
        _ => &["left"],
    };
    let width_val = format_length(width.unwrap_or(Length::Px(3.0)));
    let style_val = match style.unwrap_or(BorderStyle::None) {
        BorderStyle::None => "none",
        BorderStyle::Solid => "solid",
        BorderStyle::Dashed => "dashed",
        BorderStyle::Dotted => "dotted",
        BorderStyle::Double => "double",
    };
    let color_val = color
        .map(format_color)
        .unwrap_or_else(|| "currentcolor".to_string());
    let mut out = Vec::with_capacity(sides.len() * 3);
    for side in sides {
        out.push(Declaration {
            property: format!("border-{side}-width"),
            value: width_val.clone(),
            important,
        });
        out.push(Declaration {
            property: format!("border-{side}-style"),
            value: style_val.to_string(),
            important,
        });
        out.push(Declaration {
            property: format!("border-{side}-color"),
            value: color_val.clone(),
            important,
        });
    }
    out
}

/// Expand `border-width` / `border-style` / `border-color` 1–4 values.
fn expand_border_sides(property: &str, value: &str, important: bool) -> Vec<Declaration> {
    // Lane 25: stream tokens into a fixed array (same shape as the
    // lane-22 flex shorthand) instead of collecting a `Vec<&str>`.
    // 0 or 5+ tokens still drop the declaration.
    let mut tokens: [&str; 4] = [""; 4];
    let mut count = 0usize;
    for tok in split_top_level_whitespace(value) {
        if count >= 4 {
            return Vec::new();
        }
        tokens[count] = tok;
        count += 1;
    }
    if count == 0 {
        return Vec::new();
    }
    let (t, r, b, l) = match count {
        1 => (tokens[0], tokens[0], tokens[0], tokens[0]),
        2 => (tokens[0], tokens[1], tokens[0], tokens[1]),
        3 => (tokens[0], tokens[1], tokens[2], tokens[1]),
        _ => (tokens[0], tokens[1], tokens[2], tokens[3]),
    };
    let vals = [t, r, b, l];
    let sides = ["top", "right", "bottom", "left"];
    let validate = |v: &str| -> bool {
        match property {
            "border-width" => parse_border_width(v).is_some(),
            "border-style" => parse_border_style(v).is_some(),
            _ => parse_color(v).is_some() || v.eq_ignore_ascii_case("currentcolor"),
        }
    };
    if vals.iter().any(|v| !validate(v)) {
        return Vec::new();
    }
    sides
        .iter()
        .zip(vals.iter())
        .map(|(side, v)| Declaration {
            property: format!("border-{side}-{}", property.trim_start_matches("border-")),
            value: (*v).to_string(),
            important,
        })
        .collect()
}

fn expand_flex_shorthand(value: &str, important: bool) -> Vec<Declaration> {
    // Speedup (lane 22): stream tokens into a fixed array and compare
    // the whole value in place — no Vec<&str> collection and no
    // lowercased copy of the value on the common path.
    let mut tokens: [&str; 4] = [""; 4];
    let mut token_count = 0usize;
    for tok in value.split_whitespace() {
        if token_count >= 4 {
            return Vec::new();
        }
        tokens[token_count] = tok;
        token_count += 1;
    }
    let trimmed = value.trim();
    let (grow, shrink, basis) = match token_count {
        _ if trimmed.eq_ignore_ascii_case("none") => (0.0, 0.0, "auto".to_string()),
        _ if trimmed.eq_ignore_ascii_case("auto") => (1.0, 1.0, "auto".to_string()),
        _ if trimmed.eq_ignore_ascii_case("initial") => (0.0, 1.0, "auto".to_string()),
        1 => {
            if let Ok(g) = tokens[0].parse::<f32>() {
                (g, 1.0, "0%".to_string())
            } else {
                (1.0, 1.0, tokens[0].to_string())
            }
        }
        2 => {
            if let (Ok(g), Ok(s)) = (tokens[0].parse::<f32>(), tokens[1].parse::<f32>()) {
                (g, s, "0%".to_string())
            } else if let Ok(g) = tokens[0].parse::<f32>() {
                (g, 1.0, tokens[1].to_string())
            } else {
                return Vec::new();
            }
        }
        3 => {
            let (Ok(g), Ok(s)) = (tokens[0].parse::<f32>(), tokens[1].parse::<f32>()) else {
                return Vec::new();
            };
            (g, s, tokens[2].to_string())
        }
        _ => return Vec::new(),
    };
    vec![
        Declaration {
            property: "flex-grow".to_string(),
            value: grow.to_string(),
            important,
        },
        Declaration {
            property: "flex-shrink".to_string(),
            value: shrink.to_string(),
            important,
        },
        Declaration {
            property: "flex-basis".to_string(),
            value: basis,
            important,
        },
    ]
}

fn expand_flex_flow_shorthand(value: &str, important: bool) -> Vec<Declaration> {
    let mut out = Vec::new();
    for token in value.split_whitespace() {
        if let Some(d) = FlexDirection::parse(token) {
            out.push(Declaration {
                property: "flex-direction".to_string(),
                value: match d {
                    FlexDirection::Row => "row",
                    FlexDirection::RowReverse => "row-reverse",
                    FlexDirection::Column => "column",
                    FlexDirection::ColumnReverse => "column-reverse",
                }
                .to_string(),
                important,
            });
        } else if let Some(w) = FlexWrap::parse(token) {
            out.push(Declaration {
                property: "flex-wrap".to_string(),
                value: match w {
                    FlexWrap::NoWrap => "nowrap",
                    FlexWrap::Wrap => "wrap",
                }
                .to_string(),
                important,
            });
        }
    }
    out
}

/// Specificity of a compound: `(ids, classes+attrs+pseudos, types)`.
/// `:where()` contributes zero; `:is()`/`:not()`/`:has()` contribute
/// the maximum specificity of their inner compounds (Selectors 4);
/// other listed pseudos count as one class each. Nested functional
/// pseudos recurse with a depth cap of 4 (deeper nesting counts as
/// one class — the parse already bounds nesting via the paren
/// reader, this only bounds specificity recursion).
fn compound_specificity(c: &Compound) -> (u32, u32, u32) {
    compound_specificity_depth(c, 0)
}

fn compound_specificity_depth(c: &Compound, depth: u32) -> (u32, u32, u32) {
    fn inner_max(list: &[Compound], depth: u32) -> (u32, u32, u32) {
        let mut best = (0u32, 0u32, 0u32);
        for inner in list {
            let s = if depth >= 4 {
                (0, 1, 0)
            } else {
                compound_specificity_depth(inner, depth + 1)
            };
            if s > best {
                best = s;
            }
        }
        best
    }
    fn inner_sel_max(list: &[Selector], depth: u32) -> (u32, u32, u32) {
        let mut best = (0u32, 0u32, 0u32);
        for sel in list {
            let s = if depth >= 4 {
                (0, 1, 0)
            } else {
                let mut acc = (0u32, 0u32, 0u32);
                for (comp, _) in &sel.parts {
                    let cs = compound_specificity_depth(comp, depth + 1);
                    acc.0 += cs.0;
                    acc.1 += cs.1;
                    acc.2 += cs.2;
                }
                acc
            };
            if s > best {
                best = s;
            }
        }
        best
    }
    let mut ids = c.ids.len() as u32;
    let mut cls = (c.classes.len() + c.attrs.len()) as u32;
    let mut types = match &c.tag {
        Some(t) if t != "*" => 1,
        _ => 0,
    };
    for p in &c.pseudos {
        match p {
            Pseudo::Where(_) => {}
            Pseudo::Is(list) | Pseudo::Not(list) => {
                let (a, b, t) = inner_sel_max(list, depth);
                ids += a;
                cls += b;
                types += t;
            }
            Pseudo::Has(list, _) => {
                let (a, b, t) = inner_max(list, depth);
                ids += a;
                cls += b;
                types += t;
            }
            _ => cls += 1,
        }
    }
    (ids, cls, types)
}

/// Byte offset of `needle` in `haystack[from..]`, or `None`.
/// ASCII needles only — callers pass syntax bytes that can never
/// occur inside a multi-byte scalar, so slices at the returned
/// offset stay on char boundaries.
fn memchr_byte(haystack: &[u8], from: usize, needle: u8) -> Option<usize> {
    haystack[from..]
        .iter()
        .position(|&b| b == needle)
        .map(|p| p + from)
}

/// Parse one compound selector such as `div.card#main[a=b]:first-child`.
fn parse_compound(text: &str) -> Option<Compound> {
    // Lane 39 (perf, lossless): work on raw bytes + `&str` slices of
    // `text` instead of collecting a `Vec<char>` (one 4-byte cell per
    // char) plus a scratch `String` per identifier/attr/nth-arg.
    // Ident chars, `[`/`]`/`(`/`)`/`:`/`#`/`.`/quote markers and the
    // ASCII trim set are all ASCII, so they can never occur inside a
    // multi-byte scalar and every byte offset used as a slice bound
    // sits on a char boundary — non-ASCII identifier bytes simply
    // end (or fail) an ident exactly as the char loop did. Idents are
    // borrowed slices; the only owned copies are the `Compound`
    // fields themselves (tag/name/pseudo lowercased in place, nth arg
    // spaces stripped into one owned `String` as before).
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut tag: Option<String> = None;
    let mut ids = Vec::new();
    let mut classes = Vec::new();
    let mut attrs = Vec::new();
    let mut pseudos = Vec::new();
    let mut saw_pseudo_element = false;
    // Explicit `fn` item (not a closure): the returned slice borrows
    // from `text`, so its lifetime must be tied to `text` alone --
    // a closure with two input refs gets the wrong elided lifetime
    // (CI run 51878724125: "lifetime may not live long enough").
    fn read_ident(bytes: &[u8], text: &str, i: &mut usize) -> String {
        // CSS identifier with backslash escapes (Tailwind utilities
        // such as `.sm\:m-1`, `.w-1\/2`, `.\32 xl`): `\X` yields the
        // literal character X; `\HHHHHH ` (1–6 hex digits + optional
        // whitespace terminator) yields that code point. Unescaped
        // chars are ASCII alphanumerics, `-`, `_`, or any non-ASCII
        // byte (UTF-8 continuation bytes pass through untouched, so
        // slicing stays on char boundaries — escapes are ASCII).
        let mut out = String::new();
        while *i < bytes.len() {
            match bytes[*i] {
                b'\\' => {
                    *i += 1;
                    if *i >= bytes.len() {
                        break;
                    }
                    // Hex escape: 1–6 hex digits.
                    let hex_start = *i;
                    let mut hex_end = *i;
                    while hex_end < bytes.len()
                        && bytes[hex_end].is_ascii_hexdigit()
                        && hex_end - hex_start < 6
                    {
                        hex_end += 1;
                    }
                    if hex_end > hex_start {
                        if let Ok(cp) = u32::from_str_radix(&text[hex_start..hex_end], 16) {
                            if let Some(ch) = char::from_u32(cp) {
                                out.push(ch);
                            }
                        }
                        *i = hex_end;
                        // One optional whitespace char terminates a
                        // hex escape and is consumed.
                        if *i < bytes.len() && (bytes[*i] as char).is_whitespace() {
                            *i += 1;
                        }
                    } else {
                        // Single-char escape: the next char verbatim.
                        let ch_len = text[*i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                        out.push_str(&text[*i..*i + ch_len]);
                        *i += ch_len;
                    }
                }
                b => {
                    if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80 {
                        // Copy one full UTF-8 scalar (b >= 0x80 is a
                        // lead/continuation byte; take the whole char).
                        let ch_len = text[*i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                        out.push_str(&text[*i..*i + ch_len]);
                        *i += ch_len;
                    } else {
                        break;
                    }
                }
            }
        }
        out
    }
    // Optional leading type or universal.
    if i < bytes.len() && bytes[i] == b'*' {
        tag = Some("*".to_string());
        i += 1;
    } else if i < bytes.len()
        && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b'\\')
    {
        tag = Some(read_ident(bytes, text, &mut i).to_ascii_lowercase());
    }
    // Helper: balanced-paren argument reader starting at the `(` at
    // `i`; returns the inner text and advances past the matching `)`.
    // (Nested parens counted; quotes inside are not tracked — pseudo
    // arguments with quoted parens are vanishingly rare and the
    // tolerant fallback simply fails the compound.)
    fn read_paren_arg<'t>(bytes: &[u8], text: &'t str, i: &mut usize) -> Option<&'t str> {
        if *i >= bytes.len() || bytes[*i] != b'(' {
            return None;
        }
        let start = *i + 1;
        let mut depth = 1i32;
        let mut j = start;
        while j < bytes.len() {
            match bytes[j] {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        let inner = &text[start..j];
                        *i = j + 1;
                        return Some(inner);
                    }
                }
                _ => {}
            }
            j += 1;
        }
        None
    }
    // Parse a selector-list argument (`:not(a, .b > c)`) into its
    // compound list. Each comma-separated entry becomes one compound:
    // complex selectors inside are approximated to their rightmost
    // compound (the element they would anchor on), which is exact for
    // the common single-compound arguments GitHub/Tailwind use and a
    // graceful approximation otherwise — never a parse failure.
    fn parse_inner_compounds(arg: &str) -> Vec<Compound> {
        let mut out = Vec::new();
        let mut depth = 0i32;
        let mut start = 0usize;
        let bytes = arg.as_bytes();
        let mut chunks: Vec<&str> = Vec::new();
        for (idx, &b) in bytes.iter().enumerate() {
            match b {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b',' if depth == 0 => {
                    chunks.push(arg[start..idx].trim());
                    start = idx + 1;
                }
                _ => {}
            }
        }
        let tail = arg[start..].trim();
        if !tail.is_empty() {
            chunks.push(tail);
        }
        for chunk in chunks {
            // Rightmost compound: split on top-level combinators and
            // take the last non-empty piece.
            let mut inner_depth = 0i32;
            let mut last = chunk;
            let cbytes = chunk.as_bytes();
            for (idx, &b) in cbytes.iter().enumerate() {
                match b {
                    b'(' | b'[' => inner_depth += 1,
                    b')' | b']' => inner_depth -= 1,
                    b'>' | b'+' | b'~' if inner_depth == 0 => {
                        last = chunk[idx + 1..].trim();
                    }
                    _ => {}
                }
            }
            // Descendant combinator: also cut on top-level whitespace
            // (only when the piece still contains combinators — a
            // single compound with spaces inside `:not(a b)` is a
            // descendant pair; rightmost is `b`).
            let mut d = 0i32;
            let mut cut = 0usize;
            for (idx, ch) in last.char_indices() {
                match ch {
                    '(' | '[' => d += 1,
                    ')' | ']' => d -= 1,
                    c if c.is_whitespace() && d == 0 => cut = idx + c.len_utf8(),
                    _ => {}
                }
            }
            let piece = if cut > 0 { last[cut..].trim() } else { last };
            let piece = piece.trim();
            if piece.is_empty() {
                continue;
            }
            if let Some(c) = parse_compound(piece) {
                out.push(c);
            }
        }
        out
    }
    fn parse_inner_selectors(arg: &str) -> Vec<Selector> {
        let mut out = Vec::new();
        let mut depth = 0i32;
        let mut start = 0usize;
        for (idx, &b) in arg.as_bytes().iter().enumerate() {
            match b {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth = (depth - 1).max(0),
                b',' if depth == 0 => {
                    if let Some(sel) = parse_selector(arg[start..idx].trim()) {
                        out.push(sel);
                    }
                    start = idx + 1;
                }
                _ => {}
            }
        }
        let tail = arg[start..].trim();
        if !tail.is_empty() {
            if let Some(sel) = parse_selector(tail) {
                out.push(sel);
            }
        }
        out
    }
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                i += 1;
                let name = read_ident(bytes, text, &mut i);
                if name.is_empty() {
                    return None;
                }
                ids.push(name);
            }
            b'.' => {
                i += 1;
                let name = read_ident(bytes, text, &mut i);
                if name.is_empty() {
                    return None;
                }
                classes.push(name);
            }
            b'[' => {
                // Attribute selector with operators: `[attr]`,
                // `[attr=value]`, `[attr~=v]`, `[attr|=v]`,
                // `[attr^=v]`, `[attr$=v]`, `[attr*=v]`, values quoted
                // or bare, optional case-insensitivity flag (`i`/`s`)
                // after the value (folded — matched case-insensitively
                // only for `i`; `s` and absent keep exact matching).
                // Malformed forms degrade gracefully (presence only)
                // instead of dropping the whole rule.
                let close = memchr_byte(bytes, i, b']')?;
                let inner = text[i + 1..close].trim();
                let (op, eq_pos) = find_attr_operator(inner);
                match eq_pos {
                    Some(eq) => {
                        let name = inner[..eq].trim().to_ascii_lowercase();
                        // Value starts after the `=` sign (eq_pos is the
                        // operator-start byte for two-char operators).
                        let val_start = inner[eq..]
                            .find('=')
                            .map(|off| eq + off + 1)
                            .unwrap_or(inner.len());
                        let mut val = inner[val_start..].trim();
                        // Strip a trailing case flag: `=v i` / `=v s`.
                        if let Some(sp) = val.rfind(|c: char| c.is_whitespace()) {
                            let flag = val[sp + 1..].trim();
                            if flag.eq_ignore_ascii_case("i") || flag.eq_ignore_ascii_case("s") {
                                val = val[..sp].trim();
                            }
                        }
                        let val = val.trim_matches(|c| c == '"' || c == '\'').to_string();
                        if name.is_empty() {
                            return None;
                        }
                        attrs.push((name, Some(val), op));
                    }
                    None => {
                        if inner.is_empty() {
                            return None;
                        }
                        attrs.push((inner.to_ascii_lowercase(), None, AttrOp::Exists));
                    }
                }
                i = close + 1;
            }
            b':' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b':' {
                    // Pseudo-element (`::before`, `::after`,
                    // `::-webkit-scrollbar`, `::backdrop`, …): the
                    // engine paints no generated content, so consume
                    // the pseudo-element forgivingly (keeping the
                    // stylesheet alive) and push `Pseudo::Never` so
                    // pseudo-element declarations NEVER apply to the
                    // host element (e.g. `html::-webkit-scrollbar {
                    // width: 12px }` shrinking `<html>` to 12px).
                    i += 1;
                    let _name = read_ident(bytes, text, &mut i);
                    if i < bytes.len() && bytes[i] == b'(' {
                        let _ = read_paren_arg(bytes, text, &mut i);
                    }
                    saw_pseudo_element = true;
                    continue;
                }
                let name = read_ident(bytes, text, &mut i).to_ascii_lowercase();
                match name.as_str() {
                    "root" => {
                        tag = Some("html".to_owned());
                    }
                    "first-child" => pseudos.push(Pseudo::FirstChild),
                    "last-child" => pseudos.push(Pseudo::LastChild),
                    "hover" => pseudos.push(Pseudo::Hover),
                    "nth-child" => {
                        // Expect `(...)`.
                        if i >= bytes.len() || bytes[i] != b'(' {
                            return None;
                        }
                        let close = memchr_byte(bytes, i, b')')?;
                        let arg = text[i + 1..close].to_ascii_lowercase().replace(' ', "");
                        pseudos.push(parse_nth(&arg)?);
                        i = close + 1;
                    }
                    "where" => {
                        let arg = read_paren_arg(bytes, text, &mut i)?;
                        pseudos.push(Pseudo::Where(parse_inner_selectors(arg)));
                    }
                    "is" => {
                        let arg = read_paren_arg(bytes, text, &mut i)?;
                        pseudos.push(Pseudo::Is(parse_inner_selectors(arg)));
                    }
                    "not" => {
                        let arg = read_paren_arg(bytes, text, &mut i)?;
                        pseudos.push(Pseudo::Not(parse_inner_selectors(arg)));
                    }
                    "has" => {
                        let arg = read_paren_arg(bytes, text, &mut i)?;
                        let trimmed = arg.trim();
                        let child_only = trimmed.starts_with('>');
                        let inner_arg = if child_only {
                            trimmed[1..].trim()
                        } else {
                            trimmed
                        };
                        pseudos.push(Pseudo::Has(parse_inner_compounds(inner_arg), child_only));
                    }
                    "empty" => pseudos.push(Pseudo::Empty),
                    "open" => pseudos.push(Pseudo::Open),
                    "popover-open" => pseudos.push(Pseudo::PopoverOpen),
                    "checked" => pseudos.push(Pseudo::Checked),
                    "disabled" => pseudos.push(Pseudo::Disabled),
                    "enabled" => pseudos.push(Pseudo::Enabled),
                    "focus" | "focus-visible" | "focus-within" | "active" | "visited" | "link"
                    | "target" | "required" | "optional" | "read-only" | "read-write"
                    | "placeholder-shown" | "autofill" | "user-valid" | "user-invalid"
                    | "in-range" | "out-of-range" | "indeterminate" | "default" | "valid"
                    | "invalid" => {
                        // Dynamic/form-state pseudo-classes: never match
                        // statically (like Hover), but do not poison the
                        // compound. `:link` is included here because the
                        // engine has no visited-history distinction worth
                        // modelling; unvisited links are the norm.
                        pseudos.push(Pseudo::Never);
                        // Consume a possible `(...)` argument (e.g.
                        // `:lang(en)`, `:nth-of-type(...)` falls here
                        // only when unhandled below).
                        if i < bytes.len() && bytes[i] == b'(' {
                            let _ = read_paren_arg(bytes, text, &mut i);
                        }
                    }
                    "lang" | "dir" | "nth-of-type" | "nth-last-child" | "nth-last-of-type"
                    | "first-of-type" | "last-of-type" | "only-child" | "only-of-type" => {
                        // Structural pseudo-classes the engine does not
                        // model: consume any `(...)` and treat as
                        // never-match (Hover contract) so the compound
                        // survives instead of the rule dying.
                        pseudos.push(Pseudo::Never);
                        if i < bytes.len() && bytes[i] == b'(' {
                            let _ = read_paren_arg(bytes, text, &mut i);
                        }
                    }
                    _ => {
                        // Unknown pseudo-class: forgive (consume any
                        // argument) and mark never-match, so one exotic
                        // pseudo in a modern sheet cannot drop the
                        // whole rule. This is the forgiving-selector
                        // behavior Selectors-4 `:is()`/`:where()` lists
                        // need, applied at compound level.
                        pseudos.push(Pseudo::Never);
                        if i < bytes.len() && bytes[i] == b'(' {
                            let _ = read_paren_arg(bytes, text, &mut i);
                        }
                    }
                }
            }
            _ => return None,
        }
    }
    if tag.is_none()
        && ids.is_empty()
        && classes.is_empty()
        && attrs.is_empty()
        && pseudos.is_empty()
    {
        return None;
    }
    if saw_pseudo_element {
        pseudos.push(Pseudo::Never);
    }
    Some(Compound {
        tag,
        ids,
        classes,
        attrs,
        pseudos,
    })
}

fn parse_nth(arg: &str) -> Option<Pseudo> {
    match arg {
        "odd" => return Some(Pseudo::NthChild(2, 1)),
        "even" => return Some(Pseudo::NthChild(2, 0)),
        _ => {}
    }
    if let Ok(n) = arg.parse::<i32>() {
        return Some(Pseudo::NthChild(0, n));
    }
    let (a_part, b_part) = arg.split_once('n')?;
    let a: i32 = match a_part {
        "" | "+" => 1,
        "-" => -1,
        other => other.parse().ok()?,
    };
    let b: i32 = if b_part.is_empty() {
        0
    } else {
        b_part.parse().ok()?
    };
    Some(Pseudo::NthChild(a, b))
}

/// Parse one selector (compounds + combinators). `None` = invalid.
pub fn parse_selector(text: &str) -> Option<Selector> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // Tokenize into compound strings and combinator markers.
    // Lane 35 (perf, lossless): iterate `char_indices` over `text`
    // and borrow each compound as the trimmed `&str` range since the
    // last boundary, instead of collecting a `Vec<char>` and pushing
    // every char into a scratch `String` (plus `trim().to_string()`
    // per compound). Bracket/paren depth is tracked per char exactly
    // as before, so compound boundaries (which always sit at depth 0)
    // and the emitted trimmed slices are identical.
    // Lane 39 (perf, lossless): keep each piece's compound as a
    // borrowed `&str` range of `text` instead of copying it into an
    // owned `String` that `parse_compound` then re-collects into a
    // `Vec<char>`. The normalization pass is unchanged (pieces are
    // moved, never re-scanned); only the final owned copy inside
    // `parse_compound`'s fields remains.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Piece<'a> {
        Compound(&'a str),
        Comb(Combinator),
    }
    let mut pieces: Vec<Piece> = Vec::new();
    let mut start: Option<usize> = None;
    let mut bracket = 0i32;
    let mut paren = 0i32;
    for (idx, ch) in text.char_indices() {
        match ch {
            '[' => {
                bracket += 1;
                if start.is_none() {
                    start = Some(idx);
                }
            }
            ']' => {
                bracket -= 1;
                if start.is_none() {
                    start = Some(idx);
                }
            }
            '(' => {
                paren += 1;
                if start.is_none() {
                    start = Some(idx);
                }
            }
            ')' => {
                paren -= 1;
                if start.is_none() {
                    start = Some(idx);
                }
            }
            '>' | '+' | '~' if bracket == 0 && paren == 0 => {
                if let Some(s) = start {
                    let part = text[s..idx].trim();
                    if !part.is_empty() {
                        pieces.push(Piece::Compound(part));
                    }
                    start = None;
                }
                let comb = match ch {
                    '>' => Combinator::Child,
                    '+' => Combinator::Adjacent,
                    _ => Combinator::GeneralSibling,
                };
                pieces.push(Piece::Comb(comb));
            }
            c if c.is_whitespace() && bracket == 0 && paren == 0 => {
                if let Some(s) = start {
                    let part = text[s..idx].trim();
                    if !part.is_empty() {
                        pieces.push(Piece::Compound(part));
                    }
                    start = None;
                }
                // Whitespace may be descendant or padding around `> + ~`.
                if matches!(pieces.last(), Some(Piece::Compound(_))) {
                    pieces.push(Piece::Comb(Combinator::Descendant));
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    if let Some(s) = start {
        let part = text[s..].trim();
        if !part.is_empty() {
            pieces.push(Piece::Compound(part));
        }
    }
    // Normalize: collapse `Comb(Descendant)` next to explicit combinators.
    let mut norm: Vec<Piece> = Vec::new();
    for piece in pieces {
        match piece {
            Piece::Comb(Combinator::Descendant) => {
                if matches!(norm.last(), Some(Piece::Compound(_))) {
                    norm.push(Piece::Comb(Combinator::Descendant));
                }
            }
            Piece::Comb(c) => match norm.last() {
                Some(Piece::Comb(Combinator::Descendant)) => {
                    if let Some(last) = norm.last_mut() {
                        *last = Piece::Comb(c);
                    }
                }
                Some(Piece::Compound(_)) => norm.push(Piece::Comb(c)),
                _ => return None,
            },
            Piece::Compound(s) => norm.push(Piece::Compound(s)),
        }
    }
    if norm.is_empty() || !matches!(norm.first(), Some(Piece::Compound(_))) {
        return None;
    }
    if matches!(norm.last(), Some(Piece::Comb(_))) {
        return None;
    }
    let mut parts: Vec<(Compound, Option<Combinator>)> = Vec::new();
    let mut pending: Option<Combinator> = None;
    let mut specificity = (0u32, 0u32, 0u32);
    for piece in norm {
        match piece {
            Piece::Compound(s) => {
                let compound = parse_compound(s)?;
                let cs = compound_specificity(&compound);
                specificity.0 += cs.0;
                specificity.1 += cs.1;
                specificity.2 += cs.2;
                parts.push((compound, pending.take()));
            }
            Piece::Comb(c) => pending = Some(c),
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(Selector { parts, specificity })
}

/// Parse a selector list (`a, b > c`).
pub fn parse_selector_list(text: &str) -> Vec<Selector> {
    // Lane 35 (perf, lossless): borrow each comma-separated chunk as
    // an `&str` range of `text` instead of pushing every char into a
    // scratch `String`. `parse_selector` trims internally, so chunk
    // boundaries (top-level commas only) and results are identical.
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        match ch {
            '[' | '(' => {
                depth += 1;
                if start.is_none() {
                    start = Some(idx);
                }
            }
            ']' | ')' => {
                depth -= 1;
                if start.is_none() {
                    start = Some(idx);
                }
            }
            ',' if depth == 0 => {
                let chunk = start.map_or("", |s| &text[s..idx]);
                if let Some(sel) = parse_selector(chunk) {
                    out.push(sel);
                }
                start = None;
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    let chunk = start.map_or("", |s| &text[s..]);
    if let Some(sel) = parse_selector(chunk) {
        out.push(sel);
    }
    out
}

/// Parse a stylesheet into rules (tolerant; bad rules skipped).
/// `@media` blocks with width conditions are evaluated against
/// `viewport_width` (min/max-width); unknown at-rules are skipped.
pub fn parse_stylesheet(css: &str, viewport_width: u32) -> Stylesheet {
    parse_stylesheet_with_scheme(css, viewport_width, ColorScheme::Light)
}

/// Parse a stylesheet into rules, evaluating `@media` against both
/// `viewport_width` and the host [`ColorScheme`] (A13 leg):
/// `(prefers-color-scheme: light|dark)` matches the active scheme;
/// unknown scheme values (e.g. `no-preference`) match neither scheme.
pub fn parse_stylesheet_with_scheme(
    css: &str,
    viewport_width: u32,
    scheme: ColorScheme,
) -> Stylesheet {
    parse_stylesheet_with_scheme_and_contrast(
        css,
        viewport_width,
        scheme,
        ContrastPreference::NoPreference,
    )
}

/// Parse a stylesheet into rules, evaluating `@media` against
/// `viewport_width`, the host [`ColorScheme`] (A13 leg) and the host
/// [`ContrastPreference`] (G3 high-contrast follow-up):
/// `(prefers-color-scheme: light|dark)` matches the active scheme;
/// `(prefers-contrast: more)` matches only [`ContrastPreference::More`]
/// and `(prefers-contrast: no-preference)` matches only
/// [`ContrastPreference::NoPreference`]; unknown values match
/// neither. Media Queries 5 `forced:`/`less:` values are a follow-up
/// leg and match nothing here.
pub fn parse_stylesheet_with_scheme_and_contrast(
    css: &str,
    viewport_width: u32,
    scheme: ColorScheme,
    contrast: ContrastPreference,
) -> Stylesheet {
    // Speedup (lane 40): scan the comment-free sheet in place on byte
    // offsets instead of collecting the whole sheet into a `Vec<char>`
    // and re-collecting every prelude/block slice into an owned
    // `String`. Every delimiter tested here (`@`, `{`, `}`, `;`) is
    // ASCII, and ASCII bytes never occur inside a multi-byte scalar,
    // so byte positions are always char boundaries and the borrowed
    // slices are byte-identical to the old per-char collects. The
    // only owned copies left are the ones that were always needed:
    // selector/declaration/intermediate results built by the
    // downstream parsers (which take `&str` and own their tokens),
    // and the `@media` recursion input (borrowed from this sheet).
    let css_owned = strip_comments(css);
    let css = css_owned.as_str();
    let bytes = css.as_bytes();
    let mut rules = Vec::new();
    let mut keyframes: Vec<Keyframes> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        i = skip_css_ws(css, i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'@' {
            // At-rule: read prelude to `{` or `;` (string-aware:
            // quoted braces/semicolons in preludes must not end it).
            let start = i;
            while i < bytes.len() {
                let b = bytes[i];
                if b == b'"' || b == b'\'' {
                    i = skip_css_string(bytes, i);
                    continue;
                }
                if b == b'{' || b == b';' {
                    break;
                }
                i += 1;
            }
            let prelude = &css[start..i];
            if i < bytes.len() && bytes[i] == b';' {
                i += 1;
                continue;
            }
            if i >= bytes.len() {
                break;
            }
            // Block: find matching close (nesting-aware, string-aware:
            // braces inside quoted values must not affect depth).
            let block_start = i + 1;
            let mut depth = 1i32;
            i += 1;
            while i < bytes.len() && depth > 0 {
                let b = bytes[i];
                if b == b'"' || b == b'\'' {
                    i = skip_css_string(bytes, i);
                    continue;
                }
                if b == b'{' {
                    depth += 1;
                } else if b == b'}' {
                    depth -= 1;
                }
                i += 1;
            }
            let block = &css[block_start..i.saturating_sub(1)];
            // Lane 25: `@media`/`@keyframes` prefix tests in place
            // on the prelude slice (ASCII case-insensitive) instead
            // of lowercasing the whole prelude into a second String
            // on every at-rule. `@media` bodies recurse unchanged;
            // `@keyframes` just strips the matched prefix slice.
            // Byte-identical: `starts_with`/`strip_prefix` on the
            // lowercased copy folded only ASCII letters — syntax
            // characters (`@`, `(`, `)`, `:`) are unchanged by it.
            if prelude.len() >= 6 && prelude[..6].eq_ignore_ascii_case("@media") {
                if media_matches(prelude, viewport_width, scheme, contrast) {
                    let inner = parse_stylesheet_with_scheme_and_contrast(
                        block,
                        viewport_width,
                        scheme,
                        contrast,
                    );
                    rules.extend(inner.rules);
                    keyframes.extend(inner.keyframes);
                }
            } else if (prelude.len() >= 6 && prelude[..6].eq_ignore_ascii_case("@layer"))
                || (prelude.len() >= 9
                    && prelude[..9].eq_ignore_ascii_case("@supports")
                    && !prelude.to_ascii_lowercase().contains(" not "))
            {
                // Unwrap @layer / @supports blocks so modern stylesheets
                // (GitHub Primer, Tailwind, MDN, Substack) keep their rules.
                let inner = parse_stylesheet_with_scheme_and_contrast(
                    block,
                    viewport_width,
                    scheme,
                    contrast,
                );
                rules.extend(inner.rules);
                keyframes.extend(inner.keyframes);
            } else if prelude.len() >= 10 && prelude[..10].eq_ignore_ascii_case("@keyframes") {
                let stripped = &prelude[10..];
                let name = stripped
                    .trim()
                    .trim_matches(|c| c == '"' || c == '\'')
                    .to_string();
                if !name.is_empty() {
                    keyframes.push(parse_keyframes_block(&name, block));
                }
            }
            continue;
        }
        // Style rule: selector prelude to `{` (string-aware for
        // quoted attribute values containing braces).
        let sel_start = i;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'"' || b == b'\'' {
                i = skip_css_string(bytes, i);
                continue;
            }
            if b == b'{' || b == b'}' {
                break;
            }
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'}' {
            i += 1;
            continue;
        }
        let selector_text = &css[sel_start..i];
        i += 1; // consume `{`
        let decl_start = i;
        let mut depth = 1i32;
        while i < bytes.len() && depth > 0 {
            let b = bytes[i];
            if b == b'"' || b == b'\'' {
                i = skip_css_string(bytes, i);
                continue;
            }
            if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            i += 1;
        }
        let block = &css[decl_start..i.min(bytes.len())];
        if i < bytes.len() && bytes[i] == b'}' {
            i += 1;
        }
        let selectors = parse_selector_list(selector_text);
        if selectors.is_empty() {
            continue;
        }
        let declarations = parse_declarations(block);
        rules.push(CssRule {
            selectors,
            declarations,
        });
    }
    Stylesheet { rules, keyframes }
}

/// Evaluate a media query list (`@media` prelude body or a
/// `<source media>` attribute) against a viewport width in the
/// light scheme with no contrast preference — for consumers that
/// only have a raw query string (e.g. `<picture>` selection).
pub fn media_query_matches(query: &str, viewport_width: u32) -> bool {
    media_matches(
        query,
        viewport_width,
        ColorScheme::Light,
        ContrastPreference::NoPreference,
    )
}

fn media_matches(
    prelude: &str,
    viewport_width: u32,
    scheme: ColorScheme,
    contrast: ContrastPreference,
) -> bool {
    // Supports `(min-width: N)` / `(max-width: N)` conjunctions,
    // `(prefers-color-scheme: light|dark)` against the host scheme
    // (A13) and `(prefers-contrast: more|no-preference)` against the
    // host contrast preference (G3 high-contrast follow-up), plus MQ4
    // range syntax (`(width >= 768px)`, `(768px <= width)`,
    // `(width < 48rem)`, `(0 <= width < 600px)`) and the static
    // pointer/hover features (`(hover)`, `(hover: hover)`,
    // `(pointer: fine)` all match a touch-capable Android host with a
    // mouse-class primary pointer; `(hover: none)`/`(pointer: none)`
    // never match). Unknown features/values never match (returns
    // false) — preserved, because a wrong guess is worse than a
    // dropped block.
    //
    // Lane 25: feature/value comparisons fold ASCII case in place
    // (`eq_ignore_ascii_case`) instead of depending on the caller
    // having lowercased the whole prelude first — the caller now
    // passes the original slice. Media feature names, scheme and
    // contrast keywords are ASCII case-insensitive per spec, so an
    // uppercase `@MEDIA (MIN-WIDTH: 100PX)` keeps matching exactly
    // as the old lowercased-copy call did. The `px` unit is also
    // folded (stripped case-insensitively), preserving the old
    // behavior on `100PX`. Unknown features/values still never
    // match.
    // Evaluate each comma-separated media query list entry (OR);
    // within one query, all `(feature: value)` conditions are ANDed.
    // Top-level comma split only (commas inside parens, e.g.
    // `@media (min-width: 600px), (hover: hover)`, stay intact).
    // Strip a leading `@media` at-rule keyword first (callers pass
    // the full prelude `@media ...`; `<source media>` passes the bare
    // query) — otherwise `not` detection / print checks see `@me...`.
    let query = {
        let t = prelude.trim_start();
        let b = t.as_bytes();
        let is_media = b.len() >= 6
            && b[0] == b'@'
            && b[1].eq_ignore_ascii_case(&b'm')
            && b[2].eq_ignore_ascii_case(&b'e')
            && b[3].eq_ignore_ascii_case(&b'd')
            && b[4].eq_ignore_ascii_case(&b'i')
            && b[5].eq_ignore_ascii_case(&b'a')
            && (b.len() == 6 || b[6].is_ascii_whitespace() || b[6] == b'(');
        if is_media {
            t[6..].trim_start()
        } else {
            t
        }
    };
    let mut branches: Vec<&str> = Vec::new();
    {
        let mut depth = 0i32;
        let mut start = 0usize;
        for (idx, ch) in query.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    if depth > 0 {
                        depth -= 1;
                    }
                }
                ',' if depth == 0 => {
                    branches.push(&query[start..idx]);
                    start = idx + 1;
                }
                _ => {}
            }
        }
        branches.push(&query[start..]);
    }
    branches.iter().any(|branch| {
        let branch = branch.trim();
        // Media Queries 4 `not` negation: `@media not (...)` inverts
        // the whole branch. E.g. Primer responsive helpers use
        // `@media not (width >= 1012px)` to scope mobile-only rules.
        // Without this, `not` was silently ignored and desktop-only
        // blocks leaked onto mobile (and vice versa).
        // Detect `not` by byte length on the original slice (ASCII
        // case-fold in place) so `branch` stays borrowed from the
        // query — no dropped lowercase copy.
        let (branch, negate) = {
            let t = branch.trim_start();
            let b = t.as_bytes();
            let is_not_word = b.len() >= 3
                && b[0].eq_ignore_ascii_case(&b'n')
                && b[1].eq_ignore_ascii_case(&b'o')
                && b[2].eq_ignore_ascii_case(&b't')
                && (b.len() == 3 || b[3] == b'(' || b[3].is_ascii_whitespace());
            if is_not_word {
                // Keep the '(' so condition extraction below still
                // finds it (stripping it desynced range parsing).
                (t[3..].trim_start(), true)
            } else {
                (branch, false)
            }
        };
        let lower_branch = branch.to_ascii_lowercase();
        let has_print = lower_branch
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .any(|tok| tok == "print");
        let has_screen_or_all = lower_branch
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .any(|tok| tok == "screen" || tok == "all");
        if has_print && !has_screen_or_all {
            return negate;
        }
        let mut ok = true;
        let mut rest = branch;
        loop {
            let Some(open) = rest.find('(') else { break };
            let Some(close) = rest[open..].find(')') else {
                break;
            };
            let cond = rest[open + 1..open + close].trim();
            if let Some((feature, value)) = cond.split_once(':') {
                let feature = feature.trim();
                let value = value.trim();
                if feature.eq_ignore_ascii_case("prefers-color-scheme") {
                    ok = ok && scheme.as_str().eq_ignore_ascii_case(value);
                } else if feature.eq_ignore_ascii_case("prefers-contrast") {
                    ok = ok
                        && ((value.eq_ignore_ascii_case("more")
                            && contrast == ContrastPreference::More)
                            || (value.eq_ignore_ascii_case("no-preference")
                                && contrast == ContrastPreference::NoPreference));
                } else if feature.eq_ignore_ascii_case("hover") {
                    // Touch-first phone host (ADR-006): primary input
                    // cannot hover, so `(hover: none)` matches and
                    // `(hover: hover)` does not — hover-only desktop
                    // closures must not leak onto mobile (device-
                    // verified GitHub menu bug). `any-hover` still
                    // reports a hover-capable secondary pointer.
                    ok = ok && value.eq_ignore_ascii_case("none");
                } else if feature.eq_ignore_ascii_case("pointer") {
                    // Primary pointer is coarse (touch) on phones.
                    ok = ok && value.eq_ignore_ascii_case("coarse");
                } else if feature.eq_ignore_ascii_case("any-pointer") {
                    ok = ok
                        && (value.eq_ignore_ascii_case("fine")
                            || value.eq_ignore_ascii_case("coarse"));
                } else if feature.eq_ignore_ascii_case("prefers-reduced-motion") {
                    // The host reports motion allowed (no reduced-motion
                    // signal plumbed): `no-preference` matches,
                    // `reduce` never does.
                    ok = ok && value.eq_ignore_ascii_case("no-preference");
                } else if feature.eq_ignore_ascii_case("min-width")
                    || feature.eq_ignore_ascii_case("max-width")
                    || feature.eq_ignore_ascii_case("width")
                {
                    // `width:` with no prefix is an exact match in MQ3;
                    // treat unprefixed as min>=px && max<=px via the
                    // range path below by falling through with op `=`.
                    let Some(px) = parse_media_length_px(value) else {
                        // Unparseable value fails this condition;
                        // negated branches invert below instead of
                        // short-circuiting to false here.
                        ok = false;
                        rest = &rest[open + close + 1..];
                        continue;
                    };
                    let w = viewport_width as f32;
                    if feature.eq_ignore_ascii_case("min-width") {
                        ok = ok && w >= px;
                    } else if feature.eq_ignore_ascii_case("max-width") {
                        ok = ok && w <= px;
                    } else {
                        ok = ok && (w - px).abs() < 0.5;
                    }
                } else {
                    // Unknown feature fails this condition (negated
                    // branches invert at the end, per MQ4).
                    ok = false;
                }
            } else if !media_range_condition_matches(cond, viewport_width) {
                // Range syntax condition (no colon): `(width >= 768px)`,
                // `(768px <= width)`, `(width < 48rem)`,
                // `(0 <= width < 600px)`, bare `(hover)`, `(width)`.
                // Unrecognized shapes never match straight-line
                // (negated branches invert at the end, per MQ4).
                ok = false;
            }
            if !negate {
                // (negation applied below after straight-line eval)
            }
            rest = &rest[open + close + 1..];
        }
        if negate {
            !ok
        } else {
            ok
        }
    })
}

/// Parse a media length to px: `Npx`, `Nrem`/`Nem` (×16 root em —
/// the engine's fixed 16px root), or a bare number (px). `Nvw`/`Nvh`
/// resolve against the viewport width itself (the only dimension
/// this evaluator knows). Returns `None` for anything else
/// (percentages, `calc()`, keywords) — the caller must not match.
fn parse_media_length_px(value: &str) -> Option<f32> {
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    let lower = v.to_ascii_lowercase();
    // Order matters: `rem` before `em`, `px` plain.
    for (suffix, scale) in [("rem", 16.0f32), ("em", 16.0), ("px", 1.0)] {
        if let Some(num) = lower.strip_suffix(suffix) {
            return num.trim().parse::<f32>().ok().map(|n| n * scale);
        }
    }
    // Viewport-relative units need the width; the caller passes the
    // value only, so `vw` here means "percent of viewport width" and
    // is resolved by the range evaluator that knows the width. Bare
    // numbers are px. A trailing `vw`/`vh` is handled by returning
    // the raw percent and letting `media_range_condition_matches`
    // scale it — see there. Here, plain numbers only.
    v.parse::<f32>().ok()
}

/// Evaluate one MQ4 range condition (no colon) against the viewport
/// width. Recognized shapes (whitespace-tolerant, ASCII
/// case-insensitive):
/// - `(width)` — true when width > 0 (feature present and non-zero)
/// - `(width <op> LEN)` / `(LEN <op> width)` — single comparison
/// - `(LEN1 <op1> width <op2> LEN2)` — chained range
/// - bare `(hover)` / `(pointer)` — false on touch-first phones; `(any-hover)`/`(any-pointer)` true
///
/// Anything else (including `>=` in the wrong direction that would
/// invert, `>`/`>=` chains with three terms, unknown features)
/// returns `false`.
fn media_range_condition_matches(cond: &str, viewport_width: u32) -> bool {
    let c = cond.trim();
    if c.is_empty() {
        return false;
    }
    // Bare feature keywords: `(hover)` / `(pointer)` / `(any-hover)` /
    // `(any-pointer)` — host has a fine pointer, so they match.
    // `(width)` matches when the width is non-zero. MW4 boolean
    // context for `prefers-*` never matches here (needs a value).
    let lower = c.to_ascii_lowercase();
    if lower == "any-hover" || lower == "any-pointer" {
        // A hover-capable / fine secondary pointer may exist.
        return true;
    }
    if lower == "hover" || lower == "pointer" {
        // Primary pointer is touch (coarse, no hover) on phones:
        // bare `(hover)`/`(pointer)` mean "primary can hover / is
        // fine" per MQ4 boolean context — false here.
        return false;
    }
    if lower == "width" {
        return viewport_width > 0;
    }
    // Tokenize into terms separated by comparison operators. Terms
    // are `width`, lengths (`768px`, `48rem`, `600`), or `vw` lengths
    // (`50vw` = half the viewport width). Operators: `<`, `<=`, `>`,
    // `>=`, `=`.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Op {
        Lt,
        Le,
        Gt,
        Ge,
        Eq,
    }
    let w = viewport_width as f32;
    // Split on operators, keeping them. Two-char ops first.
    let mut terms: Vec<String> = Vec::new();
    let mut ops: Vec<Op> = Vec::new();
    let bytes = c.as_bytes();
    let mut i = 0usize;
    let mut start = 0usize;
    while i < bytes.len() {
        let (op, len) = match bytes[i] {
            b'<' if i + 1 < bytes.len() && bytes[i + 1] == b'=' => (Op::Le, 2),
            b'>' if i + 1 < bytes.len() && bytes[i + 1] == b'=' => (Op::Ge, 2),
            b'<' => (Op::Lt, 1),
            b'>' => (Op::Gt, 1),
            b'=' => (Op::Eq, 1),
            _ => {
                i += 1;
                continue;
            }
        };
        terms.push(c[start..i].trim().to_ascii_lowercase());
        ops.push(op);
        i += len;
        start = i;
    }
    terms.push(c[start..].trim().to_ascii_lowercase());
    if ops.is_empty() || terms.len() != ops.len() + 1 {
        return false;
    }
    // Resolve a term to px, or the sentinel for `width`.
    fn term_px(t: &str, w: f32) -> Option<f32> {
        if t == "width" {
            return Some(w);
        }
        if let Some(num) = t.strip_suffix("vw") {
            return num.trim().parse::<f32>().ok().map(|n| n * w / 100.0);
        }
        parse_media_length_px(t)
    }
    // Fail closed when any term is unresolvable or when `width`
    // appears more than once (malformed range).
    if terms.iter().filter(|t| *t == "width").count() != 1 {
        return false;
    }
    let mut values: Vec<f32> = Vec::with_capacity(terms.len());
    for t in &terms {
        match term_px(t, w) {
            Some(v) if v.is_finite() => values.push(v),
            _ => return false,
        }
    }
    // Chained comparisons must all hold: `a op1 b op2 c`.
    for ((&a, &b), &op) in values.iter().zip(values.iter().skip(1)).zip(ops.iter()) {
        let holds = match op {
            Op::Lt => a < b,
            Op::Le => a <= b,
            Op::Gt => a > b,
            Op::Ge => a >= b,
            Op::Eq => (a - b).abs() < 0.5,
        };
        if !holds {
            return false;
        }
    }
    true
}

/// 1-based position of `id` among its element siblings, plus the
/// element-sibling total (for child indexing), or `None`.
fn element_position(doc: &Document, id: NodeId) -> Option<(usize, usize)> {
    // Lane 53 (perf, lossless): count element siblings in place
    // instead of collecting a `Vec<NodeId>` per pseudo check.
    // Returns `(pos1, total)` — the 1-based index of `id` among its
    // element siblings and the element-sibling count — or `None`
    // when `id` is not an element child of its parent.
    let parent = doc.parent_of(id).unwrap_or(doc.document_node());
    let mut pos1 = 0usize;
    let mut total = 0usize;
    for &c in doc.children_of(parent) {
        if matches!(doc.node(c).map(|n| &n.data), Ok(NodeData::Element(_))) {
            total += 1;
            if c == id {
                pos1 = total;
            }
        }
    }
    if pos1 == 0 {
        None
    } else {
        Some((pos1, total))
    }
}

fn compound_matches(doc: &Document, id: NodeId, compound: &Compound) -> bool {
    let Ok(node) = doc.node(id) else { return false };
    let NodeData::Element(el) = &node.data else {
        return false;
    };
    if let Some(tag) = &compound.tag {
        if tag != "*" && !el.tag.eq_ignore_ascii_case(tag) {
            return false;
        }
    }
    for want_id in &compound.ids {
        if doc.get_attr(id, "id") != Some(want_id.as_str()) {
            return false;
        }
    }
    if !compound.classes.is_empty() {
        let class_attr = doc.get_attr(id, "class").unwrap_or("");
        // Lane 25: stream the class tokens instead of collecting a
        // `Vec<&str>` per element per match (cascade runs this for
        // every element × rule). Membership is the same token
        // equality as the old `have.contains` check.
        for want in &compound.classes {
            if !class_attr.split_whitespace().any(|t| t == want.as_str()) {
                return false;
            }
        }
    }
    for (name, want_val, op) in &compound.attrs {
        let Some(actual) = doc.get_attr(id, name) else {
            return false;
        };
        match (want_val, op) {
            (None, _) => {}
            (Some(want), AttrOp::Exists | AttrOp::Equals) if actual == want.as_str() => {}
            (Some(want), AttrOp::IncludesToken) => {
                if !actual.split_whitespace().any(|t| t == want.as_str()) {
                    return false;
                }
            }
            (Some(want), AttrOp::DashPrefix) => {
                if !(actual == want.as_str()
                    || actual
                        .strip_prefix(want.as_str())
                        .is_some_and(|rest| rest.starts_with('-')))
                {
                    return false;
                }
            }
            (Some(want), AttrOp::Prefix) => {
                if !actual.starts_with(want.as_str()) {
                    return false;
                }
            }
            (Some(want), AttrOp::Suffix) => {
                if !actual.ends_with(want.as_str()) {
                    return false;
                }
            }
            (Some(want), AttrOp::Substring) => {
                if !actual.contains(want.as_str()) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    for pseudo in &compound.pseudos {
        match pseudo {
            Pseudo::FirstChild => {
                // `false` when absent — the same result as the old
                // `sibs.first() != Some(&id)` check.
                if !matches!(element_position(doc, id), Some((1, _))) {
                    return false;
                }
            }
            Pseudo::LastChild => {
                if !matches!(element_position(doc, id), Some((p, t)) if p == t) {
                    return false;
                }
            }
            Pseudo::NthChild(a, b) => {
                // `None` (not an element child) fails — the same
                // result as the old `position` lookup on the
                // collected sibling list.
                let Some((pos1, _)) = element_position(doc, id) else {
                    return false;
                };
                if !nth_matches(*a, *b, pos1 as i32) {
                    return false;
                }
            }
            Pseudo::Hover => return false, // no pointer in static compute
            Pseudo::Never => return false, // dynamic/form state, static compute
            Pseudo::Open => {
                if doc.get_attr(id, "open").is_none() {
                    return false;
                }
            }
            Pseudo::PopoverOpen => {
                // Open popover: `popover` present AND open state.
                // Static model has no popover stack; treat explicit
                // `open` attr (or JS-set `data-popover-open`) as open.
                if doc.get_attr(id, "popover").is_none()
                    || (doc.get_attr(id, "open").is_none()
                        && doc.get_attr(id, "data-popover-open").is_none())
                {
                    return false;
                }
            }
            Pseudo::Checked => {
                if doc.get_attr(id, "checked").is_none() {
                    return false;
                }
            }
            Pseudo::Disabled => {
                if doc.get_attr(id, "disabled").is_none() {
                    return false;
                }
            }
            Pseudo::Enabled => {
                if doc.get_attr(id, "disabled").is_some() {
                    return false;
                }
            }
            Pseudo::Where(list) | Pseudo::Is(list) => {
                if !list.iter().any(|sel| matches_selector(doc, id, sel)) {
                    return false;
                }
            }
            Pseudo::Not(list) => {
                if list.iter().any(|sel| matches_selector(doc, id, sel)) {
                    return false;
                }
            }
            Pseudo::Has(list, child_only) => {
                if !has_matching_descendant(doc, id, list, *child_only) {
                    return false;
                }
            }
            Pseudo::Empty => {
                let mut has_content = false;
                for &child in doc.children_of(id) {
                    match doc.node(child).map(|n| &n.data) {
                        Ok(NodeData::Element(_)) => {
                            has_content = true;
                            break;
                        }
                        Ok(NodeData::Text(t)) if !t.is_empty() => {
                            has_content = true;
                            break;
                        }
                        _ => {}
                    }
                }
                if has_content {
                    return false;
                }
            }
        }
    }
    true
}

/// `:has()` descendant search: any descendant (or, when
/// `child_only`, any direct child element) matching any inner
/// compound. Depth is unbounded but the walk is the subtree only.
fn has_matching_descendant(
    doc: &Document,
    id: NodeId,
    list: &[Compound],
    child_only: bool,
) -> bool {
    fn walk(
        doc: &Document,
        root: NodeId,
        list: &[Compound],
        child_only: bool,
        depth: usize,
    ) -> bool {
        if depth >= 64 {
            return false;
        }
        for &child in doc.children_of(root) {
            let is_element = matches!(doc.node(child).map(|n| &n.data), Ok(NodeData::Element(_)));
            if is_element && list.iter().any(|inner| compound_matches(doc, child, inner)) {
                return true;
            }
            if !child_only && is_element && walk(doc, child, list, child_only, depth + 1) {
                return true;
            }
        }
        false
    }
    walk(doc, id, list, child_only, 0)
}

/// Find the attribute operator in an attribute-selector body:
/// returns `(op, byte-offset-of-`=`)` for `=`, `~=`, `|=`, `^=`,
/// `$=`, `*=` (the `=` position, so the name is `inner[..pos]`), or
/// `(Exists, None)` for bare presence. The first `=` wins (values
/// may contain `=` inside quotes — quoted `=` before the operator
/// is vanishingly rare; the tolerant fallback is presence).
fn find_attr_operator(inner: &str) -> (AttrOp, Option<usize>) {
    let bytes = inner.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'=' {
            let op = if idx == 0 {
                AttrOp::Equals
            } else {
                match bytes[idx - 1] {
                    b'~' => AttrOp::IncludesToken,
                    b'|' => AttrOp::DashPrefix,
                    b'^' => AttrOp::Prefix,
                    b'$' => AttrOp::Suffix,
                    b'*' => AttrOp::Substring,
                    _ => AttrOp::Equals,
                }
            };
            let pos = if op == AttrOp::Equals { idx } else { idx - 1 };
            return (op, Some(pos));
        }
    }
    (AttrOp::Exists, None)
}

fn nth_matches(a: i32, b: i32, pos1: i32) -> bool {
    if a == 0 {
        return pos1 == b;
    }
    let diff = pos1 - b;
    if a > 0 {
        diff >= 0 && diff % a == 0
    } else {
        diff <= 0 && diff % a == 0
    }
}

/// Does `selector` match element `id`? Rightmost compound anchors at `id`.
pub fn matches_selector(doc: &Document, id: NodeId, selector: &Selector) -> bool {
    if selector.parts.is_empty() {
        return false;
    }
    match_from(doc, id, &selector.parts, selector.parts.len() - 1)
}

fn match_from(
    doc: &Document,
    id: NodeId,
    parts: &[(Compound, Option<Combinator>)],
    idx: usize,
) -> bool {
    let (compound, _) = &parts[idx];
    if !compound_matches(doc, id, compound) {
        return false;
    }
    if idx == 0 {
        return true;
    }
    let comb = parts[idx].1.unwrap_or(Combinator::Descendant);
    match comb {
        Combinator::Child => match doc.parent_of(id) {
            Some(parent) => match_from(doc, parent, parts, idx - 1),
            None => false,
        },
        Combinator::Descendant => {
            let mut cursor = doc.parent_of(id);
            while let Some(ancestor) = cursor {
                if match_from(doc, ancestor, parts, idx - 1) {
                    return true;
                }
                cursor = doc.parent_of(ancestor);
            }
            false
        }
        Combinator::Adjacent => match previous_element_sibling(doc, id) {
            Some(prev) => match_from(doc, prev, parts, idx - 1),
            None => false,
        },
        Combinator::GeneralSibling => {
            let mut cursor = previous_element_sibling(doc, id);
            while let Some(prev) = cursor {
                if match_from(doc, prev, parts, idx - 1) {
                    return true;
                }
                cursor = previous_element_sibling(doc, prev);
            }
            false
        }
    }
}

fn previous_element_sibling(doc: &Document, id: NodeId) -> Option<NodeId> {
    let parent = doc.parent_of(id)?;
    let children = doc.children_of(parent);
    let pos = children.iter().position(|&c| c == id)?;
    children[..pos]
        .iter()
        .rev()
        .copied()
        .find(|&c| matches!(doc.node(c).map(|n| &n.data), Ok(NodeData::Element(_))))
}

/// Inherited properties (CSS2.1 § inheritance subset).
/// Lane 27: kept as documentation of the inherited set copied
/// directly in `compute_styles` (no per-element Declaration build).
#[allow(dead_code)]
const INHERITED: &[&str] = &[
    "color",
    "font-family",
    "font-size",
    "font-weight",
    "line-height",
    "text-align",
    "text-indent",
    "visibility",
    "direction",
];

fn parse_single_grid_track(tok: &str) -> GridTrack {
    let t = tok.trim();
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("minmax(") && t.ends_with(')') {
        let inner = &t[7..t.len() - 1];
        let mut depth = 0usize;
        let mut comma = None;
        for (idx, ch) in inner.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    comma = Some(idx);
                    break;
                }
                _ => {}
            }
        }
        if let Some(pos) = comma {
            return parse_single_grid_track(&inner[pos + 1..]);
        }
    }
    if lower == "auto"
        || lower == "min-content"
        || lower == "max-content"
        || lower.starts_with("fit-content(")
    {
        return GridTrack::Auto;
    }
    if let Some(num) = lower.strip_suffix("fr") {
        if let Ok(f) = num.trim().parse::<f32>() {
            if f.is_finite() && f >= 0.0 {
                return GridTrack::Fr(f);
            }
        }
    }
    if let Some(len) = parse_length(t) {
        if !matches!(
            len,
            Length::Auto
                | Length::NoneKw
                | Length::FitContent
                | Length::MinContent
                | Length::MaxContent
        ) {
            return GridTrack::Fixed(len);
        }
    }
    GridTrack::Auto
}

fn parse_grid_line_token(tok: &str) -> (Option<i32>, Option<i32>) {
    let t = tok.trim().to_ascii_lowercase();
    if let Some(rest) = t.strip_prefix("span") {
        let n = rest.trim().parse::<i32>().ok().filter(|n| *n >= 1);
        return (None, n);
    }
    let line = t.parse::<i32>().ok().filter(|n| *n != 0);
    (line, None)
}

fn parse_grid_areas(value: &str) -> Vec<GridArea> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut i = 0usize;
    let bytes = value.as_bytes();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i] != b'"' && bytes[i] != b'\'' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let row_str = &value[start..i];
        if i < bytes.len() {
            i += 1;
        }
        let toks: Vec<String> = row_str.split_whitespace().map(|t| t.to_string()).collect();
        if !toks.is_empty() {
            rows.push(toks);
        }
    }
    let mut out: Vec<GridArea> = Vec::new();
    for (r, cols) in rows.iter().enumerate() {
        for (c, name) in cols.iter().enumerate() {
            if name.chars().all(|ch| ch == '.') {
                continue;
            }
            if let Some(area) = out.iter_mut().find(|a| a.name == *name) {
                area.col_start = area.col_start.min(c);
                area.col_end = area.col_end.max(c + 1);
                area.row_start = area.row_start.min(r);
                area.row_end = area.row_end.max(r + 1);
            } else {
                out.push(GridArea {
                    name: name.clone(),
                    col_start: c,
                    col_end: c + 1,
                    row_start: r,
                    row_end: r + 1,
                });
            }
        }
    }
    out
}

fn parse_grid_tracks(value: &str) -> Vec<GridTrack> {
    let v = value.trim();
    if v.is_empty() || kw_eq(v, "none") {
        return Vec::new();
    }
    let mut tracks = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    let push_tok = |tok: &str, out: &mut Vec<GridTrack>| {
        let t = tok.trim();
        if t.is_empty() {
            return;
        }
        let lower = t.to_ascii_lowercase();
        if lower.starts_with("repeat(") && t.ends_with(')') {
            let inner = &t[7..t.len() - 1];
            if let Some((count_s, pat_s)) = inner.split_once(',') {
                if let Ok(n) = count_s.trim().parse::<usize>() {
                    let count = n.clamp(1, 24);
                    let sub = parse_grid_tracks(pat_s);
                    for _ in 0..count {
                        for tr in &sub {
                            if out.len() >= 24 {
                                return;
                            }
                            out.push(*tr);
                        }
                    }
                    return;
                }
            }
        }
        if out.len() < 24 {
            out.push(parse_single_grid_track(t));
        }
    };
    for (idx, ch) in v.char_indices() {
        match ch {
            '(' => {
                if start.is_none() {
                    start = Some(idx);
                }
                depth += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
            }
            c if c.is_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    push_tok(&v[s..idx], &mut tracks);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    if let Some(s) = start {
        push_tok(&v[s..], &mut tracks);
    }
    tracks
}

/// Extract the first `url(...)` reference from a CSS value
/// (`background-image`, `background`, `list-style-image`, …):
/// quotes optional, whitespace-tolerant, ASCII case-insensitive
/// `url(`. Returns the raw reference (still relative to the
/// stylesheet base — resolution happens in the engine load path).
fn extract_css_url(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    if bytes.len() < 4 {
        return None;
    }
    let mut i = 0usize;
    while i + 3 < bytes.len() {
        if bytes[i].eq_ignore_ascii_case(&b'u')
            && bytes[i + 1].eq_ignore_ascii_case(&b'r')
            && bytes[i + 2].eq_ignore_ascii_case(&b'l')
            && bytes[i + 3] == b'('
        {
            let start = i + 4;
            // Find the matching close paren (nested parens counted
            // for data URIs containing `(` — rare but legal).
            let mut depth = 1i32;
            let mut j = start;
            while j < bytes.len() {
                match bytes[j] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            if j >= bytes.len() {
                return None;
            }
            let inner = value[start..j].trim();
            let inner = inner
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| inner.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .unwrap_or(inner)
                .trim();
            if inner.is_empty() {
                return None;
            }
            return Some(inner.to_string());
        }
        i += 1;
    }
    None
}

fn extract_gradient_color(value: &str) -> Option<Color> {
    let lower = value.to_ascii_lowercase();
    let idx = lower.find("gradient(")?;
    let inner = value[idx + 9..].split(')').next().unwrap_or("");
    for part in inner.split(',') {
        let tok = part.split_whitespace().next().unwrap_or("");
        if let Some(c) = parse_color(tok) {
            return Some(c);
        }
    }
    None
}

/// Apply one cascaded declaration to a computed style (typed subset;
/// unknown properties are ignored by design — layout reads only these).
fn apply_declaration(
    style: &mut ComputedStyle,
    property: &str,
    value: &str,
    parent_font_size: f32,
) {
    // Lane 50 (A3/FR-A2, X3/FR-X2 lossless): borrowed-slice apply —
    // `property`/`value` are read-only `&str`s (the remapped
    // property rides in a local `Cow`), so the cascade loop allocates
    // nothing per winner beyond the remap itself. Retained only
    // where the computed style must own the text (font-family /
    // text-align / visibility / unicode-bidi), exactly as before.
    let _ = parent_font_size;
    match property {
        "display" => {
            if let Some(d) = Display::parse(value) {
                style.display = d;
            }
        }
        "color" => {
            let v = value.trim();
            if v.eq_ignore_ascii_case("currentcolor")
                || v.eq_ignore_ascii_case("inherit")
                || v.eq_ignore_ascii_case("unset")
            {
                // currentColor/inherit/unset resolve to the inherited
                // color already copied into style before winners.
            } else if let Some(c) = parse_color(v) {
                style.color = c;
            }
        }
        "background-color" | "background" | "background-image" => {
            if property == "background" || property == "background-image" {
                // Capture the first `url(...)` (CSS Images) for the
                // engine's background-image fetch/paint leg. Gradients
                // (`linear-gradient(...)`) paint as their first color
                // stop fallback below, exactly as before.
                if style.background_image_url.is_none() {
                    style.background_image_url = extract_css_url(value);
                }
                // Simplified: first color token wins (including gradient stop fallback).
                // Use paren-aware splitting so `rgba(...)` and `color-mix(...)` stay intact.
                let mut found = false;
                for token in split_top_level_whitespace(value) {
                    if let Some(c) = parse_color(token) {
                        style.background_color = c;
                        found = true;
                        break;
                    }
                }
                if !found {
                    if let Some(c) = extract_gradient_color(value) {
                        style.background_color = c;
                    }
                }
            } else if let Some(c) = parse_color(value) {
                style.background_color = c;
            }
        }
        "background-position" => {
            let mut toks = value.split_whitespace();
            let parse_pos = |t: &str, fs: f32| -> Option<f32> {
                let s = t.trim();
                if s == "0" || s.eq_ignore_ascii_case("left") || s.eq_ignore_ascii_case("top") {
                    return Some(0.0);
                }
                if let Some(p) = s.strip_suffix("px") {
                    p.trim().parse::<f32>().ok().filter(|v| v.is_finite())
                } else if let Some(r) = s.strip_suffix("rem") {
                    r.trim()
                        .parse::<f32>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .map(|v| v * 16.0)
                } else if let Some(e) = s.strip_suffix("em") {
                    e.trim()
                        .parse::<f32>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .map(|v| v * fs)
                } else {
                    None
                }
            };
            if let Some(tx) = toks.next() {
                if let Some(px) = parse_pos(tx, style.font_size) {
                    style.background_position_x = px;
                }
            }
            if let Some(ty) = toks.next() {
                if let Some(py) = parse_pos(ty, style.font_size) {
                    style.background_position_y = py;
                }
            }
        }
        "background-size" => {
            if let Some(first) = value.split_whitespace().next() {
                if let Some(pct) = first.strip_suffix('%') {
                    if let Ok(v) = pct.trim().parse::<f32>() {
                        if v.is_finite() && v > 0.0 {
                            style.background_size_pct_w = Some(v / 100.0);
                        }
                    }
                }
            }
        }
        "font-size" => {
            if let Some(len) = parse_length(value) {
                style.font_size = match len {
                    Length::Px(v) => v,
                    Length::Em(v) => v * parent_font_size,
                    Length::Percent(v) => parent_font_size * v / 100.0,
                    _ => style.font_size,
                };
            }
        }
        "font-weight" => {
            let v = value.trim();
            style.font_weight = if kw_eq(v, "bold") || kw_eq(v, "bolder") {
                700
            } else if kw_eq(v, "normal") || kw_eq(v, "lighter") {
                400
            } else {
                v.parse().unwrap_or(style.font_weight)
            };
        }
        "font-family" => style.font_family = value.trim().to_string(),
        "line-height" => {
            let trimmed = value.trim();
            if kw_eq(trimmed, "normal") {
                style.line_height = 1.2;
            } else if let Ok(v) = trimmed.parse::<f32>() {
                if v.is_finite() && v >= 0.0 {
                    style.line_height = v;
                }
            } else if let Some(len) = parse_length(trimmed) {
                let fs = style.font_size.max(1.0);
                let mult = match len {
                    Length::Px(px) => px / fs,
                    Length::Em(em) => em,
                    Length::Rem(rem) => (rem * 16.0) / fs,
                    Length::Percent(pct) => pct / 100.0,
                    _ => -1.0,
                };
                if mult.is_finite() && mult >= 0.0 {
                    style.line_height = mult;
                }
            }
        }
        "text-indent" => {
            if let Some(l) = parse_length(value) {
                style.text_indent = l;
            }
        }
        "text-align" => {
            if kw_eq(value, "left") {
                style.text_align = "left".to_string();
            } else if kw_eq(value, "right") {
                style.text_align = "right".to_string();
            } else if kw_eq(value, "center") {
                style.text_align = "center".to_string();
            } else if kw_eq(value, "justify") {
                style.text_align = "justify".to_string();
            } else if kw_eq(value, "start") {
                style.text_align = "start".to_string();
            } else if kw_eq(value, "end") {
                style.text_align = "end".to_string();
            }
        }
        "visibility" => {
            if kw_eq(value, "visible") {
                style.visibility = "visible".to_string();
            } else if kw_eq(value, "hidden") {
                style.visibility = "hidden".to_string();
            }
        }
        "pointer-events" => {
            style.pointer_events_none = kw_eq(value, "none");
        }
        "white-space" => {
            let v = value.trim().to_ascii_lowercase();
            if matches!(
                v.as_str(),
                "normal" | "nowrap" | "pre" | "pre-wrap" | "pre-line" | "break-spaces"
            ) {
                style.white_space = v;
            }
        }
        "width" => {
            if let Some(l) = parse_length(value) {
                style.width = l;
            }
        }
        "height" => {
            if let Some(l) = parse_length(value) {
                style.height = l;
            }
        }
        "margin-top" => {
            if let Some(l) = parse_length(value) {
                style.margin_top = l;
            }
        }
        "margin-right" => {
            if let Some(l) = parse_length(value) {
                style.margin_right = l;
            }
        }
        "margin-bottom" => {
            if let Some(l) = parse_length(value) {
                style.margin_bottom = l;
            }
        }
        "margin-left" => {
            if let Some(l) = parse_length(value) {
                style.margin_left = l;
            }
        }
        "padding-top" => {
            if let Some(l) = parse_length(value) {
                style.padding_top = l;
            }
        }
        "padding-right" => {
            if let Some(l) = parse_length(value) {
                style.padding_right = l;
            }
        }
        "padding-bottom" => {
            if let Some(l) = parse_length(value) {
                style.padding_bottom = l;
            }
        }
        "padding-left" => {
            if let Some(l) = parse_length(value) {
                style.padding_left = l;
            }
        }
        "box-sizing" => {
            if kw_eq(value, "content-box") {
                style.box_sizing = BoxSizing::ContentBox;
            } else if kw_eq(value, "border-box") {
                style.box_sizing = BoxSizing::BorderBox;
            }
        }
        "float" => {
            if let Some(f) = Float::parse(value) {
                style.float = f;
            }
        }
        "clear" => {
            if let Some(c) = Clear::parse(value) {
                style.clear = c;
            }
        }
        "position" => {
            if let Some(p) = Position::parse(value) {
                style.position = p;
            }
        }
        "top" => {
            if let Some(l) = parse_length(value) {
                style.top = l;
            }
        }
        "right" => {
            if let Some(l) = parse_length(value) {
                style.right = l;
            }
        }
        "bottom" => {
            if let Some(l) = parse_length(value) {
                style.bottom = l;
            }
        }
        "left" => {
            if let Some(l) = parse_length(value) {
                style.left = l;
            }
        }
        "flex-direction" => {
            if let Some(d) = FlexDirection::parse(value) {
                style.flex_direction = d;
            }
        }
        "flex-wrap" => {
            if let Some(w) = FlexWrap::parse(value) {
                style.flex_wrap = w;
            }
        }
        "justify-content" => {
            if let Some(j) = JustifyContent::parse(value) {
                style.justify_content = j;
            }
        }
        "align-items" => {
            if let Some(a) = AlignItems::parse(value) {
                style.align_items = a;
            }
        }
        "justify-items" => {
            if let Some(j) = AlignItems::parse(value) {
                style.justify_items = j;
            }
        }
        "place-items" => {
            let mut toks = value.split_whitespace();
            if let Some(first) = toks.next() {
                if let Some(a) = AlignItems::parse(first) {
                    style.align_items = a;
                    style.justify_items = toks.next().and_then(AlignItems::parse).unwrap_or(a);
                }
            }
        }
        "align-self" => {
            if let Some(a) = AlignSelf::parse(value) {
                style.align_self = a;
            }
        }
        "flex-grow" => {
            if let Ok(v) = value.trim().parse::<f32>() {
                if v.is_finite() {
                    style.flex_grow = v.max(0.0);
                }
            }
        }
        "flex-shrink" => {
            if let Ok(v) = value.trim().parse::<f32>() {
                if v.is_finite() {
                    style.flex_shrink = v.max(0.0);
                }
            }
        }
        "flex-basis" => {
            if let Some(l) = parse_length(value) {
                style.flex_basis = l;
            }
        }
        "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width" => {
            let idx = border_side_index(property);
            if let Some(l) = parse_border_width(value) {
                style.border_width[idx] = l;
            }
        }
        "border-top-style" | "border-right-style" | "border-bottom-style" | "border-left-style" => {
            let idx = border_side_index(property);
            if let Some(s) = parse_border_style(value) {
                style.border_style[idx] = s;
            }
        }
        "border-top-color" | "border-right-color" | "border-bottom-color" | "border-left-color" => {
            let idx = border_side_index(property);
            if value.trim().eq_ignore_ascii_case("currentcolor") {
                style.border_color[idx] = None;
            } else if let Some(c) = parse_color(value) {
                style.border_color[idx] = Some(c);
            }
        }
        "opacity" => {
            if let Ok(v) = value.trim().parse::<f32>() {
                if v.is_finite() {
                    style.opacity = v.clamp(0.0, 1.0);
                }
            }
        }
        "transform" => {
            if let Some(list) = parse_transform(value) {
                style.transform = list;
            }
        }
        "transform-origin" => {
            if let Some(o) = parse_transform_origin(value) {
                style.transform_origin = o;
            }
        }
        "transition" => {
            style.transitions = parse_transitions(value);
        }
        "animation" => {
            style.animation = parse_animation(value);
        }
        "direction" => {
            if let Some(d) = Direction::parse(value) {
                style.direction = d;
            }
        }
        "unicode-bidi" => {
            for kw in [
                "normal",
                "embed",
                "bidi-override",
                "isolate",
                "isolate-override",
                "plaintext",
            ] {
                if kw_eq(value, kw) {
                    style.unicode_bidi = kw.to_string();
                    break;
                }
            }
        }
        "min-width" => {
            if let Some(len) = parse_length(value) {
                style.min_width = len;
            }
        }
        "max-width" => {
            if let Some(len) = parse_length(value) {
                style.max_width = len;
            }
        }
        "min-height" => {
            if let Some(len) = parse_length(value) {
                style.min_height = len;
            }
        }
        "max-height" => {
            if let Some(len) = parse_length(value) {
                style.max_height = len;
            }
        }
        "gap" => {
            let mut parts = value.split_whitespace();
            if let Some(first) = parts.next().and_then(parse_length) {
                style.row_gap = first;
                style.column_gap = parts.next().and_then(parse_length).unwrap_or(first);
            }
        }
        "row-gap" => {
            if let Some(len) = parse_length(value) {
                style.row_gap = len;
            }
        }
        "column-gap" => {
            if let Some(len) = parse_length(value) {
                style.column_gap = len;
            }
        }
        "border-radius" => {
            if let Some(first) = value.split_whitespace().next().and_then(parse_length) {
                let (vh, vw) = calc_viewport();
                if let Some(px) = first.value_px(parent_font_size, vh, vw) {
                    if px.is_finite() {
                        style.border_radius = px.max(0.0);
                    }
                }
            }
        }
        "overflow" | "overflow-x" | "overflow-y" => {
            let v = value.trim();
            style.overflow_hidden =
                kw_eq(v, "hidden") || kw_eq(v, "clip") || kw_eq(v, "scroll") || kw_eq(v, "auto");
        }
        "clip" => {
            // Legacy clip: only a zero-area rect fully clips.
            let v = value.trim().to_ascii_lowercase();
            style.clip_hidden = v.starts_with("rect(")
                && v.contains("0")
                && !v.contains(|c: char| c.is_ascii_digit() && c != '0');
        }
        "clip-path" => {
            // Modern clip-path: only inset(50%) (or larger) fully
            // clips this subset; other shapes stay unclipped.
            let v = value.trim().to_ascii_lowercase();
            style.clip_hidden = v.starts_with("inset(")
                && v[6..]
                    .trim_end_matches(')')
                    .split_whitespace()
                    .all(|t| t == "50%" || t == "50.0%" || t == "500%")
                && v[6..].contains("50%");
        }
        "text-decoration" | "text-decoration-line" => {
            let v = value.trim().to_ascii_lowercase();
            if v.contains("none") {
                style.underline = false;
                style.line_through = false;
            } else {
                if v.contains("underline") {
                    style.underline = true;
                }
                if v.contains("line-through") {
                    style.line_through = true;
                }
            }
        }
        "z-index" => {
            let v = value.trim();
            if kw_eq(v, "auto") {
                style.z_index = None;
            } else if let Ok(z) = v.parse::<i32>() {
                style.z_index = Some(z);
            }
        }
        "grid-template-columns" => {
            let tracks = parse_grid_tracks(value);
            style.grid_columns = tracks.len().min(24);
            style.grid_template_columns = tracks;
        }
        "grid-column" => {
            let v = value.trim();
            let (a, b) = v
                .split_once('/')
                .map(|(a, b)| (a.trim(), Some(b.trim())))
                .unwrap_or((v, None));
            let (al, asp) = parse_grid_line_token(a);
            if let Some(line) = al {
                style.grid_column_start = Some(line);
                style.grid_column_start_name = None;
            }
            if let Some(span) = asp {
                style.grid_column_span = Some(span);
            }
            if let Some(bs) = b {
                let (bl, bsp) = parse_grid_line_token(bs);
                if let Some(line) = bl {
                    if style.grid_column_start.is_some() {
                        style.grid_column_end = Some(line);
                        style.grid_column_end_name = None;
                    } else {
                        style.grid_column_start = Some(line);
                        style.grid_column_start_name = None;
                    }
                }
                if let Some(span) = bsp {
                    style.grid_column_span = Some(span);
                }
            }
        }
        "grid-column-start" => {
            let (line, span) = parse_grid_line_token(value);
            if line.is_some() || span.is_some() {
                style.grid_column_start = line;
                style.grid_column_start_name = None;
                if span.is_some() {
                    style.grid_column_span = span;
                }
            } else {
                let name = value.trim().to_ascii_lowercase();
                if !name.is_empty() && name != "auto" {
                    style.grid_column_start_name = Some(name);
                    style.grid_column_start = None;
                }
            }
        }
        "grid-column-end" => {
            let (line, span) = parse_grid_line_token(value);
            if line.is_some() || span.is_some() {
                style.grid_column_end = line;
                style.grid_column_end_name = None;
                if span.is_some() {
                    style.grid_column_span = span;
                }
            } else {
                let name = value.trim().to_ascii_lowercase();
                if !name.is_empty() && name != "auto" {
                    style.grid_column_end_name = Some(name);
                    style.grid_column_end = None;
                }
            }
        }
        "grid-area" => {
            let name = value
                .split('/')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if !name.is_empty()
                && name != "auto"
                && !name
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit() || c == '-')
            {
                style.grid_column_start_name = Some(name.clone());
                style.grid_column_end_name = Some(name);
            }
        }
        "grid-template-areas" => {
            style.grid_template_areas = parse_grid_areas(value);
        }
        "aspect-ratio" => {
            let v = value.trim();
            if kw_eq(v, "auto") {
                style.aspect_ratio = None;
            } else if let Some((a, b)) = v.split_once('/') {
                if let (Ok(w), Ok(h)) = (a.trim().parse::<f32>(), b.trim().parse::<f32>()) {
                    if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
                        style.aspect_ratio = Some(w / h);
                    }
                }
            } else if let Ok(r) = v.parse::<f32>() {
                if r.is_finite() && r > 0.0 {
                    style.aspect_ratio = Some(r);
                }
            }
        }
        "box-shadow" => {
            let v = value.trim();
            if kw_eq(v, "none") {
                style.box_shadow = None;
            } else {
                let mut lengths: Vec<f32> = Vec::new();
                let mut color: Option<Color> = None;
                let mut ok = true;
                for token in v.split_whitespace() {
                    if let Some(len) = parse_length(token) {
                        match len {
                            Length::Px(x) => lengths.push(x),
                            _ => lengths.push(0.0),
                        }
                    } else if let Some(c) = parse_color(token) {
                        color = Some(c);
                    } else if !token.eq_ignore_ascii_case("inset") {
                        ok = false;
                    }
                }
                if ok && (lengths.len() == 2 || lengths.len() == 3 || lengths.len() == 4) {
                    let ox = lengths[0];
                    let oy = lengths[1];
                    let blur = lengths.get(2).copied().unwrap_or(0.0).max(0.0);
                    let spread = lengths.get(3).copied().unwrap_or(0.0);
                    style.box_shadow = Some(BoxShadow {
                        offset_x: ox,
                        offset_y: oy,
                        blur_radius: blur,
                        spread_radius: spread,
                        color: color.unwrap_or(Color {
                            r: 0,
                            g: 0,
                            b: 0,
                            a: 64,
                        }),
                    });
                }
            }
        }
        _ => {}
    }
}

fn border_side_index(property: &str) -> usize {
    if property.contains("-top-") {
        0
    } else if property.contains("-right-") {
        1
    } else if property.contains("-bottom-") {
        2
    } else {
        3
    }
}

// ---- A9 parse helpers (tolerant; bad input => None/empty, never panic) ----

fn split_top_level_commas(v: &str) -> Vec<String> {
    // Lane 35 (perf, lossless): borrow `&str` ranges of the input
    // instead of pushing every char into a scratch `String` and
    // re-allocating on `trim().to_string()` per part. Output is
    // identical: each emitted part is the same trimmed slice and the
    // same non-empty trailing part is kept.
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start: Option<usize> = None;
    for (idx, ch) in v.char_indices() {
        match ch {
            '(' => {
                depth += 1;
                if start.is_none() {
                    start = Some(idx);
                }
            }
            ')' => {
                depth = (depth - 1).max(0);
                if start.is_none() {
                    start = Some(idx);
                }
            }
            ',' if depth == 0 => {
                let part = start.map_or("", |s| &v[s..idx]).trim();
                if !part.is_empty() || start.is_some() {
                    // Legacy pushed `cur.trim().to_string()` even when
                    // the trimmed part is empty at a comma boundary.
                    out.push(part.to_string());
                } else {
                    // Leading comma with no preceding chars: legacy
                    // pushed "" too (`cur` empty -> `""`).
                    out.push(String::new());
                }
                start = None;
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    if let Some(s) = start {
        let part = v[s..].trim();
        if !part.is_empty() {
            out.push(part.to_string())
        }
    }
    out
}

fn tokenize_ws_paren(v: &str) -> Vec<String> {
    // Lane 35 (perf, lossless): borrow `&str` ranges instead of
    // per-char `push` into a scratch `String`. Tokens are the same
    // contiguous non-whitespace (at depth 0) runs of the input; a
    // whitespace char at depth 0 ends the current run exactly as the
    // old `mem::take` did, and parens/whitespace inside parens stay
    // part of the run.
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start: Option<usize> = None;
    for (idx, ch) in v.char_indices() {
        match ch {
            '(' => {
                depth += 1;
                if start.is_none() {
                    start = Some(idx);
                }
            }
            ')' => {
                depth = (depth - 1).max(0);
                if start.is_none() {
                    start = Some(idx);
                }
            }
            c if c.is_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    out.push(v[s..idx].to_string());
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    if let Some(s) = start {
        out.push(v[s..].to_string())
    }
    out
}

fn parse_angle(v: &str) -> Option<f32> {
    let s = v.trim();
    if let Some(n) = strip_ascii_case_insensitive_suffix(s, "deg") {
        return n.trim().parse().ok();
    }
    // `grad` must precede `rad`: "100grad" also ends in "rad", and
    // stripping that first would leave "100g" unparseable.
    if let Some(n) = strip_ascii_case_insensitive_suffix(s, "grad") {
        // CSS grad: 400grad = 360deg (CSS Values 4 angle unit).
        return n.trim().parse::<f32>().ok().map(|g| g * 0.9);
    }
    if let Some(n) = strip_ascii_case_insensitive_suffix(s, "rad") {
        return n
            .trim()
            .parse::<f32>()
            .ok()
            .map(|r| r * 180.0 / std::f32::consts::PI);
    }
    if let Some(n) = strip_ascii_case_insensitive_suffix(s, "turn") {
        return n.trim().parse::<f32>().ok().map(|t| t * 360.0);
    }
    None
}

fn parse_time_ms(v: &str) -> Option<f32> {
    let s = v.trim();
    if let Some(n) = strip_ascii_case_insensitive_suffix(s, "ms") {
        return n.trim().parse().ok();
    }
    if let Some(n) = strip_ascii_case_insensitive_suffix(s, "s") {
        return n.trim().parse::<f32>().ok().map(|s2| s2 * 1000.0);
    }
    None
}

fn parse_transform(value: &str) -> Option<TransformList> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("none") || v.is_empty() {
        return Some(TransformList::default());
    }
    let mut fns = Vec::new();
    let mut rest = v;
    while !rest.trim().is_empty() {
        rest = rest.trim();
        let open = rest.find('(')?;
        let name_raw = rest[..open].trim();
        let close_rel = rest[open..].find(')')?;
        let close = open + close_rel;
        let args_str = &rest[open + 1..close];
        let args: Vec<String> = split_top_level_commas(args_str);
        let len_arg = |i: usize| -> Option<Length> { args.get(i).and_then(|a| parse_length(a)) };
        let num_arg = |i: usize| -> Option<f32> { args.get(i).and_then(|a| a.trim().parse().ok()) };
        let ang_arg = |i: usize| -> Option<f32> { args.get(i).and_then(|a| parse_angle(a)) };
        let f = match name_raw {
            n if n.eq_ignore_ascii_case("matrix") => {
                let a = Affine2 {
                    a: num_arg(0)?,
                    b: num_arg(1)?,
                    c: num_arg(2)?,
                    d: num_arg(3)?,
                    e: num_arg(4)?,
                    f: num_arg(5)?,
                };
                TransformFn::Matrix(a)
            }
            n if n.eq_ignore_ascii_case("translate") => TransformFn::Translate(
                len_arg(0)?,
                args.get(1)
                    .and_then(|a| parse_length(a))
                    .unwrap_or(Length::Px(0.0)),
            ),
            n if n.eq_ignore_ascii_case("translatex") => TransformFn::TranslateX(len_arg(0)?),
            n if n.eq_ignore_ascii_case("translatey") => TransformFn::TranslateY(len_arg(0)?),
            n if n.eq_ignore_ascii_case("scale") => {
                let sx = num_arg(0)?;
                let sy = if args.len() > 1 { num_arg(1)? } else { sx };
                TransformFn::Scale(sx, sy)
            }
            n if n.eq_ignore_ascii_case("scalex") => TransformFn::ScaleX(num_arg(0)?),
            n if n.eq_ignore_ascii_case("scaley") => TransformFn::ScaleY(num_arg(0)?),
            n if n.eq_ignore_ascii_case("rotate") => TransformFn::Rotate(ang_arg(0)?),
            n if n.eq_ignore_ascii_case("skewx") => TransformFn::SkewX(ang_arg(0)?),
            n if n.eq_ignore_ascii_case("skewy") => TransformFn::SkewY(ang_arg(0)?),
            // CSS Transforms 1: skew(ax [, ay]); ay defaults to 0.
            // `parse_angle` returns `Option` (not `Result`), so there is
            // no `.transpose()`; distinguish absent arg (default 0) from
            // present-but-invalid (drop the declaration via `?`).
            n if n.eq_ignore_ascii_case("skew") => {
                let ax = ang_arg(0)?;
                let ay = match args.get(1) {
                    Some(a) => parse_angle(a)?,
                    None => 0.0,
                };
                TransformFn::Skew(ax, ay)
            }
            _ => return None,
        };
        fns.push(f);
        rest = &rest[close + 1..];
    }
    Some(TransformList(fns))
}

fn parse_transform_origin(value: &str) -> Option<(f32, f32)> {
    let toks: Vec<String> = tokenize_ws_paren(value);
    if toks.is_empty() {
        return None;
    }
    let frac = |t: &str| -> Option<f32> {
        if kw_eq(t, "left") || kw_eq(t, "top") {
            Some(0.0)
        } else if kw_eq(t, "center") {
            Some(0.5)
        } else if kw_eq(t, "right") || kw_eq(t, "bottom") {
            Some(1.0)
        } else {
            t.trim_end_matches('%')
                .parse::<f32>()
                .ok()
                .map(|p| p / 100.0)
        }
    };
    let x = frac(&toks[0]).unwrap_or(0.5);
    let y = if toks.len() > 1 {
        frac(&toks[1]).unwrap_or(0.5)
    } else {
        0.5
    };
    Some((x, y))
}

fn parse_transitions(value: &str) -> Vec<Transition> {
    if value.trim().eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for part in split_top_level_commas(value) {
        let mut property = "all".to_string();
        let mut duration_ms = 0.0f32;
        let mut delay_ms = 0.0f32;
        let mut timing = TimingFunction::Ease;
        let mut times = 0usize;
        for tok in tokenize_ws_paren(&part) {
            if let Some(t) = parse_time_ms(&tok) {
                if times == 0 {
                    duration_ms = t.max(0.0)
                } else {
                    delay_ms = t
                }
                times += 1;
            } else if let Some(tf) = TimingFunction::parse(&tok) {
                timing = tf;
            } else if property == "all" && !tok.eq_ignore_ascii_case("all") {
                property = tok.to_ascii_lowercase();
            }
        }
        out.push(Transition {
            property,
            duration_ms,
            delay_ms,
            timing,
        });
    }
    out
}

fn parse_animation(value: &str) -> Option<AnimationSpec> {
    if value.trim().eq_ignore_ascii_case("none") || value.trim().is_empty() {
        return None;
    }
    let mut name: Option<String> = None;
    let mut duration_ms = 0.0f32;
    let mut delay_ms = 0.0f32;
    let mut timing = TimingFunction::Ease;
    let mut iteration_count = 1.0f32;
    let mut fill_mode = "none".to_string();
    let mut times = 0usize;
    for tok in tokenize_ws_paren(value) {
        if let Some(t) = parse_time_ms(&tok) {
            if times == 0 {
                duration_ms = t.max(0.0)
            } else {
                delay_ms = t
            }
            times += 1;
        } else if kw_eq(&tok, "infinite") {
            iteration_count = f32::INFINITY;
        } else if kw_matches(&tok, &["none", "forwards", "backwards", "both"]) {
            fill_mode = tok.trim().to_ascii_lowercase();
        } else if tok.trim().parse::<f32>().is_ok() {
            iteration_count = tok.trim().parse().unwrap_or(1.0);
        } else if let Some(tf) = TimingFunction::parse(&tok) {
            timing = tf;
        } else if name.is_none() {
            name = Some(tok.trim_matches(|c| c == '"' || c == '\'').to_string());
        }
    }
    Some(AnimationSpec {
        name: name?,
        duration_ms,
        delay_ms,
        timing,
        iteration_count,
        fill_mode,
    })
}

/// Keyframe percentage / from / to -> offset 0..1.
fn keyframe_offset(sel: &str) -> Option<f32> {
    let s = sel.trim();
    if kw_eq(s, "from") {
        Some(0.0)
    } else if kw_eq(s, "to") {
        Some(1.0)
    } else {
        s.strip_suffix('%')
            .and_then(|n| n.trim().parse::<f32>().ok())
            .map(|p| (p / 100.0).clamp(0.0, 1.0))
    }
}

fn parse_keyframes_block(name: &str, block: &str) -> Keyframes {
    let mut stops: Vec<KeyframeStop> = Vec::new();
    // Speedup (lane 40): same byte-slice scan as the stylesheet parser
    // above (delimiters are ASCII, slices land on char boundaries) —
    // no whole-block `Vec<char>` collect, no per-stop owned String
    // copies for the selector/declaration slices.
    let bytes = block.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        i = skip_css_ws(block, i);
        if i >= bytes.len() {
            break;
        }
        let sel_start = i;
        while i < bytes.len() && bytes[i] != b'{' && bytes[i] != b'}' {
            i += 1
        }
        if i >= bytes.len() || bytes[i] == b'}' {
            break;
        }
        let sel_text = &block[sel_start..i];
        i += 1;
        let decl_start = i;
        let mut depth = 1i32;
        while i < bytes.len() && depth > 0 {
            if bytes[i] == b'{' {
                depth += 1
            } else if bytes[i] == b'}' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            i += 1;
        }
        let decl_block = &block[decl_start..i.min(bytes.len())];
        if i < bytes.len() && bytes[i] == b'}' {
            i += 1
        }
        let mut opacity = None;
        let mut transform = None;
        for d in parse_declarations(decl_block) {
            match d.property.as_str() {
                "opacity" => {
                    opacity = d
                        .value
                        .trim()
                        .parse::<f32>()
                        .ok()
                        .map(|v| v.clamp(0.0, 1.0));
                }
                "transform" => {
                    transform = parse_transform(&d.value);
                }
                _ => {}
            }
        }
        for sel in sel_text.split(',') {
            if let Some(off) = keyframe_offset(sel) {
                stops.push(KeyframeStop {
                    offset: off,
                    opacity,
                    transform: transform.clone(),
                });
            }
        }
    }
    stops.sort_by(|a, b| {
        a.offset
            .partial_cmp(&b.offset)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Keyframes {
        name: name.to_string(),
        stops,
    }
}

/// Sampled animation state at `elapsed_ms` (A9): (opacity, transform affine).
/// Returns `None` when there is no active animation value.
pub fn sample_animation(
    spec: &AnimationSpec,
    kf: &Keyframes,
    base_opacity: f32,
    elapsed_ms: f32,
) -> Option<(f32, Affine2)> {
    if kf.stops.is_empty() || spec.duration_ms <= 0.0 || !elapsed_ms.is_finite() {
        return None;
    }
    let local = elapsed_ms - spec.delay_ms;
    if local < 0.0 {
        if spec.fill_mode == "backwards" || spec.fill_mode == "both" {
            let s = &kf.stops[0];
            return Some((s.opacity.unwrap_or(base_opacity), Affine2::IDENTITY));
        }
        return None;
    }
    let total = spec.duration_ms * spec.iteration_count;
    if local > total && spec.iteration_count.is_finite() {
        if spec.fill_mode == "forwards" || spec.fill_mode == "both" {
            let s = kf.stops.last()?;
            return Some((s.opacity.unwrap_or(base_opacity), Affine2::IDENTITY));
        }
        return None;
    }
    let progress = if spec.iteration_count.is_infinite() {
        (local % spec.duration_ms) / spec.duration_ms
    } else if local >= total {
        1.0
    } else {
        (local % spec.duration_ms) / spec.duration_ms
    };
    let eased = spec.timing.apply(progress);
    // Find bracketing stops.
    let mut lo = &kf.stops[0];
    let mut hi = kf.stops.last()?;
    for w in kf.stops.windows(2) {
        if eased >= w[0].offset && eased <= w[1].offset {
            lo = &w[0];
            hi = &w[1];
            break;
        }
    }
    if eased <= kf.stops[0].offset {
        lo = &kf.stops[0];
        hi = &kf.stops[0]
    }
    if eased >= kf.stops.last().map(|s| s.offset).unwrap_or(1.0) {
        lo = kf.stops.last()?;
        hi = lo
    }
    let span = hi.offset - lo.offset;
    let t = if span > 1e-9 {
        ((eased - lo.offset) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let o0 = lo.opacity.unwrap_or(base_opacity);
    let o1 = hi.opacity.unwrap_or(base_opacity);
    let opacity = o0 + (o1 - o0) * t;
    let affine = match (&lo.transform, &hi.transform) {
        (Some(a), Some(b)) => TransformList::interpolate(a, b, t, 16.0, 0.0, 0.0),
        (Some(a), None) => a.to_affine(16.0, 0.0, 0.0),
        (None, Some(b)) => b.to_affine(16.0, 0.0, 0.0),
        (None, None) => Affine2::IDENTITY,
    };
    Some((opacity, affine))
}

/// Transition progress for `property` at `elapsed_ms` (A9).
/// Returns eased t in \[0,1\], or 1.0 when no transition applies.
pub fn transition_progress(style: &ComputedStyle, property: &str, elapsed_ms: f32) -> f32 {
    if !elapsed_ms.is_finite() || elapsed_ms <= 0.0 {
        return 0.0;
    }
    for tr in &style.transitions {
        if tr.property == "all" || tr.property.eq_ignore_ascii_case(property) {
            if tr.duration_ms <= 0.0 {
                return 1.0;
            }
            let local = elapsed_ms - tr.delay_ms;
            if local <= 0.0 {
                return 0.0;
            }
            if local >= tr.duration_ms {
                return 1.0;
            }
            return tr.timing.apply(local / tr.duration_ms);
        }
    }
    1.0
}

/// One winning declaration in the cascade for an element/property.
/// Lane 27 (X3 lossless): borrows the declaration (`&Declaration`)
/// instead of cloning it per selector match in `compute_styles`;
/// inline declarations are owned by the per-element Vec that outlives
/// the cascade loop, so both UA/author and inline borrow uniformly.
#[derive(Debug, Clone, Copy)]
struct Winner<'a> {
    origin: Origin,
    specificity: (u32, u32, u32),
    order: usize,
    decl: &'a Declaration,
}

fn consider<'a>(
    winners: &mut Vec<Winner<'a>>,
    origin: Origin,
    specificity: (u32, u32, u32),
    order: usize,
    decl: &'a Declaration,
) {
    let candidate = Winner {
        origin,
        specificity,
        order,
        decl,
    };
    if let Some(existing) = winners
        .iter_mut()
        .find(|w| w.decl.property == candidate.decl.property)
    {
        let key = (candidate.origin, candidate.specificity, candidate.order);
        let old_key = (existing.origin, existing.specificity, existing.order);
        if key >= old_key {
            *existing = candidate;
        }
    } else {
        winners.push(candidate);
    }
}

/// Map a logical longhand to its physical property under the element's
/// computed `direction` (resolved from the cascade before mapping);
/// physical and all other declarations pass through unchanged. Logical
/// longhands from shorthands keep their cascade position, so source
/// order against physical longhands still decides who wins each side.
/// Lane 27: returns borrowed `(property, value)` — existing strings
/// borrowed, statics for remapped values — so applying a winner
/// needs no `Declaration` clone; lane 49/50: the caller applies the
/// borrowed pair directly (no per-winner owned temp `Declaration`
/// + `value.to_string()` copy).
///   (unless the property itself is remapped — then one small String).
fn mapped_property_value<'a>(
    direction: Direction,
    decl: &'a Declaration,
) -> (std::borrow::Cow<'a, str>, &'a str) {
    // Logical `float`/`clear` values (`inline-start`/`inline-end`,
    // CSS Values 4) are values, not properties, so they cannot ride
    // `logical_physical`; resolve them against the final cascaded
    // direction here (like logical longhands), keeping cascade
    // position so a later physical `float: left` still wins.
    if matches!(decl.property.as_str(), "float" | "clear") {
        let physical = if kw_eq(&decl.value, "inline-start") {
            if direction == Direction::Rtl {
                "right"
            } else {
                "left"
            }
        } else if kw_eq(&decl.value, "inline-end") {
            if direction == Direction::Rtl {
                "left"
            } else {
                "right"
            }
        } else {
            return (std::borrow::Cow::Borrowed(&decl.property), &decl.value);
        };
        return (std::borrow::Cow::Borrowed(&decl.property), physical);
    }
    match logical_physical(&decl.property, direction) {
        Some((prefix, side)) => {
            let property = if prefix == "inset" {
                // `inset-inline-start` maps to plain `left`/`right`;
                // `inset-block-start` maps to `top`/`bottom`.
                std::borrow::Cow::Borrowed(side)
            } else if prefix == "border" {
                std::borrow::Cow::Owned(format!("border-{side}"))
            } else if let Some(kind) = prefix.strip_prefix("border-") {
                // `border-width-inline-start` -> `border-{side}-width`
                std::borrow::Cow::Owned(format!("border-{side}-{kind}"))
            } else {
                std::borrow::Cow::Owned(format!("{prefix}-{side}"))
            };
            (property, &decl.value)
        }
        None => (std::borrow::Cow::Borrowed(&decl.property), &decl.value),
    }
}

/// Expand `inset-inline`/`inset-block` (1-2 lengths) into longhands,
/// and `border-inline`/`border-block` + per-side logical border
/// shorthands (`border-inline-start: 2px solid red`) into logical
/// `border-*-{width,style,color}` longhands (mapped later by
/// `mapped_property_value`). `inset` itself is a box shorthand over
/// physical sides; logical forms are handled here so rollover order
/// in the cascade is preserved.
fn expand_logical_inset_border(property: &str, value: &str, important: bool) -> Vec<Declaration> {
    if property == "inset-inline" || property == "inset-block" {
        return expand_logical_box_shorthand(property, value, important);
    }
    // Logical border shorthands reuse the physical border parser, then
    // re-tag each emitted physical longhand as its logical counterpart.
    let physical = match property {
        "border-inline-start" => "border-left",
        "border-inline-end" => "border-right",
        "border-block-start" => "border-top",
        "border-block-end" => "border-bottom",
        "border-inline" | "border-block" => "border",
        _ => return Vec::new(),
    };
    let logical_sides: &[&str] = match property {
        "border-inline" => &["inline-start", "inline-end"],
        "border-block" => &["block-start", "block-end"],
        "border-inline-start" => &["inline-start"],
        "border-inline-end" => &["inline-end"],
        "border-block-start" => &["block-start"],
        _ => &["block-end"],
    };
    let expanded = expand_border_shorthand(physical, value, important);
    let mut out = Vec::with_capacity(expanded.len());
    for (i, decl) in expanded.into_iter().enumerate() {
        // expand_border_shorthand emits width/style/color per side in
        // order; map chunk index to the logical side name.
        let chunk = (i / 3).min(logical_sides.len() - 1);
        let kind = decl.property.rsplit('-').next().unwrap_or("width");
        out.push(Declaration {
            property: format!("border-{}-{kind}", logical_sides[chunk]),
            value: decl.value,
            important: decl.important,
        });
    }
    out
}

/// Built-in UA stylesheet (P0 subset, origin tier `UserAgent`).
pub const UA_STYLESHEET: &str = "\
html { display: block; } \
body { display: block; margin: 8px; } \
div, p, h1, h2, h3, h4, h5, h6, ul, ol, li, section, article, header, footer, main, nav, blockquote, pre, table, form, fieldset, figure { display: block; } \
head, title, meta, link, base, script, style { display: none; } \
h1 { font-size: 2em; font-weight: bold; margin-top: 10px; margin-bottom: 10px; } \
h2 { font-size: 1.5em; font-weight: bold; margin-top: 8px; margin-bottom: 8px; } \
h3 { font-size: 1.17em; font-weight: bold; margin-top: 6px; margin-bottom: 6px; } \
h4 { font-weight: bold; } \
b, strong, th { font-weight: bold; } \
small { font-size: 0.83em; } \
p { margin-top: 6px; margin-bottom: 6px; } \
a { color: #0969da; text-decoration: underline; } \
hr { border-top-width: 1px; border-top-style: solid; border-top-color: #d0d7de; margin-top: 8px; margin-bottom: 8px; } \
blockquote { margin-left: 16px; margin-right: 16px; color: #57606a; } \
pre { background-color: #f6f8fa; padding: 8px; } \
code { background-color: #f6f8fa; } \
input, textarea { display: inline-block; border: 1px solid #8c959f; padding: 6px; min-width: 120px; min-height: 22px; background-color: #ffffff; color: #1f2328; border-radius: 4px; } \
input[type=\"hidden\"] { display: none; } \
button { display: inline-block; border: 1px solid #8c959f; padding: 6px; background-color: #f6f8fa; color: #1f2328; border-radius: 4px; } \
[hidden] { display: none; } \
[popover] { display: none; } \
[slot=\"dropdown\"] { display: none; } \
center { text-align: center; } \
table, td, th { text-align: left; } \
";

/// Built-in UA stylesheet, parsed once per process (lane 53).
///
/// `UA_STYLESHEET` is a compile-time constant with no `@media`, so
/// parsing it yields the identical rule list at every viewport
/// width; the old per-`compute_styles` parse re-ran
/// `strip_comments` + the full scanner + declaration expansion on
/// every cascade (load, zoom/text-scale recomputes, find-highlight
/// re-style, …). `OnceLock` borrows the one shared parse — the
/// cascade only reads it — no `unsafe`, no behavior change.
fn ua_stylesheet() -> &'static Stylesheet {
    static UA: std::sync::OnceLock<Stylesheet> = std::sync::OnceLock::new();
    UA.get_or_init(|| parse_stylesheet(UA_STYLESHEET, 0))
}

/// Compute styles for every element in `doc` (DATA-MODEL §2 style cache
/// as a freshly built map; the engine stores it alongside the arena).
///
/// Cascaded-value order (COMPONENTS §feather-css): UA < author <
/// inline < author `!important` < inline `!important`, then
/// specificity `(a,b,c)`, then source order. Inherited properties take
/// the parent's computed value when not cascaded.
fn resolve_css_vars(
    input: &str,
    vars: &std::collections::HashMap<String, String>,
    depth: u8,
) -> Option<String> {
    if depth >= 16 {
        return None;
    }
    if !input.contains("var(") {
        return Some(input.to_owned());
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find("var(") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 4..];
        // Find matching closing ')' accounting for nested parens.
        let mut paren = 1usize;
        let mut close = None;
        for (idx, ch) in after.char_indices() {
            match ch {
                '(' => paren += 1,
                ')' => {
                    paren -= 1;
                    if paren == 0 {
                        close = Some(idx);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close_idx) = close else {
            out.push_str(&rest[pos..]);
            return Some(out);
        };
        let inner = after[..close_idx].trim();
        // Split top-level comma between name and fallback.
        let mut p_depth = 0usize;
        let mut comma = None;
        for (idx, ch) in inner.char_indices() {
            match ch {
                '(' => p_depth += 1,
                ')' => p_depth = p_depth.saturating_sub(1),
                ',' if p_depth == 0 => {
                    comma = Some(idx);
                    break;
                }
                _ => {}
            }
        }
        let (name, fallback) = match comma {
            Some(c) => (inner[..c].trim(), Some(inner[c + 1..].trim())),
            None => (inner, None),
        };
        // Per CSS Custom Properties §3.1, `initial` is the guaranteed-invalid
        // value — used by LightningCSS's `var(--lightningcss-light, <light>)
        // var(--lightningcss-dark, <dark>)` toggle — so fall back when a
        // variable is `initial` or resolves to guaranteed-invalid.
        // An empty/whitespace-only value (e.g. `--lightningcss-dark: ;`) is
        // VALID and substitutes empty string without triggering fallback.
        let resolved_val = match vars.get(name) {
            Some(val) if !val.trim().eq_ignore_ascii_case("initial") => {
                resolve_css_vars(val, vars, depth + 1)
            }
            _ => None,
        };
        if let Some(v) = resolved_val {
            out.push_str(&v);
        } else if let Some(fb) = fallback {
            let v = resolve_css_vars(fb, vars, depth + 1)?;
            out.push_str(&v);
        } else {
            return None;
        }
        rest = &after[close_idx + 1..];
    }
    out.push_str(rest);
    Some(out)
}

pub fn compute_styles(
    doc: &Document,
    author: &Stylesheet,
    viewport_width: u32,
) -> std::collections::HashMap<NodeId, ComputedStyle> {
    compute_styles_with_viewport(doc, author, viewport_width, 800)
}

/// Like [`compute_styles`], but resolves `calc()` `vw`/`vh` terms
/// against the real CSS layout viewport instead of the historical
/// 1280x800 reference. Mobile pages (ChatGPT) use
/// `calc(100vw + ...)` for panel widths; evaluating those against
/// 1280px produced 1590px-wide content inside a 393px viewport.
pub fn compute_styles_with_viewport(
    doc: &Document,
    author: &Stylesheet,
    viewport_width: u32,
    viewport_height: u32,
) -> std::collections::HashMap<NodeId, ComputedStyle> {
    struct Restore((f32, f32));
    impl Drop for Restore {
        fn drop(&mut self) {
            CALC_VIEWPORT.with(|c| c.set(self.0));
        }
    }
    let previous = CALC_VIEWPORT
        .with(|c| c.replace((viewport_height.max(1) as f32, viewport_width.max(1) as f32)));
    let _restore = Restore(previous);
    compute_styles_inner(doc, author, viewport_width)
}

fn compute_styles_inner(
    doc: &Document,
    author: &Stylesheet,
    viewport_width: u32,
) -> std::collections::HashMap<NodeId, ComputedStyle> {
    let _ = viewport_width; // @media already applied at parse time (P0)
    let ua = ua_stylesheet();
    // Collect element ids in document order (parents before children
    // because the arena is append-ordered).
    let mut elements: Vec<NodeId> = Vec::new();
    fn walk(doc: &Document, id: NodeId, out: &mut Vec<NodeId>) {
        if matches!(doc.node(id).map(|n| &n.data), Ok(NodeData::Element(_))) {
            out.push(id);
        }
        for &child in doc.children_of(id) {
            walk(doc, child, out);
        }
    }
    walk(doc, doc.document_node(), &mut elements);

    // Index author selectors by rightmost compound key (id > class >
    // tag > universal) so compute_styles runs in O(elements * matching)
    // instead of scanning every rule in multi-MB stylesheets per element.
    // Drop selectors whose rightmost compound contains Pseudo::Never
    // (hover/focus-visible/pseudo-elements) because they can never match
    // statically. Each selector lives in exactly one bucket and carries
    // its original monotonic declaration order_base, so cascade winners
    // are byte-identical to a full linear scan.
    struct IndexedSel<'a> {
        sel: &'a Selector,
        declarations: &'a [Declaration],
        order_base: usize,
    }
    let mut by_id: std::collections::HashMap<&str, Vec<IndexedSel<'_>>> =
        std::collections::HashMap::new();
    let mut by_class: std::collections::HashMap<&str, Vec<IndexedSel<'_>>> =
        std::collections::HashMap::new();
    let mut by_tag: std::collections::HashMap<String, Vec<IndexedSel<'_>>> =
        std::collections::HashMap::new();
    let mut universal: Vec<IndexedSel<'_>> = Vec::new();
    let mut author_order_cursor = 0usize;
    for rule in &author.rules {
        for sel in &rule.selectors {
            let base = author_order_cursor;
            author_order_cursor += rule.declarations.len();
            let Some((last, _)) = sel.parts.last() else {
                continue;
            };
            if last.pseudos.iter().any(|p| matches!(p, Pseudo::Never)) {
                continue;
            }
            let entry = IndexedSel {
                sel,
                declarations: &rule.declarations,
                order_base: base,
            };
            if let Some(id_key) = last.ids.first() {
                by_id.entry(id_key.as_str()).or_default().push(entry);
            } else if let Some(cls_key) = last.classes.first() {
                by_class.entry(cls_key.as_str()).or_default().push(entry);
            } else if let Some(tag_key) = last.tag.as_deref().filter(|t| *t != "*") {
                by_tag
                    .entry(tag_key.to_ascii_lowercase())
                    .or_default()
                    .push(entry);
            } else {
                universal.push(entry);
            }
        }
    }
    let ua_order_cap: usize = ua
        .rules
        .iter()
        .map(|r| r.selectors.len() * r.declarations.len())
        .sum();
    let inline_order_base = ua_order_cap + author_order_cursor;

    let mut computed: std::collections::HashMap<NodeId, ComputedStyle> =
        std::collections::HashMap::new();
    let mut custom_vars: std::collections::HashMap<
        NodeId,
        std::sync::Arc<std::collections::HashMap<String, String>>,
    > = std::collections::HashMap::new();
    let mut root_font_size = 16.0f32;
    for &id in &elements {
        // Lane 27: borrow tag (no per-element String) — ua_display
        // already compares case-insensitively via kw_matches.
        let tag = doc.tag_name(id);
        let parent_id = doc.parent_of(id);
        let ua_closed_dialog =
            tag.eq_ignore_ascii_case("dialog") && doc.get_attr(id, "open").is_none();
        let ua_closed_details_child = !tag.eq_ignore_ascii_case("summary")
            && parent_id.is_some_and(|p| {
                doc.tag_name(p).eq_ignore_ascii_case("details") && doc.get_attr(p, "open").is_none()
            });
        let mut style = ComputedStyle {
            display: if ua_closed_dialog || ua_closed_details_child {
                Display::None
            } else {
                ua_display(tag)
            },
            ..ComputedStyle::default()
        };
        // Presentational hints: <img width="100%" height="100%">
        // (YT's player-thumbnail-overlay). Author CSS below overrides.
        if tag.eq_ignore_ascii_case("img") {
            if let Some(w) = doc.get_attr(id, "width").and_then(parse_length) {
                style.width = w;
            }
            if let Some(h) = doc.get_attr(id, "height").and_then(parse_length) {
                style.height = h;
            }
        }

        // Inheritance base: borrow parent computed (no full clone of
        // its strings/transitions/transform per element). Values are
        // copied into `style` below only where inherited.
        let parent_font_size = parent_id
            .and_then(|p| computed.get(&p))
            .map(|p| p.font_size)
            .unwrap_or(16.0);
        if let Some(parent) = parent_id.and_then(|p| computed.get(&p)) {
            // Inherited first, then cascaded winners override.
            // Scalar/parsed values copied directly — byte-identical
            // to the former format!-then-reparse through
            // apply_declaration (rgb/px/f32 formatting round-trips
            // losslessly for these fields; font-family/text-align/
            // visibility String clones remain, as apply does).
            style.color = parent.color;
            style.font_family = parent.font_family.clone();
            style.font_size = parent.font_size;
            style.font_weight = parent.font_weight;
            style.line_height = parent.line_height;
            style.text_align = parent.text_align.clone();
            style.visibility = parent.visibility.clone();
            style.pointer_events_none = parent.pointer_events_none;
            style.white_space = parent.white_space.clone();
            style.direction = parent.direction;
            style.underline = parent.underline;
            style.line_through = parent.line_through;
        }

        let mut winners: Vec<Winner<'_>> = Vec::new();
        let mut order = 0usize;
        // UA rules.
        for rule in &ua.rules {
            for sel in &rule.selectors {
                if matches_selector(doc, id, sel) {
                    for decl in &rule.declarations {
                        consider(
                            &mut winners,
                            Origin::UserAgent,
                            sel.specificity,
                            order,
                            decl,
                        );
                        order += 1;
                    }
                }
            }
        }
        // Author rules (via rightmost-compound RuleIndex).
        fn apply_bucket<'a>(
            doc: &Document,
            id: NodeId,
            ua_order_cap: usize,
            bucket: &[IndexedSel<'a>],
            winners: &mut Vec<Winner<'a>>,
        ) {
            for entry in bucket {
                if matches_selector(doc, id, entry.sel) {
                    for (di, decl) in entry.declarations.iter().enumerate() {
                        let origin = if decl.important {
                            Origin::AuthorImportant
                        } else {
                            Origin::Author
                        };
                        consider(
                            winners,
                            origin,
                            entry.sel.specificity,
                            ua_order_cap + entry.order_base + di,
                            decl,
                        );
                    }
                }
            }
        }
        apply_bucket(doc, id, ua_order_cap, &universal, &mut winners);
        let tag_lower = tag.to_ascii_lowercase();
        if let Some(bucket) = by_tag.get(tag_lower.as_str()) {
            apply_bucket(doc, id, ua_order_cap, bucket, &mut winners);
        }
        if let Some(el_id) = doc.get_attr(id, "id") {
            if let Some(bucket) = by_id.get(el_id) {
                apply_bucket(doc, id, ua_order_cap, bucket, &mut winners);
            }
        }
        if let Some(class_attr) = doc.get_attr(id, "class") {
            for (byte_idx, _) in class_attr.match_indices(|c: char| !c.is_whitespace()) {
                // Process only the start of each whitespace-delimited token.
                if byte_idx > 0
                    && !class_attr[..byte_idx]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_whitespace)
                {
                    continue;
                }
                let rest = &class_attr[byte_idx..];
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let cls = &rest[..end];
                if class_attr[..byte_idx]
                    .split_whitespace()
                    .any(|prev| prev == cls)
                {
                    continue;
                }
                if let Some(bucket) = by_class.get(cls) {
                    apply_bucket(doc, id, ua_order_cap, bucket, &mut winners);
                }
            }
        }
        order = inline_order_base;
        // Inline style attribute (owned Vec outlives the loop below).
        let inline_decls: Vec<Declaration> = match doc.get_attr(id, "style") {
            Some(inline) => parse_declarations(inline),
            None => Vec::new(),
        };
        for decl in &inline_decls {
            let origin = if decl.important {
                Origin::InlineImportant
            } else {
                Origin::Inline
            };
            consider(&mut winners, origin, (0, 0, 0), order, decl);
            order += 1;
        }

        // Collect CSS custom properties (`--*`) for this element,
        // inheriting parent scope via Arc (zero copy when an element
        // declares no custom properties).
        let parent_scope = parent_id.and_then(|p| custom_vars.get(&p)).cloned();
        let has_own_vars = winners.iter().any(|w| w.decl.property.starts_with("--"));
        let var_scope = if has_own_vars {
            let mut map = parent_scope
                .as_ref()
                .map(|m| (**m).clone())
                .unwrap_or_default();
            for winner in &winners {
                if winner.decl.property.starts_with("--") {
                    map.insert(winner.decl.property.clone(), winner.decl.value.clone());
                }
            }
            std::sync::Arc::new(map)
        } else {
            parent_scope.unwrap_or_default()
        };
        let has_any_vars = !var_scope.is_empty();
        if has_any_vars {
            custom_vars.insert(id, std::sync::Arc::clone(&var_scope));
        }

        // Logical longhands map against the element's final cascaded
        // direction, wherever `direction` sits in source order.
        let eff_direction = winners
            .iter()
            .rev()
            .find(|w| w.decl.property == "direction")
            .and_then(|w| Direction::parse(&w.decl.value))
            .unwrap_or(style.direction);
        for winner in &winners {
            if winner.decl.property.starts_with("--") {
                continue;
            }
            // Deferred shorthand expansion: a shorthand winner whose
            // value still contains `var(...)` (kept verbatim at parse
            // time) is resolved against this element's custom-property
            // scope, expanded into longhands with the SAME parse-time
            // expanders, and applied in cascade position. Resolved
            // values with no remaining `var(` expand exactly like
            // parse-time shorthands; still-unresolvable values expand
            // to nothing (dropped, spec "invalid at computed-value
            // time" behavior). Winner order is preserved because the
            // expansion happens inline in winner order, and longhands
            // produced here carry the shorthand winner's importance
            // tier — they were already cascade-filtered as one winner
            // per property name, mirroring parse-time expansion.
            if is_var_shorthand_property(&winner.decl.property)
                && winner.decl.value.contains("var(")
            {
                let Some(resolved) = resolve_css_vars(&winner.decl.value, &var_scope, 0) else {
                    continue;
                };
                for decl in
                    expand_shorthand(&winner.decl.property, &resolved, winner.decl.important)
                {
                    let (property, value) = mapped_property_value(eff_direction, &decl);
                    apply_declaration(&mut style, property.as_ref(), value, parent_font_size);
                }
                continue;
            }
            let (property, value) = mapped_property_value(eff_direction, winner.decl);
            // Zero-alloc fast path when no `var(...)` is present.
            if value.contains("var(") {
                let Some(resolved) = resolve_css_vars(value, &var_scope, 0) else {
                    continue;
                };
                if let Some(Length::Rem(r)) = (property.as_ref() == "font-size")
                    .then(|| parse_length(&resolved))
                    .flatten()
                {
                    style.font_size = r * root_font_size;
                    continue;
                }
                apply_declaration(&mut style, property.as_ref(), &resolved, parent_font_size);
            } else {
                if let Some(Length::Rem(r)) = (property.as_ref() == "font-size")
                    .then(|| parse_length(value))
                    .flatten()
                {
                    style.font_size = r * root_font_size;
                    continue;
                }
                apply_declaration(&mut style, property.as_ref(), value, parent_font_size);
            }
        }
        if tag.eq_ignore_ascii_case("html") && style.font_size.is_finite() && style.font_size > 0.0
        {
            root_font_size = style.font_size;
        }
        let resolve_rem = |len: &mut Length| {
            if let Length::Rem(v) = *len {
                *len = Length::Px(v * root_font_size);
            }
        };
        resolve_rem(&mut style.width);
        resolve_rem(&mut style.height);
        resolve_rem(&mut style.top);
        resolve_rem(&mut style.right);
        resolve_rem(&mut style.bottom);
        resolve_rem(&mut style.left);
        resolve_rem(&mut style.flex_basis);
        resolve_rem(&mut style.min_width);
        resolve_rem(&mut style.max_width);
        resolve_rem(&mut style.min_height);
        resolve_rem(&mut style.max_height);
        resolve_rem(&mut style.row_gap);
        resolve_rem(&mut style.column_gap);
        resolve_rem(&mut style.text_indent);
        resolve_rem(&mut style.margin_top);
        resolve_rem(&mut style.margin_right);
        resolve_rem(&mut style.margin_bottom);
        resolve_rem(&mut style.margin_left);
        resolve_rem(&mut style.padding_top);
        resolve_rem(&mut style.padding_right);
        resolve_rem(&mut style.padding_bottom);
        resolve_rem(&mut style.padding_left);
        for v in &mut style.border_width {
            resolve_rem(v);
        }
        // HTML presentational `bgcolor` fallback (e.g. Hacker News).
        if style.background_color.a == 0 {
            if let Some(bg) = doc.get_attr(id, "bgcolor").and_then(parse_color) {
                style.background_color = bg;
            }
        }
        // UA force-hide (HTML spec: `hidden` and closed `popover`
        // elements never render, regardless of author `display`):
        // the UA-sheet rules above lose to any author display, which
        // resurrected closed menus/dialogs on real sites. Attribute
        // presence is authoritative here.
        let force_hidden = doc.get_attr(id, "hidden").is_some()
            || (doc.get_attr(id, "popover").is_some()
                && doc.get_attr(id, "open").is_none()
                && doc.get_attr(id, "data-popover-open").is_none())
            || (doc.tag_name(id).eq_ignore_ascii_case("input")
                && doc
                    .get_attr(id, "type")
                    .is_some_and(|t| t.trim().eq_ignore_ascii_case("hidden")));
        if force_hidden {
            style.display = Display::None;
        }
        computed.insert(id, style);
    }
    computed
}

#[cfg(test)]
mod tests {
    use super::*;
    use feather_dom::NodeId;

    fn doc_with(body_html: &str) -> (Document, NodeId) {
        let mut doc = Document::new();
        let html = doc.append_element(0, "html", vec![]).expect("html");
        let _head = doc.append_element(html, "head", vec![]).expect("head");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        doc.append_text(body, body_html).expect("text");
        (doc, body)
    }

    fn doc_with_div(attrs: Vec<(String, String)>, text: &str) -> (Document, NodeId, NodeId) {
        let mut doc = Document::new();
        let html = doc.append_element(0, "html", vec![]).expect("html");
        let _head = doc.append_element(html, "head", vec![]).expect("head");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let div = doc.append_element(body, "div", attrs).expect("div");
        doc.append_text(div, text).expect("text");
        (doc, body, div)
    }

    #[test]
    fn specificity_id_beats_class_beats_type() {
        let s_id = parse_selector("#main").expect("sel");
        let s_cls = parse_selector(".card").expect("sel");
        let s_ty = parse_selector("div").expect("sel");
        assert!(s_id.specificity > s_cls.specificity);
        assert!(s_cls.specificity > s_ty.specificity);
        assert_eq!(s_ty.specificity, (0, 0, 1));
    }

    #[test]
    fn cascade_id_wins_inheritance_applies() {
        let (doc, _body, div) = doc_with_div(
            vec![
                ("id".into(), "main".into()),
                ("class".into(), "card".into()),
            ],
            "x",
        );
        let css = parse_stylesheet(
            "body { color: red; } div { color: blue; } .card { color: green; } #main { color: purple; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(
            cs.get(&div).expect("div").color,
            parse_color("purple").expect("color")
        );
    }

    #[test]
    fn inline_beats_author_important_beats_inline() {
        let (doc, _body, div) = doc_with_div(vec![("style".into(), "color: blue".into())], "x");
        let css = parse_stylesheet("div { color: red !important; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(
            cs.get(&div).expect("div").color,
            parse_color("red").expect("red")
        );
        let css2 = parse_stylesheet("div { color: red; }", 1280);
        let cs2 = compute_styles(&doc, &css2, 1280);
        assert_eq!(
            cs2.get(&div).expect("div").color,
            parse_color("blue").expect("blue")
        );
    }

    #[test]
    fn inheritance_color_flows_to_children() {
        let (doc, body) = doc_with("hello");
        let css = parse_stylesheet("body { color: rgb(10, 20, 30); }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(cs.get(&body).expect("body").color, Color::rgb(10, 20, 30));
    }

    #[test]
    fn selectors_descendant_child_sibling_attr_pseudo() {
        let (doc, _body, div) = doc_with_div(vec![("data-x".into(), "1".into())], "x");
        let descendant = parse_selector("body div").expect("sel");
        assert!(matches_selector(&doc, div, &descendant));
        let child = parse_selector("body > div").expect("sel");
        assert!(matches_selector(&doc, div, &child));
        let attr = parse_selector("[data-x='1']").expect("sel");
        assert!(matches_selector(&doc, div, &attr));
        let first = parse_selector("div:first-child").expect("sel");
        assert!(matches_selector(&doc, div, &first));
        let nth = parse_selector("div:nth-child(1)").expect("sel");
        assert!(matches_selector(&doc, div, &nth));
        let no = parse_selector("span").expect("sel");
        assert!(!matches_selector(&doc, div, &no));
    }

    #[test]
    fn shorthands_expand_and_lengths_resolve() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet("div { margin: 10px 20px; font-size: 12px; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.margin_top.value_px(16.0, 800.0, 1280.0), Some(10.0));
        assert_eq!(st.margin_right.value_px(16.0, 800.0, 1280.0), Some(20.0));
        assert_eq!(st.font_size, 12.0);
    }

    #[test]
    fn media_query_filters_rules() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet(
            "@media (min-width: 1000px) { div { color: red; } } @media (max-width: 500px) { div { color: blue; } }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(
            cs.get(&div).expect("div").color,
            parse_color("red").expect("red")
        );
    }

    #[test]
    fn prefers_color_scheme_matches_active_scheme_only() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let sheet = "@media (prefers-color-scheme: dark) { div { color: red; } } \
                     @media (prefers-color-scheme: light) { div { color: blue; } }";
        let dark = parse_stylesheet_with_scheme(sheet, 1280, ColorScheme::Dark);
        assert_eq!(
            compute_styles(&doc, &dark, 1280)
                .get(&div)
                .expect("div")
                .color,
            parse_color("red").expect("red")
        );
        let light = parse_stylesheet_with_scheme(sheet, 1280, ColorScheme::Light);
        assert_eq!(
            compute_styles(&doc, &light, 1280)
                .get(&div)
                .expect("div")
                .color,
            parse_color("blue").expect("blue")
        );
        // Back-compat entry point stays light-scheme.
        let legacy = parse_stylesheet(sheet, 1280);
        assert_eq!(
            compute_styles(&doc, &legacy, 1280)
                .get(&div)
                .expect("div")
                .color,
            parse_color("blue").expect("blue")
        );
        // Scheme and width conditions conjoin.
        let conj =
            "@media (prefers-color-scheme: dark) and (min-width: 100px) { div { color: red; } }";
        assert_eq!(
            compute_styles(
                &doc,
                &parse_stylesheet_with_scheme(conj, 1280, ColorScheme::Dark),
                1280
            )
            .get(&div)
            .expect("div")
            .color,
            parse_color("red").expect("red")
        );
        assert_eq!(
            compute_styles(
                &doc,
                &parse_stylesheet_with_scheme(conj, 50, ColorScheme::Dark),
                50
            )
            .get(&div)
            .expect("div")
            .color,
            Color::rgb(0, 0, 0)
        );
        // Unknown scheme values match neither scheme (no panic).
        let unknown = "@media (prefers-color-scheme: no-preference) { div { color: red; } }";
        for scheme in [ColorScheme::Light, ColorScheme::Dark] {
            assert_eq!(
                compute_styles(
                    &doc,
                    &parse_stylesheet_with_scheme(unknown, 1280, scheme),
                    1280
                )
                .get(&div)
                .expect("div")
                .color,
                Color::rgb(0, 0, 0)
            );
        }
        assert_eq!(ColorScheme::from_host_value(" DARK "), ColorScheme::Dark);
        assert_eq!(ColorScheme::from_host_value("sepia"), ColorScheme::Light);
        assert_eq!(ColorScheme::from_host_value(""), ColorScheme::Light);
        assert_eq!(ColorScheme::Dark.as_str(), "dark");
    }

    #[test]
    fn prefers_contrast_matches_active_preference_only() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let sheet = "@media (prefers-contrast: more) { div { color: red; } } \
                     @media (prefers-contrast: no-preference) { div { color: blue; } }";
        // more matches only the More host preference.
        let more = parse_stylesheet_with_scheme_and_contrast(
            sheet,
            1280,
            ColorScheme::Light,
            ContrastPreference::More,
        );
        assert_eq!(
            compute_styles(&doc, &more, 1280)
                .get(&div)
                .expect("div")
                .color,
            parse_color("red").expect("red")
        );
        // no-preference matches only the NoPreference host preference;
        // the legacy light entry point is NoPreference (back-compat).
        let legacy = parse_stylesheet(sheet, 1280);
        assert_eq!(
            compute_styles(&doc, &legacy, 1280)
                .get(&div)
                .expect("div")
                .color,
            parse_color("blue").expect("blue")
        );
        let none = parse_stylesheet_with_scheme_and_contrast(
            sheet,
            1280,
            ColorScheme::Light,
            ContrastPreference::NoPreference,
        );
        assert_eq!(
            compute_styles(&doc, &none, 1280)
                .get(&div)
                .expect("div")
                .color,
            parse_color("blue").expect("blue")
        );
        // Custom matches neither `more` nor `no-preference` rules.
        let custom = parse_stylesheet_with_scheme_and_contrast(
            sheet,
            1280,
            ColorScheme::Light,
            ContrastPreference::Custom,
        );
        assert_eq!(
            compute_styles(&doc, &custom, 1280)
                .get(&div)
                .expect("div")
                .color,
            Color::rgb(0, 0, 0)
        );
        // Contrast and scheme/width conditions conjoin.
        let conj = "@media (prefers-contrast: more) and (prefers-color-scheme: dark) \
                    and (min-width: 100px) { div { color: red; } }";
        assert_eq!(
            compute_styles(
                &doc,
                &parse_stylesheet_with_scheme_and_contrast(
                    conj,
                    1280,
                    ColorScheme::Dark,
                    ContrastPreference::More
                ),
                1280
            )
            .get(&div)
            .expect("div")
            .color,
            parse_color("red").expect("red")
        );
        assert_eq!(
            compute_styles(
                &doc,
                &parse_stylesheet_with_scheme_and_contrast(
                    conj,
                    50,
                    ColorScheme::Dark,
                    ContrastPreference::More
                ),
                50
            )
            .get(&div)
            .expect("div")
            .color,
            Color::rgb(0, 0, 0)
        );
        // Unknown / MQ5 forced/less values match neither (no panic).
        let unknown = "@media (prefers-contrast: forced) { div { color: red; } }";
        for contrast in [
            ContrastPreference::NoPreference,
            ContrastPreference::More,
            ContrastPreference::Custom,
        ] {
            assert_eq!(
                compute_styles(
                    &doc,
                    &parse_stylesheet_with_scheme_and_contrast(
                        unknown,
                        1280,
                        ColorScheme::Light,
                        contrast
                    ),
                    1280
                )
                .get(&div)
                .expect("div")
                .color,
                Color::rgb(0, 0, 0)
            );
        }
        assert_eq!(
            ContrastPreference::from_host_value(" MORE "),
            ContrastPreference::More
        );
        assert_eq!(
            ContrastPreference::from_host_value("no-preference"),
            ContrastPreference::NoPreference
        );
        assert_eq!(
            ContrastPreference::from_host_value("sepia"),
            ContrastPreference::NoPreference
        );
        assert_eq!(ContrastPreference::More.as_str(), "more");
        assert!(ContrastPreference::More.is_more());
        assert!(!ContrastPreference::NoPreference.is_more());
    }

    #[test]
    fn bad_css_never_panics() {
        let _ = parse_stylesheet("{{{ div { color: } }} @media (", 1280);
        let _ = parse_declarations(":::;;;");
        assert_eq!(parse_length("garbage"), None);
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet("div { color: notacolor; width: ; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        // Bad values keep defaults (black/auto), no panic.
        assert_eq!(cs.get(&div).expect("div").color, Color::rgb(0, 0, 0));
    }

    #[test]
    fn colors_parse() {
        assert_eq!(parse_color("#ff0000"), Some(Color::rgb(255, 0, 0)));
        assert_eq!(parse_color("#f00"), Some(Color::rgb(255, 0, 0)));
        assert_eq!(parse_color("rgb(1, 2, 3)"), Some(Color::rgb(1, 2, 3)));
        assert_eq!(parse_length("2em"), Some(Length::Em(2.0)));
        assert_eq!(parse_length("50%"), Some(Length::Percent(50.0)));
    }

    #[test]
    fn lane22_declaration_and_color_parse_lossless() {
        // `!important` suffix: case-insensitive, last occurrence wins,
        // surrounding whitespace trimmed — same results as the old
        // lowercased-copy scan, one owned copy per value.
        let d = parse_declarations("color: red !IMPORTANT; margin: 1px 2px !important");
        assert_eq!(d.len(), 5); // color + 4 margin longhands
        assert!(d.iter().all(|x| x.important));
        let color = d.iter().find(|x| x.property == "color").expect("color");
        assert_eq!(color.value, "red");
        let none = parse_declarations("color: red");
        assert!(!none[0].important);
        assert_eq!(none[0].value, "red");
        // A `!important` that is not at the end still strips (legacy
        // `rfind` semantics): value keeps only what precedes it.
        let mid = parse_declarations("color: red !important blue");
        assert!(mid[0].important);
        assert_eq!(mid[0].value, "red");
        // Comment stripping is byte-identical, incl. multi-byte chars
        // around/inside comments and an unterminated trailing comment.
        assert_eq!(strip_comments("a/*x*/bé/*y*/c"), "abéc");
        assert_eq!(strip_comments("a/*unterminated"), "a");
        assert_eq!(strip_comments("héllo"), "héllo");
        assert_eq!(strip_comments(""), "");
        // Functional colors: CSS Color 4 accepts rgb/rgba and hsl/hsla
        // aliases with optional 4th alpha component.
        assert_eq!(parse_color("rgb(1,2,3)"), Some(Color::rgb(1, 2, 3)));
        assert_eq!(parse_color("rgb(1,2)"), None);
        assert_eq!(parse_color("rgb(1,2,3,4)"), Some(Color::rgb(1, 2, 3)));
        assert_eq!(
            parse_color("rgba(1, 2, 3, 0.5)"),
            Some(Color {
                r: 1,
                g: 2,
                b: 3,
                a: 128,
            })
        );
        assert_eq!(parse_color("rgba(1,2,3)"), Some(Color::rgb(1, 2, 3)));
        assert_eq!(
            parse_color("hsl(0, 100%, 50%)"),
            Some(Color::rgb(255, 0, 0))
        );
        // Box shorthand: fixed-array parse keeps drop semantics.
        assert_eq!(expand_box_shorthand("margin", "1px bogus", false).len(), 0);
        assert_eq!(
            expand_box_shorthand("margin", "1px 2px 3px 4px 5px", false).len(),
            0
        );
        assert_eq!(expand_box_shorthand("margin", "1px 2px", false).len(), 4);
        assert_eq!(
            expand_logical_box_shorthand("margin-inline", "1px 2px 3px", false).len(),
            0
        );
        assert_eq!(
            expand_logical_box_shorthand("margin-inline", "1px", false).len(),
            2
        );
    }

    #[test]
    fn lane35_selector_and_value_tokenizers_lossless() {
        // Lane 35 (feather-css): `parse_selector`, `parse_selector_list`,
        // `split_top_level_commas`, and `tokenize_ws_paren` now borrow
        // `&str` ranges of the input instead of pushing every char into
        // a scratch `String` (and `parse_selector` no longer collects a
        // `Vec<char>`). Outputs must stay identical to the old per-char
        // loops, including trim/empty rules:
        // - `split_top_level_commas` pushes the trimmed part at EVERY
        //   top-level comma (even ""), keeps a non-empty trailing part
        //   (a trailing comma's empty tail is dropped by the legacy
        //   `!cur.trim().is_empty()` guard), and never splits inside
        //   parens;
        // - `tokenize_ws_paren` keeps paren-internal whitespace in the
        //   token and emits no empty tokens;
        // - selector/list parsing keeps bracket/paren contents intact
        //   and descendant-vs-explicit combinator normalization.
        assert_eq!(split_top_level_commas(""), vec![] as Vec<String>);
        assert_eq!(split_top_level_commas("a,b"), vec!["a", "b"]);
        assert_eq!(split_top_level_commas(" a , b "), vec!["a", "b"]);
        assert_eq!(split_top_level_commas(",a"), vec!["", "a"]);
        assert_eq!(split_top_level_commas("a,"), vec!["a"]);
        assert_eq!(split_top_level_commas("f(a,b),c"), vec!["f(a,b)", "c"]);
        assert_eq!(
            split_top_level_commas("héllo,wörld"),
            vec!["héllo", "wörld"]
        );
        assert_eq!(tokenize_ws_paren(""), vec![] as Vec<String>);
        assert_eq!(tokenize_ws_paren("a b  c"), vec!["a", "b", "c"]);
        assert_eq!(tokenize_ws_paren("f(a b, c) x"), vec!["f(a b, c)", "x"]);
        assert_eq!(tokenize_ws_paren("  padded  "), vec!["padded"]);
        assert_eq!(tokenize_ws_paren("héllo wörld"), vec!["héllo", "wörld"]);
        let sel = parse_selector("div > p span").expect("child+descendant");
        assert_eq!(sel.parts.len(), 3);
        assert_eq!(sel.parts[1].1, Some(Combinator::Child));
        assert_eq!(sel.parts[2].1, Some(Combinator::Descendant));
        let sel = parse_selector("div p").expect("descendant");
        assert_eq!(sel.parts.len(), 2);
        assert_eq!(sel.parts[1].1, Some(Combinator::Descendant));
        let sel = parse_selector("div  >  p").expect("padded child");
        assert_eq!(sel.parts.len(), 2);
        assert_eq!(sel.parts[1].1, Some(Combinator::Child));
        let sel = parse_selector("[data-x='a > b'] p").expect("attr kept intact");
        assert_eq!(sel.parts.len(), 2);
        assert_eq!(parse_selector(""), None);
        assert_eq!(parse_selector("   "), None);
        assert_eq!(parse_selector_list("a, b > c").len(), 2);
        assert_eq!(parse_selector_list("a[x='1,2'], b").len(), 2);
        assert_eq!(parse_selector_list("").len(), 0);
        // Downstream consumers of the string tokenizers keep working:
        // transform args (commas), origin tokens (parens), transition
        // and animation shorthand tokens.
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet(
            "div { transform: translate(10px, 20px) scale(2); transform-origin: left top; transition: opacity 200ms linear; animation: pulse 1s linear infinite; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.transform.0.len(), 2);
        assert_eq!(st.transitions.len(), 1);
        assert_eq!(st.transitions[0].property, "opacity");
        assert_eq!(st.transitions[0].duration_ms, 200.0);
        let anim = st.animation.clone().expect("animation");
        assert_eq!(anim.name, "pulse");
        assert_eq!(anim.duration_ms, 1000.0);
    }

    #[test]
    fn lane40_stylesheet_scanner_borrowed_slices_lossless() {
        // Lane 40 (feather-css): `parse_stylesheet_with_scheme_and_contrast`
        // and `parse_keyframes_block` now scan the sheet/block in place
        // on byte offsets and borrow prelude/selector/declaration
        // slices, instead of collecting the whole input into a
        // `Vec<char>` and re-collecting every slice into an owned
        // `String`. Outputs must stay identical to the old per-char
        // scans, including: whitespace skipping (ASCII and multibyte
        // whitespace), stray-`}` recovery, nested `@media`/`@keyframes`
        // matching-close handling, unknown at-rule skipping, keyframe
        // stop sorting, and multibyte content inside preludes/values.
        // Plain rules + comments.
        let css = parse_stylesheet("/* banner */ div { color: red; } p { margin: 1px; }", 1280);
        assert_eq!(css.rules.len(), 2);
        assert_eq!(css.rules[0].declarations.len(), 1);
        assert_eq!(css.rules[0].declarations[0].property, "color");
        assert_eq!(css.rules[0].declarations[0].value, "red");
        assert!(css.rules[1]
            .declarations
            .iter()
            .any(|d| d.property.starts_with("margin")));
        // Empty / whitespace-only / stray-close sheets.
        assert_eq!(parse_stylesheet("", 1280).rules.len(), 0);
        assert_eq!(parse_stylesheet("  \n\t  ", 1280).rules.len(), 0);
        assert_eq!(parse_stylesheet("}", 1280).rules.len(), 0);
        assert_eq!(
            parse_stylesheet("} div { color: blue; }", 1280).rules.len(),
            1
        );
        // Unterminated rule/block: no panic, rule dropped or tolerant.
        let _ = parse_stylesheet("div { color: red;", 1280);
        let _ = parse_stylesheet("@media (min-width: 1px) { div { color: red; }", 1280);
        let _ = parse_stylesheet("@keyframes k { from { opacity: 0; }", 1280);
        // @media gating by width, scheme and contrast (nested blocks).
        let sheet = "@media (max-width: 600px) { div { color: red; } } \
                     @media (min-width: 601px) { div { color: blue; } }";
        let narrow = parse_stylesheet(sheet, 500);
        assert_eq!(narrow.rules.len(), 1);
        assert_eq!(narrow.rules[0].declarations[0].value, "red");
        let wide = parse_stylesheet(sheet, 1280);
        assert_eq!(wide.rules.len(), 1);
        assert_eq!(wide.rules[0].declarations[0].value, "blue");
        let dark = parse_stylesheet_with_scheme(
            "@media (prefers-color-scheme: dark) { div { color: white; } } \
             @media (prefers-color-scheme: light) { div { color: black; } }",
            1280,
            ColorScheme::Dark,
        );
        assert_eq!(dark.rules.len(), 1);
        assert_eq!(dark.rules[0].declarations[0].value, "white");
        let more = parse_stylesheet_with_scheme_and_contrast(
            "@media (prefers-contrast: more) { div { color: black; } }",
            1280,
            ColorScheme::Light,
            ContrastPreference::More,
        );
        assert_eq!(more.rules.len(), 1);
        // Semicolon at-rules and unknown at-rules are skipped; a rule
        // after them still parses.
        let css = parse_stylesheet(
            "@charset \"utf-8\"; @import url(x.css); @font-face { font-family: x; } div { color: green; }",
            1280,
        );
        assert_eq!(css.rules.len(), 1);
        assert_eq!(css.rules[0].declarations[0].value, "green");
        // @keyframes: name, sorted stops, opacity + transform, comma
        // selector expansion, and multibyte whitespace/content.
        let css = parse_stylesheet(
            "@keyframes pulse { to { opacity: 1; } from { opacity: 0; } } \
             @keyframes \"quoted name\" { 0%, 100% { opacity: 0.5; } } \
             div\u{00a0}{ color: red; }",
            1280,
        );
        assert_eq!(css.keyframes.len(), 2);
        assert_eq!(css.keyframes[0].name, "pulse");
        assert_eq!(css.keyframes[0].stops.len(), 2);
        assert_eq!(css.keyframes[0].stops[0].offset, 0.0);
        assert_eq!(css.keyframes[0].stops[0].opacity, Some(0.0));
        assert_eq!(css.keyframes[0].stops[1].offset, 1.0);
        assert_eq!(css.keyframes[1].stops.len(), 2);
        // Multibyte characters in selector text and values ride through
        // the byte slices unchanged (never split mid-scalar).
        let css = parse_stylesheet("div { content: \"café ☕\"; }", 1280);
        assert_eq!(css.rules.len(), 1);
        let content = css.rules[0]
            .declarations
            .iter()
            .find(|d| d.property == "content")
            .expect("content decl");
        assert_eq!(content.value, "\"café ☕\"");
        // End-to-end: computed style + sampled animation unchanged.
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet(
            "div { color: red; animation: pulse 1s linear infinite; } \
             @keyframes pulse { from { opacity: 0; transform: translateX(0px); } \
                                to { opacity: 1; transform: translateX(100px); } }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.color.r, 255);
        let anim = st.animation.clone().expect("animation");
        assert_eq!(anim.name, "pulse");
        let kf = css
            .keyframes
            .iter()
            .find(|k| k.name == "pulse")
            .expect("pulse");
        let (opacity, _affine) = sample_animation(&anim, kf, 1.0, 500.0).expect("sample");
        assert!((opacity - 0.5).abs() < 1e-6);
    }

    #[test]
    fn lane39_parse_compound_borrowed_bytes_lossless() {
        // Lane 39 (feather-css perf, FR-X2 lossless): `parse_compound`
        // no longer collects a `Vec<char>` (and `parse_selector` no
        // longer copies each compound into an owned `String` for it to
        // re-collect) — it scans raw bytes and borrows idents as
        // `&str` slices of the input. `Compound` fields, specificity,
        // and end-to-end cascade matching must stay byte-identical,
        // including: nth-child args with spaces/case, attr name
        // lowercasing + quoted-value trim, universal/type lowercasing,
        // multibyte rejection inside an ident (non-ASCII byte ends
        // the ident, then fails the compound) and inside attr values
        // (kept verbatim), and every None path (empty id/class/attr
        // name, unclosed `[`/`(`, pseudo-element `::`, unknown
        // pseudo, trailing garbage).
        let full = parse_selector("DIV.card#main[data-X='a b']:nth-child(2N + 1)").expect("full");
        assert_eq!(full.parts.len(), 1);
        let c = &full.parts[0].0;
        assert_eq!(c.tag.as_deref(), Some("div"));
        assert_eq!(c.ids, vec!["main".to_string()]);
        assert_eq!(c.classes, vec!["card".to_string()]);
        assert_eq!(
            c.attrs,
            vec![(
                "data-x".to_string(),
                Some("a b".to_string()),
                AttrOp::Equals
            )]
        );
        assert_eq!(c.pseudos, vec![Pseudo::NthChild(2, 1)]);
        assert_eq!(full.specificity, (1, 3, 1));
        // Universal + bare type: tag normalization unchanged.
        assert_eq!(
            parse_selector("*").expect("universal").parts[0]
                .0
                .tag
                .as_deref(),
            Some("*")
        );
        assert_eq!(
            parse_selector("SPAN").expect("type").parts[0]
                .0
                .tag
                .as_deref(),
            Some("span")
        );
        // Attr presence-only + unquoted value; ws trimmed, name lowered.
        let a = parse_selector("[ DATA-X ]").expect("attr presence");
        assert_eq!(
            a.parts[0].0.attrs,
            vec![("data-x".to_string(), None, AttrOp::Exists)]
        );
        let a = parse_selector("[ href = /x ]").expect("attr value");
        assert_eq!(
            a.parts[0].0.attrs,
            vec![("href".to_string(), Some("/x".to_string()), AttrOp::Equals)]
        );
        // Multibyte attr value kept verbatim (bytes never split a scalar).
        let a = parse_selector("[href='héllo']").expect("attr multibyte");
        assert_eq!(
            a.parts[0].0.attrs,
            vec![(
                "href".to_string(),
                Some("héllo".to_string()),
                AttrOp::Equals
            )]
        );
        // nth-child variants.
        assert_eq!(
            parse_selector(":nth-child(odd)").expect("odd").parts[0]
                .0
                .pseudos,
            vec![Pseudo::NthChild(2, 1)]
        );
        assert_eq!(
            parse_selector(":nth-child( -n+3 )")
                .expect("neg step")
                .parts[0]
                .0
                .pseudos,
            vec![Pseudo::NthChild(-1, 3)]
        );
        assert_eq!(
            parse_selector(":first-child:hover").expect("pseudos").parts[0]
                .0
                .pseudos,
            vec![Pseudo::FirstChild, Pseudo::Hover]
        );
        // None paths (must stay None, never panic on multibyte input).
        for bad in [
            "#",
            ".",
            "[]",
            "[=x]",
            "[href",
            ":nth-child",
            ":nth-child(2n",
            "div!",
        ] {
            assert_eq!(parse_selector(bad), None, "selector {bad}");
        }
        // Forgiving parses (Primer/Tailwind survival): pseudo-elements
        // and unknown pseudo-classes parse but never match statically;
        // :where/:not/:is/:has match structurally.
        for forgiving in [
            "div::before",
            ":wobble",
            "div::first-line",
            "dív",
            "divé",
            "#café",
        ] {
            assert!(parse_selector(forgiving).is_some(), "selector {forgiving}");
        }
        // Bare pseudo-element with no anchor compound stays invalid.
        assert_eq!(parse_selector("::before"), None);
        // End-to-end: cascade matching unchanged once compounds parse.
        let (doc, _body, div) = doc_with_div(vec![("data-x".into(), "1".into())], "x");
        let css = parse_stylesheet(
            "div[data-x='1']:first-child { color: purple; } div { color: blue; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(cs.get(&div).expect("div").color, Color::rgb(128, 0, 128));
    }

    #[test]
    fn a9_transform_transition_animation_parse_and_sample() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet(
            "div { transform: translate(10px, 20px) scale(2); transition: opacity 200ms linear; animation: pulse 1s linear infinite; } @keyframes pulse { from { opacity: 0; transform: translateX(0px); } to { opacity: 1; transform: translateX(100px); } }",
            1280,
        );
        assert_eq!(css.keyframes.len(), 1);
        assert_eq!(css.keyframes[0].name, "pulse");
        assert_eq!(css.keyframes[0].stops.len(), 2);
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.transform.0.len(), 2);
        assert_eq!(st.transitions.len(), 1);
        assert_eq!(st.transitions[0].property, "opacity");
        assert_eq!(st.transitions[0].duration_ms, 200.0);
        let anim = st.animation.clone().expect("animation");
        assert_eq!(anim.name, "pulse");
        // Sampling: midpoint.
        let (op, m) = sample_animation(&anim, &css.keyframes[0], 1.0, 500.0).expect("sample");
        assert!((op - 0.5).abs() < 0.01, "opacity {op}");
        assert!((m.e - 50.0).abs() < 1.0, "tx {}", m.e);
        // Transition progress: linear mid.
        assert!((transition_progress(st, "opacity", 100.0) - 0.5).abs() < 0.01);
        assert_eq!(transition_progress(st, "color", 1000.0), 1.0);
        // Bad transform degrades to none, never panics.
        let css2 = parse_stylesheet("div { transform: wobble(3); }", 1280);
        let cs2 = compute_styles(&doc, &css2, 1280);
        assert!(cs2.get(&div).expect("div").transform.is_none());
    }

    #[test]
    fn g4_direction_inherits_and_defaults_ltr() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet("body { direction: rtl; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(cs.get(&div).expect("div").direction, Direction::Rtl);
        let css2 = parse_stylesheet("", 1280);
        let cs2 = compute_styles(&doc, &css2, 1280);
        assert_eq!(cs2.get(&div).expect("div").direction, Direction::Ltr);
    }

    #[test]
    fn lane27_compute_styles_borrowed_cascade_lossless() {
        // Lane 27 (X3/FR-X2 lossless): compute_styles must keep the
        // exact cascade/inheritance/logical-mapping results while
        // borrowing declarations instead of cloning per match. Pins:
        // specificity+order winner, inheritance, inline-important,
        // logical longhand mapping under rtl, float inline-start.
        let (doc, _body, div) = doc_with_div(
            vec![(
                "id".into(),
                "main".into(),
            ), (
                "class".into(),
                "card".into(),
            ), (
                "style".into(),
                "direction: rtl; margin-inline-start: 7px; float: inline-start; color: rgb(1,2,3)".into(),
            )],
            "x",
        );
        let css = parse_stylesheet(
            "body { color: rgb(10,20,30); font-size: 20px; visibility: hidden; } \
             div { color: blue; } .card { color: green; } #main { color: purple; } \
             div { color: red !important; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        // Author !important (red) beats #id purple and inline normal.
        assert_eq!(st.color, parse_color("red").expect("red"));
        assert_eq!(st.direction, Direction::Rtl);
        // rtl: margin-inline-start -> margin-right 7px; float inline-start -> right.
        assert_eq!(st.margin_right, Length::Px(7.0));
        assert_eq!(st.margin_left, Length::Px(0.0));
        assert_eq!(st.float, Float::Right);
        // Inherited from body (font-size 20px, visibility hidden).
        assert_eq!(st.font_size, 20.0);
        assert_eq!(st.visibility, "hidden");
        // Later same-origin rule wins on order without !important.
        let css2 = parse_stylesheet("div { color: blue; } div { color: green; }", 1280);
        let cs2 = compute_styles(&doc, &css2, 1280);
        // Inline normal beats author normal (no !important in css2):
        // rgb(1,2,3) from the style attribute wins over both div rules.
        assert_eq!(cs2.get(&div).expect("div").color, Color::rgb(1, 2, 3));
    }

    #[test]
    fn a9_skew_two_arg_and_grad_angle_parse() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        // `skew(ax, ay)` resolves to ONE spec matrix (d stays 1), which is
        // distinct from composing skewX * skewY (d = 1 - tan(ax)*tan(ay)).
        let css = parse_stylesheet("div { transform: skew(30deg, 15deg); }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.transform.0, vec![TransformFn::Skew(30.0, 15.0)]);
        let m = st.transform.to_affine(16.0, 0.0, 0.0);
        assert_eq!(m, Affine2::skew_deg(30.0, 15.0));
        assert_eq!(m.d, 1.0);
        let composed = Affine2::skew_x_deg(30.0).mul(Affine2::skew_y_deg(15.0));
        assert_ne!(m, composed);
        // One-arg `skew(ax)` is skewX(ax): ay defaults to 0.
        let css1 = parse_stylesheet("div { transform: skew(30deg); }", 1280);
        let cs1 = compute_styles(&doc, &css1, 1280);
        let st1 = cs1.get(&div).expect("div");
        assert_eq!(st1.transform.0, vec![TransformFn::Skew(30.0, 0.0)]);
        assert_eq!(
            st1.transform.to_affine(16.0, 0.0, 0.0),
            Affine2::skew_x_deg(30.0)
        );
        // `grad`: 400grad = 360deg, so 100grad == 90deg.
        let css2 = parse_stylesheet("div { transform: rotate(100grad); }", 1280);
        let cs2 = compute_styles(&doc, &css2, 1280);
        let st2 = cs2.get(&div).expect("div");
        assert_eq!(
            st2.transform.to_affine(16.0, 0.0, 0.0),
            Affine2::rotate_deg(90.0)
        );
        // Bad second skew angle drops the whole declaration (never panics).
        let css3 = parse_stylesheet("div { transform: skew(10deg, nope); }", 1280);
        let cs3 = compute_styles(&doc, &css3, 1280);
        assert!(cs3.get(&div).expect("div").transform.is_none());
        // Interpolation: skew lists lerp both angles.
        let from = TransformList(vec![TransformFn::Skew(0.0, 0.0)]);
        let to = TransformList(vec![TransformFn::Skew(30.0, 60.0)]);
        assert_eq!(
            TransformList::interpolate(&from, &to, 0.5, 16.0, 0.0, 0.0),
            Affine2::skew_deg(15.0, 30.0)
        );
    }

    #[test]
    fn g4_logical_box_props_map_by_direction() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        // LTR (default): inline-start=left, inline-end=right;
        // block-start=top, block-end=bottom.
        let css = parse_stylesheet(
            "div { margin-inline-start: 10px; margin-inline-end: 20px; \
             padding-block-start: 3px; padding-block-end: 4px; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.margin_left, Length::Px(10.0));
        assert_eq!(st.margin_right, Length::Px(20.0));
        assert_eq!(st.padding_top, Length::Px(3.0));
        assert_eq!(st.padding_bottom, Length::Px(4.0));
        // RTL: inline sides flip; block sides do not.
        let css = parse_stylesheet(
            "body { direction: rtl; } div { margin-inline-start: 10px; \
             margin-inline-end: 20px; padding-block-start: 3px; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.margin_right, Length::Px(10.0));
        assert_eq!(st.margin_left, Length::Px(20.0));
        assert_eq!(st.padding_top, Length::Px(3.0));
        // Shorthands: 1 value = both, 2 values = start end.
        let css = parse_stylesheet(
            "div { direction: rtl; margin-inline: 5px 6px; padding-block: 7px; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.margin_right, Length::Px(5.0));
        assert_eq!(st.margin_left, Length::Px(6.0));
        assert_eq!(st.padding_top, Length::Px(7.0));
        assert_eq!(st.padding_bottom, Length::Px(7.0));
        // Later physical longhand wins its side over the logical one
        // (same origin/specificity, source order decides).
        let css = parse_stylesheet(
            "div { margin-inline-start: 10px; margin-left: 30px; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.margin_left, Length::Px(30.0));
        // Bad logical values are dropped, never panic, sides stay 0.
        let css = parse_stylesheet(
            "div { margin-inline-start: nope; margin-inline: 1px 2px 3px; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.margin_left, Length::Px(0.0));
        assert_eq!(st.margin_right, Length::Px(0.0));
    }

    #[test]
    fn g4_logical_inset_border_props_map_by_direction() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        // LTR inset: inline-start=left, block-start=top.
        let css = parse_stylesheet(
            "div { position: absolute; inset-inline-start: 1px; inset-inline-end: 2px;              inset-block-start: 3px; inset-block-end: 4px; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.left, Length::Px(1.0));
        assert_eq!(st.right, Length::Px(2.0));
        assert_eq!(st.top, Length::Px(3.0));
        assert_eq!(st.bottom, Length::Px(4.0));
        // RTL inset flips inline; block unchanged.
        let css = parse_stylesheet(
            "div { direction: rtl; inset-inline-start: 1px; inset-block-end: 4px;              inset-inline: 5px 6px; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.right, Length::Px(5.0));
        assert_eq!(st.left, Length::Px(6.0));
        assert_eq!(st.bottom, Length::Px(4.0));
        // Physical `inset` shorthand (top right bottom left).
        let css = parse_stylesheet("div { inset: 1px 2px 3px 4px; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.top, Length::Px(1.0));
        assert_eq!(st.right, Length::Px(2.0));
        assert_eq!(st.bottom, Length::Px(3.0));
        assert_eq!(st.left, Length::Px(4.0));
        // Border logical longhands + shorthand, LTR then RTL.
        let css = parse_stylesheet(
            "div { border-inline-start: 2px solid red; border-block-end-width: 5px; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.border_width[3], Length::Px(2.0)); // left idx 3
        assert_eq!(st.border_style[3], BorderStyle::Solid);
        assert_eq!(st.border_width[2], Length::Px(5.0)); // bottom idx 2
        let css = parse_stylesheet(
            "body { direction: rtl; } div { border-inline-start-width: 7px;              border-inline: 1px dashed blue; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        // inline shorthand later in source order wins both sides (RTL:
        // inline-start=right). border-width longhand before it loses.
        assert_eq!(st.border_width[1], Length::Px(1.0)); // right idx 1
        assert_eq!(st.border_width[3], Length::Px(1.0)); // left idx 3
        assert_eq!(st.border_style[1], BorderStyle::Dashed);
        // Later physical longhand wins over earlier logical.
        let css = parse_stylesheet("div { inset-inline-start: 9px; left: 30px; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(cs.get(&div).expect("div").left, Length::Px(30.0));
        // Bad logical values dropped, never panic.
        let css = parse_stylesheet(
            "div { inset-inline-start: nope; inset-inline: 1px 2px 3px;              border-inline-start: nope; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        // `left` defaults to Auto (no inset set); bad logical values
        // are dropped, never applied.
        assert_eq!(st.left, Length::Auto);
        // border-inline-start with junk: width defaults/medium path in
        // expand_border_shorthand (no width token => 3px solid? style
        // none) — assert only that it does not panic and left stays
        // parseable/structured.
        let _ = st.border_width[3];
    }

    #[test]
    fn g4_logical_float_clear_values_map_by_direction() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        // LTR (default): inline-start=left, inline-end=right.
        let css = parse_stylesheet("div { float: inline-start; clear: inline-end; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.float, Float::Left);
        assert_eq!(st.clear, Clear::Right);
        // RTL on the element itself flips both; block values unaffected.
        let css = parse_stylesheet(
            "div { direction: rtl; float: inline-start; clear: inline-end; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.float, Float::Right);
        assert_eq!(st.clear, Clear::Left);
        // RTL inherited from body resolves the same way.
        let css = parse_stylesheet(
            "body { direction: rtl; } div { float: inline-end; clear: both; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.float, Float::Left);
        assert_eq!(st.clear, Clear::Both);
        // Direction declared after the float in source order still
        // decides (final cascaded direction wins, like logical props).
        let css = parse_stylesheet("div { float: inline-start; direction: rtl; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(cs.get(&div).expect("div").float, Float::Right);
        // Physical values and `none` pass through untouched under RTL.
        let css = parse_stylesheet("div { direction: rtl; float: left; clear: none; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.float, Float::Left);
        assert_eq!(st.clear, Clear::None);
        // Later physical longhand wins its property over the logical
        // value (same origin/specificity, source order decides).
        let css = parse_stylesheet(
            "div { direction: rtl; float: inline-start; float: left; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(cs.get(&div).expect("div").float, Float::Left);
        // Block logical values are out of scope for the horizontal
        // writing mode and invalid for float/clear: dropped, never
        // panic, defaults stay (float none / clear none).
        let css = parse_stylesheet("div { float: block-start; clear: block-end; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.float, Float::None);
        assert_eq!(st.clear, Clear::None);
        // Bad values likewise dropped, never panic.
        let css = parse_stylesheet("div { float: nope; clear: inline-middle; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.float, Float::None);
        assert_eq!(st.clear, Clear::None);
    }

    #[test]
    fn a9_affine_inverted_round_trips_and_rejects_singular() {
        let m = Affine2::translate(10.0, -4.0)
            .mul(Affine2::rotate_deg(30.0))
            .mul(Affine2::scale(2.0, 0.5));
        let inv = m.inverted().expect("invertible");
        let (x, y) = m.apply(3.0, 7.0);
        let (bx, by) = inv.apply(x, y);
        assert!((bx - 3.0).abs() < 1e-4, "bx {bx}");
        assert!((by - 7.0).abs() < 1e-4, "by {by}");
        assert!(Affine2::scale(0.0, 1.0).inverted().is_none());
        let mut nan = Affine2::IDENTITY;
        nan.a = f32::NAN;
        assert!(nan.inverted().is_none());
    }

    #[test]
    fn x3_keyword_matching_is_allocation_free_and_case_insensitive() {
        // Mixed-case keywords/values must resolve exactly as the former
        // lowercased-copy path did (X3/FR-X2 lossless), including stored
        // lowercase text-align/visibility/unicode-bidi.
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet(
            "div { DISPLAY: FLEX; CoLoR: RED; width: 10PX; height: 2EM; \
             font-weight: BOLD; text-align: CENTER; visibility: HIDDEN; \
             box-sizing: BORDER-BOX; float: LEFT; clear: BOTH; \
             position: RELATIVE; flex-direction: COLUMN-REVERSE; \
             flex-wrap: WRAP; justify-content: SPACE-BETWEEN; \
             align-items: CENTER; align-self: FLEX-END; \
             border-top-style: SOLID; border-left-width: THICK; \
             direction: RTL; unicode-bidi: ISOLATE; \
             box-shadow: 1PX 2px RED INSET; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.display, Display::Flex);
        assert_eq!(st.color, Color::rgb(255, 0, 0));
        assert_eq!(st.width, Length::Px(10.0));
        assert_eq!(st.height, Length::Em(2.0));
        assert_eq!(st.font_weight, 700);
        assert_eq!(st.text_align, "center");
        assert_eq!(st.visibility, "hidden");
        assert_eq!(st.box_sizing, BoxSizing::BorderBox);
        assert_eq!(st.float, Float::Left);
        assert_eq!(st.clear, Clear::Both);
        assert_eq!(st.position, Position::Relative);
        assert_eq!(st.flex_direction, FlexDirection::ColumnReverse);
        assert_eq!(st.flex_wrap, FlexWrap::Wrap);
        assert_eq!(st.justify_content, JustifyContent::SpaceBetween);
        assert_eq!(st.align_items, AlignItems::Center);
        assert_eq!(st.align_self, AlignSelf::FlexEnd);
        assert_eq!(st.border_style[0], BorderStyle::Solid);
        assert_eq!(st.border_width[3], Length::Px(5.0));
        assert_eq!(st.direction, Direction::Rtl);
        assert_eq!(st.unicode_bidi, "isolate");
        let shadow = st.box_shadow.expect("shadow");
        assert_eq!(shadow.offset_x, 1.0);
        assert_eq!(shadow.color, Color::rgb(255, 0, 0));
        // `ua_display` trims + folds case in place; unknown tags inline.
        assert_eq!(ua_display(" DIV "), Display::Block);
        assert_eq!(ua_display("SCRIPT"), Display::None);
        assert_eq!(ua_display("custom-el"), Display::Inline);
        // Colors: hex case, RGB()/HSL() function names, named case.
        assert_eq!(parse_color("#FF8800"), Some(Color::rgb(255, 136, 0)));
        assert_eq!(parse_color("RGB(1,2,3)"), Some(Color::rgb(1, 2, 3)));
        assert!(parse_color("HSL(120, 50%, 50%)").is_some());
        assert_eq!(parse_color("TRANSPARENT"), parse_color("transparent"));
        // Length units: case-insensitive, numbers parsed on original text.
        assert_eq!(parse_length(" 3.5PX "), Some(Length::Px(3.5)));
        assert_eq!(parse_length("AUTO"), Some(Length::Auto));
        // Angles/times: mixed-case suffixes, `grad` before `rad`.
        assert!((parse_angle("100GRAD").unwrap() - 90.0).abs() < 1e-4);
        assert!((parse_angle("1Rad").unwrap() - 57.29578).abs() < 1e-3);
        assert_eq!(parse_time_ms("250MS"), Some(250.0));
        assert_eq!(parse_time_ms("2S"), Some(2000.0));
        // Timing keywords + cubic-bezier prefix in mixed case.
        assert_eq!(
            TimingFunction::parse("EASE-IN-OUT"),
            Some(TimingFunction::EaseInOut)
        );
        assert_eq!(
            TimingFunction::parse("CUBIC-BEZIER(0.1, 0.2, 0.3, 0.4)"),
            Some(TimingFunction::CubicBezier(0.1, 0.2, 0.3, 0.4))
        );
        // Transform function names + origin keywords ignore case.
        let css = parse_stylesheet(
            "div { transform: TRANSLATEX(10px) Rotate(90DEG); transform-origin: RIGHT BOTTOM; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(
            st.transform.0,
            vec![
                TransformFn::TranslateX(Length::Px(10.0)),
                TransformFn::Rotate(90.0),
            ]
        );
        assert_eq!(st.transform_origin, (1.0, 1.0));
        // Animation timing token must classify as timing (not name):
        // `ease-in-out` is not a numeric/fill/keyword token.
        let css = parse_stylesheet("div { animation: pulse 1s ease-in-out infinite; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        let anim = cs
            .get(&div)
            .expect("div")
            .animation
            .as_ref()
            .expect("animation");
        assert_eq!(anim.name, "pulse");
        assert_eq!(anim.timing, TimingFunction::EaseInOut);
        assert_eq!(anim.iteration_count, f32::INFINITY);
        // Logical float value in mixed case still maps by direction.
        let css = parse_stylesheet("div { direction: rtl; float: INLINE-START; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(cs.get(&div).expect("div").float, Float::Right);
    }

    #[test]
    fn lane22_declaration_parse_is_lossless() {
        // Pins for the lane-22 alloc-free declaration path: the
        // backward !important scan, streamed rgb()/hsl() parts,
        // fixed-array box shorthand, byte-wise comment strip, and
        // in-place border/flex keyword compares must match the old
        // allocating implementation exactly (X3/FR-X2 lossless).
        let decls = parse_declarations("color: RED !IMPORTANT; margin: 10px 20px");
        assert_eq!(decls.len(), 5);
        assert_eq!(decls[0].property, "color");
        assert_eq!(decls[0].value, "RED");
        assert!(decls[0].important);
        assert_eq!(decls[1].property, "margin-top");
        assert_eq!(decls[1].value, "10px");
        assert_eq!(decls[2].property, "margin-right");
        assert_eq!(decls[2].value, "20px");
        assert!(!decls[1].important);
        // Trailing whitespace/words after !important do not hide it
        // from the last-occurrence scan (old rfind semantics).
        let decls = parse_declarations("color: blue!important}");
        assert_eq!(decls.len(), 1);
        assert_eq!(decls[0].value, "blue");
        assert!(decls[0].important);
        // rgb()/rgba()/hsl() shapes: CSS Color 4 optional alpha supported.
        assert_eq!(parse_color("rgb( 1 , 2 , 3 )"), Some(Color::rgb(1, 2, 3)));
        assert_eq!(parse_color("rgb(1,2)"), None);
        assert_eq!(parse_color("rgb(1,2,3,4)"), Some(Color::rgb(1, 2, 3)));
        assert_eq!(
            parse_color("rgba(1,2,3,0.5)"),
            parse_color("rgba(1, 2, 3, 0.5)")
        );
        assert_eq!(parse_color("rgba(1,2,3)"), Some(Color::rgb(1, 2, 3)));
        assert!(parse_color("hsl(120, 50%, 50%)").is_some());
        assert_eq!(parse_color("hsl(120, 50%)"), None);
        assert!(parse_color("hsl(120, 50%, 50%, 0.5)").is_some());
        // Box shorthand arity: 5 values or a bad token drops the decl.
        assert!(expand_box_shorthand("margin", "1px 2px 3px 4px 5px", false).is_empty());
        assert!(expand_box_shorthand("margin", "1px bogus", false).is_empty());
        assert_eq!(
            expand_box_shorthand("margin", "1px 2px 3px", false).len(),
            4
        );
        assert!(expand_logical_box_shorthand("margin-inline", "1px 2px 3px", false).is_empty());
        assert_eq!(
            expand_logical_box_shorthand("margin-inline", "1px 2px", false).len(),
            2
        );
        // Comment strip is byte-identical incl. multibyte content.
        assert_eq!(strip_comments("a/*x*/b"), "ab");
        assert_eq!(strip_comments("/*unterminated"), "");
        assert_eq!(strip_comments("café/* café */x"), "caféx");
        assert_eq!(
            strip_comments("no comments / * here"),
            "no comments / * here"
        );
        // Border shorthand: CURRENTCOLOR token (any case) is not a color.
        let decls = parse_declarations("border: 2px SOLID CURRENTCOLOR");
        let props: Vec<&str> = decls.iter().map(|d| d.property.as_str()).collect();
        assert!(props.contains(&"border-top-color"));
        let color_decl = decls
            .iter()
            .find(|d| d.property == "border-top-color")
            .expect("border color decl");
        assert_eq!(color_decl.value, "currentcolor");
        let style_decl = decls
            .iter()
            .find(|d| d.property == "border-top-style")
            .expect("border style decl");
        assert_eq!(style_decl.value, "solid");
        // Flex shorthand keywords compare case-insensitively in place;
        // 4+ tokens drop, single non-keyword token is a basis.
        let decls = parse_declarations("flex: NONE");
        assert_eq!(decls[0].value, "0");
        assert_eq!(decls[2].value, "auto");
        assert!(parse_declarations("flex: 1 2 3 4").is_empty());
        let decls = parse_declarations("flex: 50%");
        assert_eq!(decls[0].value, "1");
        assert_eq!(decls[2].value, "50%");
    }

    #[test]
    fn lane25_css_streamed_paths_match_legacy() {
        // Pins for the lane-25 alloc-free paths: fixed-array
        // expand_border_sides, streaming class membership in
        // compound_matches, and in-place @media/@keyframes prefix
        // + media_matches case folding (rows A3/A13/X3 stay
        // IN_PROGRESS; no PASS claim).
        //
        // expand_border_sides arity + 1-4 value replication.
        assert!(expand_border_sides("border-width", "", false).is_empty());
        assert!(expand_border_sides("border-width", "1px 2px 3px 4px 5px", false).is_empty());
        let one = expand_border_sides("border-width", "3px", false);
        assert_eq!(one.len(), 4);
        assert!(one.iter().all(|d| d.value == "3px"));
        let two = expand_border_sides("border-style", "solid dashed", false);
        assert_eq!(two.len(), 4);
        assert_eq!(two[0].value, "solid");
        assert_eq!(two[1].value, "dashed");
        assert_eq!(two[2].value, "solid");
        assert_eq!(two[3].value, "dashed");
        assert_eq!(two[0].property, "border-top-style");
        assert_eq!(two[3].property, "border-left-style");
        // Invalid token in any slot drops the whole declaration.
        assert!(expand_border_sides("border-width", "1px bogus", false).is_empty());
        // border-color accepts currentcolor (any case) like before.
        let color = expand_border_sides("border-color", "currentColor red", false);
        assert_eq!(color.len(), 4);
        assert_eq!(color[0].value, "currentColor");

        // Streaming class membership: present / absent / duplicate
        // tokens / empty class attr all behave as the Vec version.
        let (doc, _body, div) = doc_with_div(
            vec![("class".to_string(), "alpha  beta\talpha".to_string())],
            "x",
        );
        let sheet = parse_stylesheet(".beta { color: red; } .gamma { color: blue; }", 1280);
        assert_eq!(
            compute_styles(&doc, &sheet, 1280)
                .get(&div)
                .expect("div")
                .color,
            parse_color("red").expect("red")
        );
        let (_doc2, _b2, div2) = doc_with_div(vec![], "x");
        assert_eq!(
            compute_styles(&_doc2, &sheet, 1280)
                .get(&div2)
                .expect("div")
                .color,
            Color::rgb(0, 0, 0)
        );

        // @media in place: uppercase at-rule/feature/value/unit
        // still matches (the old lowercased-copy behavior), unknown
        // features still never match. `@MEDIA` prefix boundary:
        // `@mediax` is not `@media` — same starts_with semantics
        // as the old code (prefix match, no word boundary), pinned
        // here via a width condition that would match if either
        // prefix path accepted it differently.
        let upper =
            "@MEDIA (MIN-WIDTH: 100PX) and (PREFERS-COLOR-SCHEME: DARK) { div { color: red; } }";
        let sheet = parse_stylesheet_with_scheme_and_contrast(
            upper,
            1280,
            ColorScheme::Dark,
            ContrastPreference::NoPreference,
        );
        assert_eq!(
            compute_styles(&doc, &sheet, 1280)
                .get(&div)
                .expect("div")
                .color,
            parse_color("red").expect("red")
        );
        // Same sheet fails on width and on scheme (conjunction).
        let narrow = parse_stylesheet_with_scheme_and_contrast(
            upper,
            50,
            ColorScheme::Dark,
            ContrastPreference::NoPreference,
        );
        assert_eq!(
            compute_styles(&doc, &narrow, 50)
                .get(&div)
                .expect("div")
                .color,
            Color::rgb(0, 0, 0)
        );

        // MQ4 `not` negation (GitHub/Primer mobile closures): the
        // caller passes the FULL `@media ...` prelude, so detection
        // must skip the at-rule keyword first; negated failures must
        // invert instead of short-circuiting false. At 393px:
        // `not (width >= 1012px)` matches (mobile-only rules kept),
        // `(width<=1011.98px)` matches, `(width>=1012px)` does not.
        assert!(media_query_matches("@media not (width >= 1012px)", 393));
        assert!(!media_query_matches("@media not (width >= 1012px)", 1280));
        assert!(media_query_matches("@media (width<=1011.98px)", 393));
        assert!(!media_query_matches("@media (width>=1012px)", 393));
        assert!(media_query_matches("not (min-width: 1012px)", 393));
        assert!(!media_query_matches("(min-width: 1012px)", 393));

        // @KEYFRAMES in place: uppercase prefix still parses the
        // block (name from the original slice after the prefix).
        let kf = parse_stylesheet_with_scheme_and_contrast(
            "@KEYFRAMES Spin { from { opacity: 0; } }",
            1280,
            ColorScheme::Light,
            ContrastPreference::NoPreference,
        );
        assert_eq!(kf.keyframes.len(), 1);
        assert_eq!(kf.keyframes[0].name, "Spin");
    }
    #[test]
    fn lane49_apply_declaration_borrowed_lossless() {
        // Lane 49 (X3/FR-X2 lossless): apply_declaration now takes
        // borrowed (property, value) directly — compute_styles no
        // longer builds an owned temp Declaration + value.to_string()
        // per cascaded winner before applying. Same computed styles:
        // physical + logical remap (rtl margin-inline-start, float
        // inline-start), background first-color-token, font-family
        // trim, unicode-bidi keyword, border side index, transform/
        // transition/animation/box-shadow typed parses.
        let (doc, _body, div) = doc_with_div(
            vec![("style".into(), "direction: rtl; float: inline-start".into())],
            "x",
        );
        let css = parse_stylesheet(
            "div { margin-inline-start: 9px; background: url(x) #112233; \
             font-family:  Arial, sans-serif ; unicode-bidi: Embed; \
             border-top-width: 2px; border-top-style: dashed; \
             transform: translateX(4px); \
             transition: opacity 100ms ease; animation: spin 1s linear; \
             box-shadow: 1px 2px 3px red; opacity: 0.5; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.margin_right, Length::Px(9.0));
        assert_eq!(st.margin_left, Length::Px(0.0));
        assert_eq!(st.float, Float::Right);
        assert_eq!(st.background_color, Color::rgb(0x11, 0x22, 0x33));
        assert_eq!(st.font_family, "Arial, sans-serif");
        assert_eq!(st.unicode_bidi, "embed");
        assert_eq!(st.border_width[0], Length::Px(2.0));
        assert_eq!(st.border_style[0], BorderStyle::Dashed);
        assert_eq!(
            st.transform.0,
            vec![TransformFn::TranslateX(Length::Px(4.0))]
        );
        assert_eq!(st.transitions.len(), 1);
        assert_eq!(st.transitions[0].property, "opacity");
        let anim = st.animation.as_ref().expect("animation");
        assert_eq!(anim.name, "spin");
        let shadow = st.box_shadow.expect("box-shadow");
        assert_eq!(
            (shadow.offset_x, shadow.offset_y, shadow.blur_radius),
            (1.0, 2.0, 3.0)
        );
        assert_eq!(st.opacity, 0.5);
    }

    #[test]
    fn lane50_cascade_borrowed_apply_lossless() {
        // Lane 50 (A3/FR-A2, X3/FR-X2 lossless): winners now apply
        // from borrowed `&str` slices (`apply_declaration` takes
        // property/value directly, the remapped property rides in a
        // local `Cow`) instead of an owned `Declaration` copy per
        // winner. Computed results must be byte-identical: physical
        // longhands, logical remaps (incl. the `format!` border
        // path), value-remapped float/clear, long values, and the
        // owned-String style fields.
        let (doc, _body, div) = doc_with_div(vec![("id".into(), "m".into())], "x");
        let css = parse_stylesheet(
            "div { margin-inline-start: 7px; padding-block-end: 3px; \n\
             border-inline-start-width: 2px; border-inline-start-color: red; \n\
             float: inline-start; font-family: Helvetica Neue; \n\
             text-align: CENTER; visibility: HIDDEN; unicode-bidi: embed; \n\
             width: 123px; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div style");
        assert_eq!(st.margin_left, Length::Px(7.0));
        assert_eq!(st.padding_bottom, Length::Px(3.0));
        assert_eq!(st.border_width[3], Length::Px(2.0));
        assert_eq!(st.border_color[3], Some(parse_color("red").expect("red")));
        assert_eq!(st.font_family, "Helvetica Neue");
        assert_eq!(st.text_align, "center");
        assert_eq!(st.visibility, "hidden");
        assert_eq!(st.unicode_bidi, "embed");
        assert_eq!(st.width, Length::Px(123.0));

        // RTL: inline-start flips to the right side, logical float
        // flips with it.
        let css_rtl = parse_stylesheet(
            "div { direction: rtl; margin-inline-start: 9px; float: inline-start; }",
            1280,
        );
        let cs_rtl = compute_styles(&doc, &css_rtl, 1280);
        let st_rtl = cs_rtl.get(&div).expect("div rtl style");
        assert_eq!(st_rtl.margin_right, Length::Px(9.0));
        assert_eq!(st_rtl.margin_left, Length::Px(0.0));
        assert_eq!(st_rtl.float, Float::Right);
    }

    #[test]
    fn lane53_ua_once_and_pseudo_position_lossless() {
        // Lane 53 (A3/FR-A2, X3/FR-X2 lossless): two structural
        // cuts, both behavior-identical —
        // (1) the UA sheet is parsed once per process via
        // `ua_stylesheet()` (`OnceLock`) instead of re-parsing the
        // constant `UA_STYLESHEET` on every `compute_styles` call;
        // (2) `:first-child`/`:last-child`/`:nth-child` count
        // element siblings in place (`element_position`) instead
        // of collecting a `Vec<NodeId>` per pseudo check.
        // Computed styles and match decisions must be identical,
        // including text-node siblings being skipped, all `nth`
        // forms, non-element subjects, and UA display/weight rules
        // at multiple viewport widths.
        let mut doc = Document::new();
        let html = doc.append_element(0, "html", vec![]).expect("html");
        let _head = doc.append_element(html, "head", vec![]).expect("head");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        doc.append_text(body, "lead").expect("lead text");
        let d1 = doc.append_element(body, "div", vec![]).expect("d1");
        doc.append_text(body, "mid").expect("mid text");
        let d2 = doc.append_element(body, "div", vec![]).expect("d2");
        let d3 = doc.append_element(body, "div", vec![]).expect("d3");
        doc.append_text(d2, "x").expect("d2 text");

        let first = parse_selector("div:first-child").expect("first");
        let last = parse_selector("div:last-child").expect("last");
        let nth1 = parse_selector("div:nth-child(1)").expect("nth1");
        let nth2 = parse_selector(":nth-child(2)").expect("nth2");
        let odd = parse_selector(":nth-child(odd)").expect("odd");
        let even = parse_selector(":nth-child(even)").expect("even");
        let neg = parse_selector(":nth-child(-n+2)").expect("neg");
        let step = parse_selector(":nth-child(2n+1)").expect("step");
        let zero = parse_selector(":nth-child(0)").expect("zero");

        // Position among ELEMENT siblings only (text nodes skipped):
        // d1=1, d2=2, d3=3. A position check on a non-element (the
        // "mid" text node, found via children_of order) fails.
        assert!(matches_selector(&doc, d1, &first));
        assert!(!matches_selector(&doc, d2, &first));
        assert!(!matches_selector(&doc, d3, &first));
        assert!(matches_selector(&doc, d3, &last));
        assert!(!matches_selector(&doc, d1, &last));
        assert!(matches_selector(&doc, d1, &nth1));
        assert!(!matches_selector(&doc, d2, &nth1));
        assert!(matches_selector(&doc, d2, &nth2));
        assert!(matches_selector(&doc, d1, &odd));
        assert!(matches_selector(&doc, d3, &odd));
        assert!(!matches_selector(&doc, d2, &odd));
        assert!(matches_selector(&doc, d2, &even));
        assert!(!matches_selector(&doc, d1, &even));
        assert!(matches_selector(&doc, d1, &neg));
        assert!(matches_selector(&doc, d2, &neg));
        assert!(!matches_selector(&doc, d3, &neg));
        assert!(matches_selector(&doc, d3, &step));
        assert!(!matches_selector(&doc, d2, &step));
        assert!(!matches_selector(&doc, d1, &zero));
        assert!(!matches_selector(&doc, d3, &zero));
        // Non-element subject: never matches a structural pseudo.
        let text_node = doc
            .children_of(body)
            .iter()
            .copied()
            .find(|&c| !matches!(doc.node(c).map(|n| &n.data), Ok(NodeData::Element(_))))
            .expect("a text sibling");
        assert!(!matches_selector(&doc, text_node, &first));
        assert!(!matches_selector(&doc, text_node, &last));
        assert!(!matches_selector(&doc, text_node, &nth1));

        // UA rules apply identically across repeated cascades and
        // viewport widths (the sheet has no @media): display for
        // block vs none tags, h1 size/weight, body margin.
        let empty = parse_stylesheet("", 1280);
        for width in [800u32, 1280, 1920] {
            let cs = compute_styles(&doc, &empty, width);
            assert_eq!(cs.get(&d1).expect("d1").display, Display::Block);
            assert_eq!(cs.get(&_head).expect("head").display, Display::None);
            assert_eq!(cs.get(&body).expect("body").display, Display::Block);
            assert_eq!(cs.get(&body).expect("body").margin_top, Length::Px(8.0));
        }
        // The shared parse is the same sheet the constant parses to.
        assert_eq!(ua_stylesheet(), &parse_stylesheet(UA_STYLESHEET, 0));
        assert_eq!(ua_stylesheet(), &parse_stylesheet(UA_STYLESHEET, 1920));

        // End-to-end: nth-child rules cascade through compute_styles.
        let css = parse_stylesheet(
            "div:nth-child(2) { color: red; } div:last-child { font-weight: bold; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(
            cs.get(&d2).expect("d2").color,
            parse_color("red").expect("red")
        );
        assert_eq!(cs.get(&d1).expect("d1").color, Color::rgb(0, 0, 0));
        assert_eq!(cs.get(&d3).expect("d3").font_weight, 700);
        assert_eq!(cs.get(&d1).expect("d1").font_weight, 400);
    }

    #[test]
    fn media_range_syntax_matches() {
        // MQ4 range syntax (GitHub Primer shape): width comparisons
        // without the `min-`/`max-` prefix, rem lengths, chained
        // ranges, and (hover)/(pointer) features.
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet(
            "@media (width >= 768px) { div { color: red; } } \
             @media (width < 48rem) { div { color: blue; } } \
             @media (hover:none) { div { background-color: #00ff00; } } \
             @media (600px <= width < 900px) { div { font-size: 20px; } }",
            800,
        );
        let cs = compute_styles(&doc, &css, 800);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.color, parse_color("red").expect("red")); // 800>=768; 800<768 false
        assert_eq!(st.background_color, Color::rgb(0, 255, 0));
        assert_eq!(st.font_size, 20.0);
        // Below the range: no rule matches, defaults hold.
        let css2 = parse_stylesheet("@media (width >= 768px) { div { color: red; } }", 400);
        let cs2 = compute_styles(&doc, &css2, 400);
        assert_ne!(
            cs2.get(&div).expect("div").color,
            parse_color("red").expect("red")
        );
    }

    #[test]
    fn closeout3_css_fidelity() {
        // display:contents parses; white-space nowrap stored.
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet(
            "div { display: contents; white-space: nowrap; color: oklch(0.6 0.15 250); }",
            393,
        );
        let cs = compute_styles(&doc, &css, 393);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.display, Display::Contents);
        assert_eq!(st.white_space, "nowrap");
        // oklch blue-ish: B dominant, non-black.
        assert!(st.color.b > st.color.r, "oklch resolves: {st:?}");
        assert!(st.color.r > 0 || st.color.g > 0 || st.color.b > 0);
        // touch media semantics at phone width.
        assert!(media_query_matches("(hover:none)", 393));
        assert!(!media_query_matches("(hover:hover)", 393));
        assert!(media_query_matches("(pointer:coarse)", 393));
        // [hidden] force-hide survives author display:flex.
        let (mut doc2, _b2, _x) = doc_with_div(vec![], "y");
        let hidden_el = doc2
            .append_element(
                doc2.children_of(doc2.document_node())
                    .first()
                    .copied()
                    .unwrap_or(doc2.document_node()),
                "section",
                vec![("hidden".into(), "".into()), ("class".into(), "m".into())],
            )
            .expect("section");
        // Ensure section parented under html found above; force-hide
        // is checked on the element itself regardless of tree place.
        let css2 = parse_stylesheet(".m { display: flex; }", 393);
        let cs2 = compute_styles(&doc2, &css2, 393);
        assert_eq!(
            cs2.get(&hidden_el).expect("section").display,
            Display::None,
            "hidden survives author display"
        );
    }

    #[test]
    fn forgiving_pseudo_selectors_parse_and_match() {
        // :where/:not/:is/:has + escaped Tailwind class + unknown
        // pseudo + pseudo-element: the rule must survive and match
        // structurally instead of being dropped whole.
        let (doc, _body, div) = doc_with_div(
            vec![
                ("class".into(), "sm:m-1 card".into()),
                ("data-x".into(), "hello-world".into()),
            ],
            "x",
        );
        let css = parse_stylesheet(
            ".sm\\:m-1 { color: red; } \
             div:where(.card) { background-color: #00ff00; } \
             div:not(.missing) { font-size: 22px; } \
             div:is(.card, .other) { font-weight: 700; } \
             div[data-x^=hello] { line-height: 2.0; } \
             div::before { text-align: right; } \
             div:some-future-pseudo { visibility: hidden; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.color, parse_color("red").expect("red"));
        assert_eq!(st.background_color, Color::rgb(0, 255, 0));
        assert_eq!(st.font_size, 22.0);
        assert_eq!(st.font_weight, 700);
        assert_eq!(st.line_height, 2.0);
        // Pseudo-elements never match their host element.
        assert_eq!(st.text_align, "left");
        // :some-future-pseudo never matches statically.
        assert_eq!(st.visibility, "visible");
    }

    #[test]
    fn pseudo_element_rules_never_style_host_element() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let html = doc.find_first_by_tag("html").expect("html");
        let css = parse_stylesheet(
            "html { width: auto; display: block; border: 0; } \
             html::-webkit-scrollbar { width: 12px; } \
             html::-webkit-scrollbar-thumb { border: 2px solid #000; } \
             html::-webkit-scrollbar-button { display: none; } \
             div::before { opacity: 0; width: 1px; } \
             div::after { display: none; }",
            393,
        );
        let cs = compute_styles(&doc, &css, 393);
        let hs = cs.get(&html).expect("html");
        assert_eq!(hs.display, Display::Block);
        assert_eq!(hs.width, Length::Auto);
        assert_eq!(hs.border_width[0], Length::Px(0.0));
        let ds = cs.get(&div).expect("div");
        assert_eq!(ds.display, Display::Block);
        assert_eq!(ds.opacity, 1.0);
        assert_eq!(ds.width, Length::Auto);
    }

    #[test]
    fn var_in_shorthand_expands_after_resolution() {
        // `margin: var(--gap)`, `border: 1px solid var(--c)`,
        // `background: var(--bg)` — deferred expansion (Primer idiom).
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet(
            ":root { --gap: 12px; --bd: #112233; --bgc: #aabbcc; } \
             div { margin: var(--gap); border: 1px solid var(--bd); background: var(--bgc); }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.margin_top.value_px(16.0, 800.0, 1280.0), Some(12.0));
        assert_eq!(st.margin_right.value_px(16.0, 800.0, 1280.0), Some(12.0));
        assert_eq!(st.background_color, Color::rgb(170, 187, 204));
    }

    #[test]
    fn background_image_url_captured() {
        let (doc, _body, div) = doc_with_div(vec![], "x");
        let css = parse_stylesheet("div { background-image: url(assets/bg.png); }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(
            cs.get(&div).expect("div").background_image_url.as_deref(),
            Some("assets/bg.png")
        );
    }

    #[test]
    fn custom_properties_inherit_and_resolve_fallbacks() {
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let child = doc.append_element(body, "p", vec![]).expect("p");
        let css = parse_stylesheet(
            "html { --fgColor: #112233; } p { color: var(--fgColor); background-color: var(--missing, #aabbcc); }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let p = cs.get(&child).expect("p style");
        assert_eq!(p.color, Color::rgb(0x11, 0x22, 0x33));
        assert_eq!(p.background_color, Color::rgb(0xaa, 0xbb, 0xcc));
    }

    #[test]
    fn layout_hints_gap_radius_overflow_and_link_defaults() {
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let a = doc.append_element(body, "a", vec![]).expect("a");
        let span = doc.append_element(a, "span", vec![]).expect("span");
        let box_el = doc.append_element(body, "div", vec![]).expect("div");
        let css = parse_stylesheet(
            "div { min-width: 20px; max-width: 100px; gap: 6px 12px; border-radius: 8px; overflow: hidden; }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        assert!(cs.get(&a).expect("a").underline);
        assert_eq!(cs.get(&a).expect("a").color, Color::rgb(0x09, 0x69, 0xda));
        assert!(cs.get(&span).expect("span").underline);
        let d = cs.get(&box_el).expect("div");
        assert_eq!(d.min_width, Length::Px(20.0));
        assert_eq!(d.max_width, Length::Px(100.0));
        assert_eq!(d.row_gap, Length::Px(6.0));
        assert_eq!(d.column_gap, Length::Px(12.0));
        assert_eq!(d.border_radius, 8.0);
        assert!(d.overflow_hidden);
    }

    #[test]
    fn calc_layer_supports_gradient_and_z_index() {
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let el = doc.append_element(body, "div", vec![]).expect("div");
        let css = parse_stylesheet(
            "@layer base { @supports (display: flex) { div { width: calc(10px + 2 * 15px); z-index: 9; background-image: linear-gradient(90deg, #ff0000, #0000ff); } } }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let d = cs.get(&el).expect("div");
        assert_eq!(d.width, Length::Px(40.0));
        assert_eq!(d.z_index, Some(9));
        assert_eq!(d.background_color, Color::rgb(255, 0, 0));
    }

    #[test]
    fn calc_viewport_uses_layout_dimensions() {
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let el = doc
            .append_element(html, "div", vec![("class".into(), "panel".into())])
            .expect("panel");
        let css = parse_stylesheet(
            ".panel { width: calc(310px + 100vw); height: calc(100vh - 56px); }",
            393,
        );
        let cs = compute_styles_with_viewport(&doc, &css, 393, 556);
        let st = cs.get(&el).expect("panel");
        assert_eq!(st.width, Length::Px(703.0));
        assert_eq!(st.height, Length::Px(500.0));
    }

    #[test]
    fn grid_and_table_display_parse() {
        assert_eq!(ua_display("tr"), Display::TableRow);
        assert_eq!(ua_display("td"), Display::TableCell);
        assert_eq!(ua_display("table"), Display::Table);
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let g = doc.append_element(html, "div", vec![]).expect("g");
        let css = parse_stylesheet(
            "div { display: grid; grid-template-columns: repeat(3, 1fr); }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(cs.get(&g).expect("g").display, Display::Grid);
        assert_eq!(cs.get(&g).expect("g").grid_columns, 3);
    }

    #[test]
    fn root_selector_and_color4_syntax_and_supports_not() {
        assert_eq!(
            parse_color("rgb(240 246 252 / 0.5)"),
            Some(Color {
                r: 240,
                g: 246,
                b: 252,
                a: 128
            })
        );
        assert_eq!(
            parse_color("#f0f8"),
            Some(Color {
                r: 255,
                g: 0,
                b: 255,
                a: 136
            })
        );
        assert_eq!(ua_display("template"), Display::None);
        assert_eq!(ua_display("svg"), Display::InlineBlock);
        assert_eq!(ua_display("center"), Display::Block);
        assert_eq!(
            parse_color("light-dark(#eeeeee, #222222)"),
            Some(Color::rgb(238, 238, 238))
        );
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let p = doc.append_element(html, "p", vec![]).expect("p");
        let css = parse_stylesheet(
            ":root { --bg: #ffffff; } @supports not (color: red) { p { color: #ff0000; } } @media print { p { color: #00ff00; } } p { background-color: var(--bg); }",
            1280,
        );
        let cs = compute_styles(&doc, &css, 1280);
        let ps = cs.get(&p).expect("p");
        assert_eq!(ps.background_color, Color::rgb(255, 255, 255));
        assert_eq!(ps.color, Color::rgb(0, 0, 0));
        let hidden_div = doc
            .append_element(html, "div", vec![("hidden".into(), "".into())])
            .expect("hidden");
        let tbl = doc.append_element(html, "table", vec![]).expect("table");
        let cs2 = compute_styles(&doc, &css, 1280);
        assert_eq!(cs2.get(&hidden_div).expect("hidden").display, Display::None);
        assert_eq!(cs2.get(&tbl).expect("table").text_align, "left");
    }

    #[test]
    fn border_shorthand_preserves_rgba_color_with_spaces() {
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let div = doc.append_element(html, "div", vec![]).expect("div");
        let css = parse_stylesheet("div { border: 1px solid rgba(0, 0, 0, 0.2); }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.border_width[0], Length::Px(1.0));
        assert_eq!(st.border_style[0], BorderStyle::Solid);
        assert_eq!(
            st.border_color[0],
            Some(Color {
                r: 0,
                g: 0,
                b: 0,
                a: 51
            })
        );
    }

    #[test]
    fn hidden_input_is_force_hidden() {
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let h_input = doc
            .append_element(html, "input", vec![("type".into(), "hidden".into())])
            .expect("hidden input");
        let t_input = doc
            .append_element(html, "input", vec![("type".into(), "text".into())])
            .expect("text input");
        let css = parse_stylesheet("input { display: inline-block; }", 1280);
        let cs = compute_styles(&doc, &css, 1280);
        assert_eq!(cs.get(&h_input).expect("hidden").display, Display::None);
        assert_eq!(
            cs.get(&t_input).expect("text").display,
            Display::InlineBlock
        );
    }

    #[test]
    fn rem_uses_root_html_font_size() {
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let btn = doc.append_element(body, "button", vec![]).expect("btn");
        let css = parse_stylesheet(
            "html { font-size: 62.5%; } body { font-size: 1.4rem; } button { min-height: 4.4rem; font-size: 1.6rem; }",
            393,
        );
        let cs = compute_styles(&doc, &css, 393);
        assert!((cs.get(&html).expect("html").font_size - 10.0).abs() < 0.01);
        assert!((cs.get(&body).expect("body").font_size - 14.0).abs() < 0.01);
        assert!((cs.get(&btn).expect("btn").font_size - 16.0).abs() < 0.01);
        assert_eq!(cs.get(&btn).expect("btn").min_height, Length::Px(44.0));
    }

    #[test]
    fn rule_index_preserves_cascade_source_order_and_dedupes_classes() {
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let div = doc
            .append_element(
                body,
                "div",
                vec![
                    ("id".into(), "hero".into()),
                    ("class".into(), "a b a".into()),
                ],
            )
            .expect("div");
        let css = parse_stylesheet(
            "* { font-size: 11px; } div { font-size: 12px; color: rgb(1,2,3); } .a { color: rgb(4,5,6); } .b { color: rgb(7,8,9); } .a.b:hover { color: rgb(255,0,0); } #hero { background-color: rgb(10,20,30); } [id=\"hero\"] { background-color: rgb(99,99,99); }",
            393,
        );
        let cs = compute_styles(&doc, &css, 393);
        let st = cs.get(&div).expect("div");
        assert_eq!(st.font_size, 12.0);
        // .b comes after .a with equal specificity (0,1,0); :hover ignored.
        assert_eq!(st.color, Color::rgb(7, 8, 9));
        // #hero (1,0,0) beats [id="hero"] (0,1,0) regardless of source order.
        assert_eq!(st.background_color, Color::rgb(10, 20, 30));
    }

    #[test]
    fn lightningcss_initial_space_toggle_and_color_mix() {
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let btn = doc.append_element(body, "button", vec![]).expect("button");
        let css = parse_stylesheet(
            ":root { --lightningcss-light: initial; --lightningcss-dark: ; \
             --bg: var(--lightningcss-light, #0d0d0d) var(--lightningcss-dark, #ffffff); \
             --fg: var(--lightningcss-light, #ffffff) var(--lightningcss-dark, #0d0d0d); \
             --bd: color-mix(in srgb, #000000 10%, transparent); \
             --dead: var(--lightningcss-light); } \
             button { background: var(--bg); color: var(--fg); border-color: var(--bd); outline-color: var(--dead, #ff0000); }",
            393,
        );
        let cs = compute_styles(&doc, &css, 393);
        let st = cs.get(&btn).expect("button");
        assert_eq!(st.background_color, Color::rgb(13, 13, 13));
        assert_eq!(st.color, Color::rgb(255, 255, 255));
        assert_eq!(
            st.border_color[0],
            Some(Color {
                r: 0,
                g: 0,
                b: 0,
                a: 26
            })
        );
        // color-mix with opaque colors and background shorthand rgba()
        assert_eq!(
            parse_color("color-mix(in srgb, #ff0000 50%, #0000ff)"),
            Some(Color::rgb(128, 0, 128))
        );
        assert_eq!(
            parse_color("color-mix(in oklab, #000000, #ffffff)"),
            Some(Color::rgb(128, 128, 128))
        );
        let css_rgba = parse_stylesheet("button { background: rgba(10, 20, 30, 0.5); }", 393);
        let cs_rgba = compute_styles(&doc, &css_rgba, 393);
        assert_eq!(
            cs_rgba.get(&btn).expect("button").background_color,
            Color {
                r: 10,
                g: 20,
                b: 30,
                a: 128
            }
        );
    }

    #[test]
    fn where_preserves_ancestor_combinators_and_parses_aspect_ratio() {
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let scoped = doc
            .append_element(body, "div", vec![("class".into(), "theme".into())])
            .expect("scoped");
        let child_in = doc
            .append_element(scoped, "span", vec![("class".into(), "lbl".into())])
            .expect("in");
        let child_out = doc
            .append_element(body, "span", vec![("class".into(), "lbl".into())])
            .expect("out");
        let css = parse_stylesheet(
            ".lbl { display: block; aspect-ratio: 357/62; } \
             .lbl:where(.theme:where(*) *) { display: none; }",
            393,
        );
        let cs = compute_styles(&doc, &css, 393);
        assert_eq!(cs[&child_in].display, Display::None);
        assert_eq!(cs[&child_out].display, Display::Block);
        let ar = cs[&child_out].aspect_ratio.expect("aspect_ratio");
        assert!((ar - 357.0 / 62.0).abs() < 0.01);
    }
}
