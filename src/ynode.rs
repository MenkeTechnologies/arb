//! The YAML node model — the metadata a YAML node carries that a JSON value has
//! no place for, plus the writer that puts it back on the page.
//!
//! # Why a node model at all
//!
//! `yq`'s defining behaviour is that `yq '.' file.yaml` gives the file back
//! essentially unchanged: comments in every position, anchor names, aliases,
//! merge keys, quoting style and block scalars all survive the round trip. That
//! is not a serializer nicety — it is the reason ~60 of yq's operators exist.
//! `anchor`, `alias`, `tag`, `style`, `head_comment`/`line_comment`/`foot_comment`
//! and their assignment forms all read and write metadata that is attached to a
//! NODE, not to a value. A jq value has nowhere to put any of it.
//!
//! # Why the metadata rides ALONGSIDE the value rather than replacing it
//!
//! Three shapes were weighed:
//!
//! | shape | why not / why |
//! |---|---|
//! | a side table keyed by `Rc` pointer identity | `JqVal::Bool`/`Num`/`Null` are by-value and have no pointer, so `enabled: true # c` could not carry its comment. Fails on the commonest YAML there is. |
//! | a side table keyed by PATH | jq's model flows VALUES, not paths — `map(…)`, `add`, `to_entries` all destroy the correspondence, and the table would silently answer for the wrong node. |
//! | replace `JqVal` with a node type everywhere | rewrites the engine that currently answers jq byte-for-byte. The jq leg is at zero divergences; that is the thing not to put at risk. |
//! | **a `JqVal::Node` box, chosen** | metadata rides beside the value exactly as a number's SOURCE LITERAL already does (`JqVal::Num(f64, Option<Rc<str>>)` — same problem, same answer, already in the tree). The compiler enumerates every site that has to decide what to do with the new variant, and **JSON input never constructs one**, so the jq leg is untouched by construction rather than by inspection. |
//!
//! The last row is the load-bearing one. `crate::jqlang::parse_json` cannot emit
//! a `Node`; only `crate::yaml` can. A JSON program therefore runs over exactly
//! the values it ran over before, through exactly the same arms.
//!
//! # What is deliberately NOT modelled
//!
//! A node's `path`/`key`/`parent` are recorded as they were at READ time. yq
//! carries real parent pointers, so its `parent` survives a value being moved;
//! arb's does not, and a node that has been relocated by `map`/`pick`/`+`
//! reports where it was read from. That is stated rather than hidden — the
//! alternative is a reference cycle through `Rc` for the whole document.

use crate::jqlang::{JqVal, NumLit};
use std::borrow::Cow;
use std::rc::Rc;

/// How a scalar (or collection) was written in the source.
///
/// The names are `yq`'s own — `yq '.x | style'` answers with exactly these
/// strings, and `style = "…"` accepts them. A plain scalar's style is the empty
/// string, which is why `Plain` renders as `""` rather than `"plain"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    /// `key: value` — no quotes, no block indicator.
    #[default]
    Plain,
    /// `key: 'value'`
    Single,
    /// `key: "value"`
    Double,
    /// `key: |` — a literal block scalar, newlines kept.
    Literal,
    /// `key: >` — a folded block scalar, newlines folded to spaces.
    Folded,
    /// `key: {a: 1}` / `key: [1, 2]` — a collection written inline.
    Flow,
    /// A collection written across lines. Distinct from `Plain` only so a
    /// `style = "flow"` assignment on a block collection has something to
    /// switch back to.
    Block,
}

impl Style {
    /// The string `yq`'s `style` operator answers with.
    pub fn name(self) -> &'static str {
        match self {
            Style::Plain | Style::Block => "",
            Style::Single => "single",
            Style::Double => "double",
            Style::Literal => "literal",
            Style::Folded => "folded",
            Style::Flow => "flow",
        }
    }

    /// Parse a `style = "…"` assignment. `yq` accepts the names it prints plus
    /// `tagged`/`""`; an unknown name resets to plain, which is yq's behaviour
    /// rather than an error.
    pub fn parse(s: &str) -> Style {
        match s {
            "single" | "singleQuoted" | "single_quoted" => Style::Single,
            "double" | "doubleQuoted" | "double_quoted" => Style::Double,
            "literal" => Style::Literal,
            "folded" => Style::Folded,
            "flow" => Style::Flow,
            _ => Style::Plain,
        }
    }

    /// Is this a block scalar indicator (`|` / `>`)?
    pub fn is_block_scalar(self) -> bool {
        matches!(self, Style::Literal | Style::Folded)
    }
}

/// Everything a YAML node knows about itself beyond its value.
///
/// Cheap to clone: every owned field is an `Rc`, and a node that carries no
/// metadata at all is [`NodeMeta::is_bare`] and gets dropped on the way out so
/// an untouched document does not pay for boxes it does not need.
#[derive(Debug, Clone)]
pub struct NodeMeta {
    /// The comment block ABOVE the node, `#` and one leading space stripped,
    /// lines joined with `\n`. Empty when there is none.
    pub head: Rc<str>,
    /// The comment after the node on its own line.
    pub line: Rc<str>,
    /// The comment block BELOW the node, at the node's own indent.
    pub foot: Rc<str>,
    /// The anchor NAME (`&x` -> `x`), empty when the node is not anchored.
    pub anchor: Rc<str>,
    /// The alias NAME (`*x` -> `x`), empty when the node is not an alias.
    /// A node with a non-empty `alias` was written as `*x` and is re-emitted
    /// that way, which is what keeps `use: *anc` from expanding on round trip.
    pub alias: Rc<str>,
    /// The node's tag, in yq's spelling: `!!str`, `!!int`, `!!map`, `!mytag`.
    /// Empty means "resolve from the value", which is what `tag` answers with
    /// for an untagged node.
    pub tag: Rc<str>,
    /// How the node was written.
    pub style: Style,
    /// 1-based line in the stream.
    pub line_no: u32,
    /// 1-based column of the node's first character.
    pub col_no: u32,
    /// The path from the document root to this node, as it was at read time.
    pub path: Rc<Vec<JqVal>>,
    /// The KEY node this node is the value of, with its own metadata — `yq`'s
    /// `key` operator answers with a node, so `.a | key | line_comment` reads
    /// the comment on the key rather than on the value.
    pub key: Option<Rc<JqVal>>,
    /// True on the node `key` returned, which is what `is_key` reports.
    pub is_key: bool,
    /// 0-based index of the document this node came from, within the stream.
    pub doc: u32,
    /// The file the document was read from; `-` for standard input, which is
    /// `yq`'s own answer for a piped document.
    pub file: Rc<str>,
    /// 0-based index of that file among the inputs.
    pub file_index: u32,
    /// The scalar's SOURCE text, kept only when rendering the VALUE would not
    /// reproduce it (`0x10` holds 16, `007` holds 7). Empty otherwise.
    pub raw: Rc<str>,
    /// The node was written with NO text at all — the `empty:` in `empty:\nnext: 1`.
    /// Its value is null, and so is a node written `null` or `~`; only this says
    /// which of the three spellings the file used.
    pub blank: bool,
    /// This node is a sequence item whose first key's HEAD comment was written
    /// on the `-` marker line (`- # note`, with the mapping indented below).
    ///
    /// The comment itself lives where `yq` puts it — on the first key, so
    /// `.nested[0].k | key | head_comment` answers it and `to_props` picks it up.
    /// Only its PLACEMENT is recorded here, because that is the one thing the
    /// comment's own node cannot say.
    pub marker: bool,
    /// The document opened with an explicit `---`. `yq` keeps it; a document
    /// that began implicitly must not grow one.
    pub explicit_doc: bool,
    /// A mapping's entries as they were WRITTEN, with `<<` still in place.
    /// Readers see the merged mapping; the writer emits this, so a round trip
    /// does not expand a merge key into the keys it stood for.
    pub written: Option<Entries>,
}

thread_local! {
    /// One shared empty `Rc<str>`, because `Rc<str>::default()` ALLOCATES.
    ///
    /// `NodeMeta` has seven of those fields and a document has one `NodeMeta` per
    /// node, so the derived `Default` was making seven heap allocations for every
    /// node in the file — 1.2M of them on a 20k-record document, all of the same
    /// empty string. Handing out clones of one `Rc` makes each a refcount bump.
    static EMPTY: Rc<str> = Rc::from("");
}

/// The shared empty string every unset `NodeMeta` field points at.
pub fn empty_str() -> Rc<str> {
    EMPTY.with(Rc::clone)
}

impl Default for NodeMeta {
    fn default() -> Self {
        let e = empty_str();
        NodeMeta {
            head: e.clone(),
            line: e.clone(),
            foot: e.clone(),
            anchor: e.clone(),
            alias: e.clone(),
            tag: e.clone(),
            style: Style::Plain,
            line_no: 0,
            col_no: 0,
            path: Rc::new(Vec::new()),
            key: None,
            is_key: false,
            doc: 0,
            file: e.clone(),
            file_index: 0,
            raw: e,
            blank: false,
            marker: false,
            explicit_doc: false,
            written: None,
        }
    }
}

impl NodeMeta {
    /// Is every field still at its default — nothing to record?
    ///
    /// Such metadata is dropped rather than boxed, which is what makes
    /// `. anchor = ""` on a JSON value give the value straight back instead of a
    /// box holding nothing.
    ///
    /// POSITION counts. `line_no`, `path` and `key` are as real as a comment is:
    /// `yq` answers `.a | line` and `.a | key` for a document with no comments in
    /// it at all, and a node that dropped them would answer wrongly rather than
    /// cheaply. So a node the YAML reader produced is always boxed — one `Rc`
    /// per node, which a configuration file affords and a `.` over it does not
    /// notice.
    pub fn is_bare(&self) -> bool {
        self.head.is_empty()
            && self.line.is_empty()
            && self.foot.is_empty()
            && self.anchor.is_empty()
            && self.alias.is_empty()
            && self.tag.is_empty()
            && self.raw.is_empty()
            && self.written.is_none()
            && !self.blank
            && !self.marker
            && !self.explicit_doc
            && self.line_no == 0
            && self.col_no == 0
            && self.path.is_empty()
            && self.key.is_none()
            && !self.is_key
            && self.file.is_empty()
            && matches!(self.style, Style::Plain | Style::Block)
    }
}

/// A mapping's entry list. Named because it appears in both `NodeMeta` and the
/// composer's return, and spelling it out at both sites reads worse than this.
pub type Entries = Rc<Vec<(Rc<str>, JqVal)>>;

/// A value plus the metadata YAML recorded about it.
#[derive(Debug, Clone)]
pub struct YNode {
    pub meta: NodeMeta,
    /// The value itself. Never another `JqVal::Node` — [`crate::jqlang::JqVal::wrap`]
    /// collapses a re-wrap so `bare()` is one hop, not a chain.
    pub val: JqVal,
}

/// What the writer would put on the page for a bare value, with no style and no
/// metadata. Used by the reader to decide whether a scalar's source text needs
/// keeping.
pub fn quote_scalar_value(v: &JqVal) -> String {
    match v.bare() {
        JqVal::Null => "null".to_string(),
        JqVal::Bool(b) => b.to_string(),
        JqVal::Num(n, lit) => match lit {
            NumLit::Text(t) => t.to_string(),
            _ => crate::jqlang::fmt_num(*n),
        },
        JqVal::Str(s) => quote_scalar(s, Style::Plain),
        other => crate::jqlang::render(other),
    }
}

/// The tag a value resolves to when the node carries none, in `yq`'s spelling.
pub fn implicit_tag(v: &JqVal) -> &'static str {
    match v.bare() {
        JqVal::Null => "!!null",
        JqVal::Bool(_) => "!!bool",
        JqVal::Num(n, lit) => {
            let is_int = match lit {
                NumLit::Text(l) => !l.contains(['.', 'e', 'E']),
                _ => n.fract() == 0.0 && n.is_finite(),
            };
            if is_int {
                "!!int"
            } else {
                "!!float"
            }
        }
        JqVal::Str(_) => "!!str",
        JqVal::Arr(_) => "!!seq",
        JqVal::Obj(_) => "!!map",
        JqVal::Node(_) => "!!str",
    }
}

/// The tag `yq` reports for an untagged node as READ from a document: a PLAIN
/// scalar spelled like a YAML 1.1 timestamp resolves to `!!timestamp` (go-yaml
/// resolves it so), where [`implicit_tag`] alone sees only a string. Quoted
/// scalars and computed strings stay `!!str`.
pub fn resolved_tag(v: &JqVal) -> &'static str {
    if let JqVal::Node(n) = v {
        if n.meta.style == Style::Plain {
            if let JqVal::Str(s) = &n.val {
                if is_timestamp(s) {
                    return "!!timestamp";
                }
            }
        }
    }
    implicit_tag(v)
}

/// YAML 1.1 timestamp: `YYYY-M-D`, optionally followed by `T`/`t`/blanks, a
/// `H:M:S[.frac]` time, and an optional blank-separated `Z` or `±H[:MM]` zone.
fn is_timestamp(s: &str) -> bool {
    fn digits(s: &str, min: usize, max: usize) -> Option<&str> {
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        (min..=max).contains(&n).then(|| &s[n..])
    }
    let Some(r) = digits(s, 4, 4) else {
        return false;
    };
    let Some(r) = r.strip_prefix('-').and_then(|r| digits(r, 1, 2)) else {
        return false;
    };
    let Some(r) = r.strip_prefix('-').and_then(|r| digits(r, 1, 2)) else {
        return false;
    };
    if r.is_empty() {
        return true;
    }
    let r = match r.strip_prefix(['T', 't']) {
        Some(r) => r,
        None if r.starts_with([' ', '\t']) => r.trim_start_matches([' ', '\t']),
        None => return false,
    };
    let Some(r) = digits(r, 1, 2) else {
        return false;
    };
    let Some(r) = r.strip_prefix(':').and_then(|r| digits(r, 2, 2)) else {
        return false;
    };
    let Some(mut r) = r.strip_prefix(':').and_then(|r| digits(r, 2, 2)) else {
        return false;
    };
    if let Some(f) = r.strip_prefix('.') {
        r = f.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let r = r.trim_start_matches([' ', '\t']);
    match r.strip_prefix(['Z', '+', '-']) {
        _ if r.is_empty() => true,
        Some(z) if r.starts_with('Z') => z.is_empty(),
        Some(z) => digits(z, 1, 2).is_some_and(|t| {
            t.is_empty()
                || t.strip_prefix(':')
                    .and_then(|m| digits(m, 2, 2))
                    .is_some_and(str::is_empty)
        }),
        None => false,
    }
}

/// `yq`'s `kind`: the four shapes a YAML node can have.
pub fn kind_of(v: &JqVal) -> &'static str {
    if let JqVal::Node(n) = v {
        if !n.meta.alias.is_empty() {
            return "alias";
        }
    }
    match v.bare() {
        JqVal::Arr(_) => "seq",
        JqVal::Obj(_) => "map",
        _ => "scalar",
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// The YAML writer
//
// This is the half that makes the metadata worth carrying: `yq '.' file.yaml`
// gives the file back essentially unchanged, and so must arb's `out.yaml`.
// Every rule below was measured against `yq v4.53.6` and is checked
// byte-for-byte by `yq_roundtrip_probe` in `scripts/jq_parity.sh`.
// ─────────────────────────────────────────────────────────────────────────────

/// Rendering options. `indent` is `yq`'s `-I`.
#[derive(Debug, Clone, Copy)]
pub struct Emit {
    pub indent: usize,
    /// Inside a `[…]`/`{…}` collection, where `,` and the brackets are syntax
    /// and a block scalar cannot be written.
    pub flow: bool,
}

impl Emit {
    pub fn with_indent(indent: usize) -> Self {
        Emit {
            indent,
            flow: false,
        }
    }
}

impl Default for Emit {
    fn default() -> Self {
        Emit::with_indent(2)
    }
}

/// Render a stream of documents. Two or more are separated by `---`, which is
/// what makes a multi-document file round-trip and what `splitDoc` relies on.
pub fn emit_docs(docs: &[JqVal], o: Emit) -> String {
    let mut out = String::new();
    for (i, d) in docs.iter().enumerate() {
        // Every document after the first needs the separator; the FIRST gets one
        // only if the source wrote one, so an implicit document does not grow a
        // `---` it never had.
        if i > 0 || d.meta().is_some_and(|m| m.explicit_doc) {
            out.push_str("---\n");
        }
        // A document that is one string is its text, unquoted (`yq`'s
        // `unwrapScalar`).
        match d.bare() {
            JqVal::Str(s) if !is_alias(d) => {
                out.push_str(s);
                out.push('\n');
            }
            _ => out.push_str(&emit_doc(d, o)),
        }
    }
    out
}

/// Render one document, newline-terminated.
pub fn emit_doc(v: &JqVal, o: Emit) -> String {
    let mut out = String::new();
    let m = v.meta();
    if let Some(m) = m {
        push_comment(&mut out, &m.head, 0);
    }
    match v.bare() {
        JqVal::Obj(_) | JqVal::Arr(_) if is_block(v) => {
            let deco = decorations(v);
            if !deco.is_empty() {
                out.push_str(deco.trim_end());
                out.push('\n');
            }
            push_block(&mut out, v, 0, o);
        }
        JqVal::Str(s) if writes_as_block(v, s) => {
            push_string_block(&mut out, v, s, o.indent, o);
        }
        _ => {
            out.push_str(&inline(v, o));
            if matches!(v.bare(), JqVal::Obj(_) | JqVal::Arr(_)) {
                push_line_comment(&mut out, v);
            }
            out.push('\n');
        }
    }
    if let Some(m) = m {
        push_foot(&mut out, &m.foot, 0);
    }
    // A foot comment at the END of the document has nothing after it, so the
    // blank `push_foot` always writes is trimmed back to the single newline every
    // document ends with. Blank lines a closing `|+` block keeps are its value.
    while out.ends_with("\n\n") && !ends_in_kept_lines(v) {
        out.pop();
    }
    out
}

/// Is the last thing in this node a block scalar whose trailing blank lines are
/// part of its value?
fn ends_in_kept_lines(v: &JqVal) -> bool {
    if v.meta().is_some_and(|m| !m.foot.is_empty()) {
        return false;
    }
    match v.bare() {
        JqVal::Str(s) => writes_as_block(v, s) && (s.ends_with("\n\n") || &**s == "\n"),
        JqVal::Arr(a) if is_block(v) => a.last().is_some_and(ends_in_kept_lines),
        JqVal::Obj(m) if is_block(v) => entries(v, m)
            .last()
            .is_some_and(|(_, last)| ends_in_kept_lines(last)),
        _ => false,
    }
}

fn is_flow(v: &JqVal) -> bool {
    v.meta().is_some_and(|m| m.style == Style::Flow)
}

/// A collection written across lines.
fn is_block(v: &JqVal) -> bool {
    !is_flow(v)
        && !is_alias(v)
        && match v.bare() {
            JqVal::Obj(m) => !m.is_empty(),
            JqVal::Arr(a) => !a.is_empty(),
            _ => false,
        }
}

/// Emit a collection [`is_block`] accepts, at `ind`.
fn push_block(out: &mut String, v: &JqVal, ind: usize, o: Emit) {
    match v.bare() {
        JqVal::Obj(m) => push_block_map(out, &entries(v, m), ind, o),
        JqVal::Arr(a) => push_block_seq(out, a, ind, o),
        _ => {}
    }
}

/// Is this string written as a `|`/`>` block? One the source or the program
/// styled so is; so is any unquoted string holding a line break, which a plain
/// or single-quoted scalar would read back as a space.
fn writes_as_block(v: &JqVal, s: &str) -> bool {
    if is_alias(v) || needs_escapes(s) {
        return false;
    }
    match v.meta().map_or(Style::Plain, |m| m.style) {
        Style::Literal | Style::Folded => true,
        Style::Single | Style::Double => false,
        _ => s.contains('\n'),
    }
}

fn is_alias(v: &JqVal) -> bool {
    v.meta().is_some_and(|m| !m.alias.is_empty())
}

/// Emit a FOOT comment block, which is always followed by a blank line.
///
/// The blank is what made it a foot rather than the next entry's head, so
/// writing one back is what closes the round trip. A foot at the very end of a
/// document has no blank after it in the source; rather than tracking "is this
/// the last thing anywhere" down through every nesting level, `emit_doc` trims
/// the trailing blank once, at the top, where the question is answerable.
fn push_foot(out: &mut String, text: &str, ind: usize) {
    if text.is_empty() {
        return;
    }
    push_comment(out, text, ind);
    out.push('\n');
}

/// Emit a comment block, one `# `-prefixed line per stored line.
fn push_comment(out: &mut String, text: &str, ind: usize) {
    if text.is_empty() {
        return;
    }
    for line in text.split('\n') {
        for _ in 0..ind {
            out.push(' ');
        }
        out.push('#');
        if !line.is_empty() {
            out.push(' ');
            out.push_str(line);
        }
        out.push('\n');
    }
}

/// The prefix a node writes before its own content: `&anchor` and `!tag`, in
/// the order `yq` emits them.
fn decorations(v: &JqVal) -> String {
    let Some(m) = v.meta() else {
        return String::new();
    };
    let mut s = String::new();
    if !m.anchor.is_empty() {
        s.push('&');
        s.push_str(&m.anchor);
        s.push(' ');
    }
    if !m.tag.is_empty() {
        s.push_str(&m.tag);
        s.push(' ');
    }
    s
}

/// The entries the writer walks: the mapping's own, or, when it was WRITTEN with
/// a `<<` merge key, the written list brought up to date with the value. An
/// explicit entry takes the value's current content, an entry that differs from
/// what the merge supplies is written out (an explicit key wins over a merged
/// one), and a deleted entry goes. Deleting an entry the merge supplies cannot be
/// said while `<<` stands, so then the merge is written out in full.
fn entries<'a>(v: &JqVal, map: &'a [(Rc<str>, JqVal)]) -> Cow<'a, [(Rc<str>, JqVal)]> {
    let Some(written) = v.meta().and_then(|m| m.written.as_ref()) else {
        return Cow::Borrowed(map);
    };
    let current = |k: &str| map.iter().find(|(n, _)| &**n == k);
    let mut merged: Vec<(Rc<str>, JqVal)> = Vec::new();
    for (_, src) in written.iter().filter(|(k, _)| &**k == "<<") {
        let sources = match src.bare() {
            JqVal::Arr(a) => a.to_vec(),
            _ => vec![src.clone()],
        };
        for source in &sources {
            if let JqVal::Obj(m) = source.bare() {
                merged.extend(m.iter().cloned());
            }
        }
    }
    if merged.iter().any(|(k, _)| current(k).is_none()) {
        return Cow::Borrowed(map);
    }
    let mut out: Vec<(Rc<str>, JqVal)> = Vec::with_capacity(written.len());
    for (k, old) in written.iter() {
        if &**k == "<<" {
            out.push((k.clone(), old.clone()));
        } else if let Some(entry) = current(k) {
            out.push(entry.clone());
        }
    }
    for (k, val) in map {
        let explicit = written.iter().any(|(w, _)| w == k);
        let supplied = merged
            .iter()
            .find(|(m, _)| m == k)
            .is_some_and(|(_, m)| crate::jqlang::cmp_vals(m, val).is_eq());
        if !explicit && !supplied {
            out.push((k.clone(), val.clone()));
        }
    }
    Cow::Owned(out)
}

/// The key node a value carries, when it is still the value OF that key: a value
/// stored under another name leaves its old key's comments behind.
fn key_node(k: &str, v: &JqVal) -> Option<Rc<JqVal>> {
    v.meta()
        .and_then(|m| m.key.clone())
        .filter(|n| crate::jqlang::render_raw(n) == k)
}

/// Emit a block mapping at `ind`. Each entry is `head comment`, the `key: value`
/// line, then the key's foot comment — and a foot comment that is not the last
/// thing in the mapping is followed by the BLANK line that is what made it a
/// foot rather than the next entry's head.
fn push_block_map(out: &mut String, map: &[(Rc<str>, JqVal)], ind: usize, o: Emit) {
    for (k, v) in map.iter() {
        let key_node = key_node(k, v);
        let km = key_node.as_deref().and_then(JqVal::meta);
        let head: Rc<str> = km.map_or(Rc::from(""), |m| m.head.clone());
        // The reader puts an entry's foot on its KEY node, but `.a |= (foot_comment
        // = "f")` sets it on the VALUE — the node the update operator hands the
        // filter. Both spellings have to reach the page, so either carries it.
        let foot: Rc<str> = match km.map(|m| m.foot.clone()).filter(|f| !f.is_empty()) {
            Some(f) => f,
            None => v.meta().map_or(Rc::from(""), |m| m.foot.clone()),
        };
        push_comment(out, &head, ind);
        pad(out, ind);
        out.push_str(&scalar_key(k, key_node.as_deref(), o));
        out.push(':');
        push_value(out, v, km.map(|m| &*m.line).unwrap_or_default(), ind, o);
        push_foot(out, &foot, ind);
    }
}

/// The head comment on a mapping's FIRST key, which is where a `- # note` on the
/// marker line is filed.
fn first_key_head(item: &JqVal) -> Rc<str> {
    let JqVal::Obj(m) = item.bare() else {
        return Rc::from("");
    };
    m.first()
        .and_then(|(_, v)| v.meta())
        .and_then(|mm| mm.key.as_deref())
        .and_then(JqVal::meta)
        .map_or(Rc::from(""), |km| km.head.clone())
}

/// Drop the leading `#` comment lines from a rendered block, which the marker
/// line has already carried.
fn strip_leading_comment(body: &str) -> &str {
    let mut rest = body;
    while rest.trim_start_matches(' ').starts_with('#') {
        match rest.find('\n') {
            Some(at) => rest = &rest[at + 1..],
            None => return "",
        }
    }
    rest
}

fn push_block_seq(out: &mut String, items: &[JqVal], ind: usize, o: Emit) {
    for item in items {
        if let Some(m) = item.meta() {
            push_comment(out, &m.head, ind);
        }
        pad(out, ind);
        out.push('-');
        // The item's first key carries a head comment that was WRITTEN on the
        // marker line. Placing it back there ends the line, so the mapping starts
        // below at its own indent instead of sharing the `- `.
        let marker = item.meta().is_some_and(|m| m.marker);
        if marker {
            let note = first_key_head(item);
            out.push_str(" # ");
            out.push_str(&note);
            out.push('\n');
        }
        match item.bare() {
            JqVal::Obj(_) | JqVal::Arr(_) if is_block(item) => {
                let mut body = String::new();
                push_block(&mut body, item, ind + o.indent, o);
                let deco = decorations(item);
                if marker {
                    // The head was already written on the marker line above.
                    out.push_str(strip_leading_comment(&body));
                } else if !deco.is_empty() {
                    // `- &a k: 1` would anchor the KEY, so the collection's own
                    // anchor and tag end the marker line.
                    out.push(' ');
                    out.push_str(deco.trim_end());
                    out.push('\n');
                    out.push_str(&body);
                } else {
                    out.push(' ');
                    // The collection's FIRST line shares the `- ` the caller just
                    // wrote, so its indent is dropped; every later line keeps the
                    // indent that lines it up under the first entry.
                    out.push_str(body.trim_start_matches(' '));
                }
            }
            JqVal::Str(s) if writes_as_block(item, s) => {
                out.push(' ');
                push_string_block(out, item, s, ind + o.indent, o);
            }
            _ => {
                out.push(' ');
                out.push_str(&inline(item, o));
                push_line_comment(out, item);
                out.push('\n');
            }
        }
        if let Some(m) = item.meta() {
            push_foot(out, &m.foot, ind);
        }
    }
}

/// Write the value half of `key: …`, choosing between an inline scalar, a block
/// scalar and a nested collection. `key_note` is the comment beside the key, as
/// in `a: # note`.
fn push_value(out: &mut String, v: &JqVal, key_note: &str, ind: usize, o: Emit) {
    let note = |out: &mut String| {
        if !key_note.is_empty() && v.meta().is_none_or(|m| m.line.is_empty()) {
            out.push_str(" # ");
            out.push_str(key_note);
        } else {
            push_line_comment(out, v);
        }
    };
    // A head comment on the VALUE node of a mapping entry, which is what
    // `.a head_comment = "x"` sets. The reader never produces one — it files an
    // entry's head on the KEY — so this is the assignment's shape, and `yq`
    // renders it AFTER the entry's own content: after `a: 1`, and after `c:` (so
    // before the block that follows it). Both are "where the value's rendering
    // begins", and both are measured.
    let head: Rc<str> = v.meta().map_or(Rc::from(""), |m| m.head.clone());
    match v.bare() {
        JqVal::Obj(_) | JqVal::Arr(_) if is_block(v) => {
            let deco = decorations(v);
            if !deco.is_empty() {
                out.push(' ');
                out.push_str(deco.trim_end());
            }
            note(out);
            out.push('\n');
            push_comment(out, &head, ind + o.indent);
            push_block(out, v, ind + o.indent, o);
        }
        JqVal::Str(s) if writes_as_block(v, s) => {
            out.push(' ');
            push_string_block(out, v, s, ind + o.indent, o);
            push_comment(out, &head, ind);
        }
        _ => {
            let text = inline(v, o);
            if !text.is_empty() {
                out.push(' ');
                out.push_str(&text);
            }
            note(out);
            out.push('\n');
            push_comment(out, &head, ind);
        }
    }
}

/// Write a string [`writes_as_block`] accepts, from its `|`/`>` indicator on.
fn push_string_block(out: &mut String, v: &JqVal, s: &str, ind: usize, o: Emit) {
    out.push_str(&decorations(v));
    // A folded block's SOURCE body, where the reader kept one: the value has
    // already lost the line breaks folding replaced. The CHOMPING indicator still
    // comes from the value — it is the value's trailing newlines that `-`/`+`
    // encode, not the body's.
    let folded = v.meta().is_some_and(|m| m.style == Style::Folded);
    let raw = v
        .meta()
        .map(|m| &*m.raw)
        .filter(|r| folded && !r.is_empty());
    // Folding would turn a computed string's line breaks into spaces.
    let style = if folded && (raw.is_some() || !s.trim_end_matches('\n').contains('\n')) {
        Style::Folded
    } else {
        Style::Literal
    };
    // A block scalar's trailing comment belongs on the INDICATOR line, which is
    // the line the reader took it from.
    let note = v.meta().map_or("", |m| &*m.line);
    push_block_scalar(out, s, raw, style, note, ind, o.indent);
}

fn push_line_comment(out: &mut String, v: &JqVal) {
    if let Some(m) = v.meta() {
        if !m.line.is_empty() {
            out.push_str(" # ");
            out.push_str(&m.line);
        }
    }
}

/// `|` / `>` with the body indented, plus the chomping indicator the text needs:
/// `-` when it does not end in a newline, `+` when it ends in more than one or
/// holds nothing else. A body opening with a space also needs its indent stated.
fn push_block_scalar(
    out: &mut String,
    s: &str,
    raw: Option<&str>,
    style: Style,
    note: &str,
    ind: usize,
    step: usize,
) {
    out.push(if style == Style::Literal { '|' } else { '>' });
    let text = s.trim_end_matches('\n');
    let trailing = s.len() - text.len();
    if text.trim_start_matches('\n').starts_with(' ') {
        out.push_str(&step.to_string());
    }
    match trailing {
        0 => out.push('-'),
        1 if !text.is_empty() => {}
        _ => out.push('+'),
    }
    if !note.is_empty() {
        out.push_str(" # ");
        out.push_str(note);
    }
    out.push('\n');
    let body = if trailing > 1 {
        &s[..s.len() - (trailing - 1)]
    } else {
        s
    };
    // A kept SOURCE body is written line for line. Its continuation lines still
    // carry the indent they were read at, so that is stripped and the target
    // indent applied — otherwise re-emitting at the same depth doubles it.
    let body = raw.unwrap_or(body);
    let lines: Vec<&str> = body.trim_end_matches('\n').split('\n').collect();
    let strip = match raw {
        Some(_) => lines
            .iter()
            .skip(1)
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.len() - l.trim_start_matches(' ').len())
            .min()
            .unwrap_or(0),
        None => 0,
    };
    for (i, line) in lines.iter().enumerate() {
        if line.is_empty() || (raw.is_some() && line.trim().is_empty()) {
            out.push('\n');
            continue;
        }
        pad(out, ind);
        out.push_str(if i == 0 {
            line
        } else {
            &line[strip.min(line.len())..]
        });
        out.push('\n');
    }
    for _ in 1..trailing {
        out.push('\n');
    }
}

fn pad(out: &mut String, n: usize) {
    for _ in 0..n {
        out.push(' ');
    }
}

/// A mapping KEY, quoted only when it has to be.
fn scalar_key(k: &str, node: Option<&JqVal>, o: Emit) -> String {
    let style = node.and_then(JqVal::meta).map_or(Style::Plain, |m| m.style);
    let deco = node.map(decorations).unwrap_or_default();
    // A KEY is quoted only when the SYNTAX needs it. The type rule that applies
    // to a value does not apply here: `false: false` keeps its key bare, because
    // a mapping key is read as a key whatever it looks like, and quoting it would
    // not round-trip.
    let body = match style {
        Style::Plain | Style::Block
            if !k.is_empty()
                && !needs_single_quote(k)
                && !needs_escapes(k)
                && !(o.flow && has_flow_syntax(k)) =>
        {
            k.to_string()
        }
        _ => quote_in(k, style, o),
    };
    format!("{deco}{body}")
}

/// Render a node on ONE line: a scalar, an alias, or a flow collection.
fn inline(v: &JqVal, o: Emit) -> String {
    let inner = Emit { flow: true, ..o };
    if let Some(m) = v.meta() {
        if !m.alias.is_empty() {
            return format!("*{}", m.alias);
        }
    }
    let deco = decorations(v);
    let style = v.meta().map_or(Style::Plain, |m| m.style);
    // A scalar whose source text the reader kept (`0x10`, `007`) is written back
    // as it was written. A folded block's body is not that: inside a flow
    // collection the value is written instead.
    let raw = v
        .meta()
        .map(|m| &m.raw)
        .filter(|r| !r.is_empty() && !style.is_block_scalar());
    let quoted = matches!(style, Style::Single | Style::Double);
    // A styled scalar is quoted whatever its type, as `.. style = "double"` asks.
    let scalar = |text: &str| match quoted {
        true => quote_scalar(text, style),
        false => text.to_string(),
    };
    if let Some(raw) = raw.filter(|r| !(o.flow && has_flow_syntax(r))) {
        return format!("{deco}{}", scalar(raw));
    }
    let body = match v.bare() {
        // `key:` with nothing after it round-trips as nothing; a node written
        // `null` or `~` keeps the spelling it was written with (`raw` above).
        JqVal::Null if v.meta().is_some_and(|m| m.blank) && deco.is_empty() => return scalar(""),
        JqVal::Null => scalar("null"),
        JqVal::Bool(b) => scalar(if *b { "true" } else { "false" }),
        JqVal::Num(n, lit) => match lit {
            NumLit::Text(t) => scalar(t),
            _ => scalar(&crate::jqlang::fmt_num(*n)),
        },
        // `!!str 123` needs no quotes — the tag is what makes it a string, and
        // quoting it as well is not what the file said.
        JqVal::Str(s)
            if v.meta().is_some_and(|m| !m.tag.is_empty())
                && style == Style::Plain
                && !s.is_empty()
                && !needs_single_quote(s)
                && !needs_escapes(s)
                && !(o.flow && has_flow_syntax(s)) =>
        {
            s.to_string()
        }
        JqVal::Str(s) => quote_in(s, style, o),
        JqVal::Arr(a) => {
            let parts: Vec<String> = a.iter().map(|e| inline(e, inner)).collect();
            format!("[{}]", parts.join(", "))
        }
        JqVal::Obj(m) => {
            if m.is_empty() {
                "{}".to_string()
            } else {
                let parts: Vec<String> = entries(v, m)
                    .iter()
                    .map(|(k, val)| {
                        let key = scalar_key(k, key_node(k, val).as_deref(), inner);
                        format!("{key}: {}", inline(val, inner))
                    })
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
        }
        JqVal::Node(_) => unreachable!("bare() never returns a Node"),
    };
    format!("{deco}{body}")
}

/// Quote a string exactly as far as YAML requires, in `yq`'s own two-tier rule
/// (both halves measured, `yq -n '["null","a: b"]'`):
///
/// * a text that would RE-READ as another type (`null`, `1.5`, `true`) takes
///   DOUBLE quotes, because the quoting is about the type, and
/// * a text that would break the SYNTAX (`a: b`, `#x`, `*x`, a leading `- `)
///   takes SINGLE quotes, because the quoting is about the characters.
///
/// Everything else is written plain, which is why `yes`, `no` and `a b` come
/// back unquoted where a naive "quote if in doubt" writer would not round-trip.
pub fn quote_scalar(s: &str, style: Style) -> String {
    // Only double quotes can hold a line break on one line, or a control
    // character at all.
    if s.contains('\n') || needs_escapes(s) {
        return double_quote(s);
    }
    match style {
        Style::Single => format!("'{}'", s.replace('\'', "''")),
        Style::Double => double_quote(s),
        _ => {
            if s.is_empty() || reparses_as_non_string(s) {
                return double_quote(s);
            }
            if needs_single_quote(s) {
                return format!("'{}'", s.replace('\'', "''"));
            }
            s.to_string()
        }
    }
}

/// [`quote_scalar`] where the text will stand: inside a flow collection the
/// flow's own punctuation needs quoting too.
fn quote_in(s: &str, style: Style, o: Emit) -> String {
    let bare = !matches!(style, Style::Single | Style::Double);
    let style = if o.flow && bare && has_flow_syntax(s) && !reparses_as_non_string(s) {
        Style::Single
    } else {
        style
    };
    quote_scalar(s, style)
}

fn has_flow_syntax(s: &str) -> bool {
    s.contains([',', '[', ']', '{', '}', '?'])
}

/// A tab or a character YAML cannot print: written as an escape, which only
/// double quotes have. A tab or carriage return aside, a block scalar could not
/// carry these either.
fn needs_escapes(s: &str) -> bool {
    let breaks = s.contains('\n');
    s.chars().any(|c| match c {
        '\n' => false,
        '\t' => !breaks,
        '\u{feff}' | '\u{2028}' | '\u{2029}' => true,
        c => c.is_control(),
    })
}

/// Would writing this text plain change what it reads back as, or break the
/// syntax around it? The two quoting tests as one question, for the reader's
/// fast path.
pub fn needs_quoting(s: &str) -> bool {
    s.is_empty() || reparses_as_non_string(s) || needs_single_quote(s) || needs_escapes(s)
}

/// Would this text, written plain, come back as something other than a string?
/// The reader's own resolver decides, plus the spellings `yq` resolves and arb
/// reads as text: a timestamp, a `0b` integer and the merge key.
fn reparses_as_non_string(s: &str) -> bool {
    if !s.starts_with(|c: char| c.is_ascii_digit() || "+-.~nNtTfF<".contains(c)) {
        return false;
    }
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    s == "<<"
        || is_timestamp(s)
        || digits
            .strip_prefix("0b")
            .is_some_and(|b| !b.is_empty() && b.bytes().all(|c| matches!(c, b'0' | b'1' | b'_')))
        || !matches!(crate::yaml::plain(s), JqVal::Str(_))
}

/// Would this text, written plain, break the surrounding syntax?
fn needs_single_quote(s: &str) -> bool {
    let first = s.chars().next().unwrap_or(' ');
    if matches!(
        first,
        '#' | '&'
            | '*'
            | '!'
            | '|'
            | '>'
            | '%'
            | '@'
            | '`'
            | '{'
            | '}'
            | '['
            | ']'
            | ','
            | '\''
            | '"'
            | ' '
    ) {
        return true;
    }
    if (first == '-' || first == '?' || first == ':') && s.len() > 1 && s.as_bytes()[1] == b' ' {
        return true;
    }
    if s == "-" || s == "?" || s == ":" {
        return true;
    }
    if s.ends_with(' ') || s.starts_with("---") || s.starts_with("...") {
        return true;
    }
    // A `: ` or a ` #` inside the text would be read as a mapping separator or a
    // comment where the value is written.
    s.contains(": ") || s.contains(" #") || s.ends_with(':')
}

fn double_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{feff}' | '\u{2028}' | '\u{2029}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
