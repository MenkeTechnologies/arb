//! The XML reader behind `in.xml`.
//!
//! `in.xml` used to share `in.html`'s parser. html5ever implements the HTML
//! tree-construction algorithm, which is a different language: it wraps the
//! document in `html`/`body` (so `/lib/book` selected nothing), ignores the `/`
//! of an empty-element tag (so `<a/><b/>` nested `b` inside `a`), folds case,
//! turns a processing instruction into a comment, and moves or drops elements
//! whose names HTML reserves (`<title>`, `<table>`, `<image>`). Every one of
//! those was a wrong answer with exit 0.
//!
//! This is XML 1.0 with Namespaces, producing the same `scraper` tree the HTML
//! reader does so the XPath engine and the CSS verbs run over either. A document
//! that is not well-formed is refused, in libxml2's wording.
//!
//! One deliberate relaxation: several top-level elements, and text between them,
//! are accepted. arb's stream is made of fragments — the output of `find item`
//! is one element per line — and `/` is then the node holding all of them.

use std::collections::HashMap;

use ego_tree::{NodeId, NodeRef};
use html5ever::{Attribute, LocalName, Namespace, Prefix, QualName};
use scraper::node::{Comment, Doctype, Element, ProcessingInstruction, Text};
use scraper::{Html, Node};

pub const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";
/// libxml2's `xmlParserMaxDepth`, for elements and for nested entities.
const MAX_DEPTH: usize = 256;
const MAX_ENTITY_DEPTH: usize = 40;
/// libxml2's `XML_PARSER_ALLOWED_EXPANSION`: entity text beyond this is an
/// amplification attack, not a document.
const MAX_EXPANSION: usize = 1_000_000;

/// Parse an XML document (or a run of fragments) into a tree.
///
/// The XML declaration and the DOCTYPE are kept, as a processing instruction
/// named `xml` and a doctype node holding the source text. XPath's data model
/// has neither ([`is_prolog`]); yq's reader reports both.
pub fn parse(src: &str) -> Result<Html, String> {
    parse_with(src, false)
}

/// [`parse`], leaving an undefined entity as written when `any_entity` is set.
pub fn parse_with(src: &str, any_entity: bool) -> Result<Html, String> {
    let mut b = Builder {
        html: Html::new_document(),
        entities: HashMap::new(),
        external_dtd: any_entity,
        expanded: 0,
        entity_depth: 0,
    };
    let root = b.html.tree.root().id();
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    Reader { src, pos: 0 }.content(&mut b, root, &Scope::root(), 0, None)?;
    Ok(b.html)
}

/// The name as written: `prefix:local`, or `local`.
pub fn qname(n: &QualName) -> String {
    match &n.prefix {
        Some(p) => format!("{p}:{}", n.local),
        None => n.local.to_string(),
    }
}

/// Is this node part of the prolog XPath's data model leaves out (§5.1, §5.5)?
pub fn is_prolog(n: &Node) -> bool {
    match n {
        Node::Doctype(_) => true,
        Node::ProcessingInstruction(p) => &*p.target == "xml",
        _ => false,
    }
}

/// Is this attribute a namespace declaration? XPath 1.0 §5.3: those are not
/// attribute nodes.
pub fn is_ns_decl(n: &QualName) -> bool {
    &*n.ns == XMLNS_NS
}

/// The namespaces in scope on an element, as `(prefix, uri)` — XPath 1.0 §5.4.
pub fn in_scope(node: NodeRef<'_, Node>) -> Vec<(String, String)> {
    let mut out = vec![("xml".to_string(), XML_NS.to_string())];
    for n in std::iter::once(node).chain(node.ancestors()) {
        let Some(e) = n.value().as_element() else {
            continue;
        };
        for (k, v) in e.attrs.iter().filter(|(k, _)| is_ns_decl(k)) {
            let prefix = match k.prefix {
                Some(_) => k.local.to_string(),
                None => String::new(),
            };
            if !out.iter().any(|(p, _)| *p == prefix) {
                out.push((prefix, v.to_string()));
            }
        }
    }
    out.retain(|(_, uri)| !uri.is_empty());
    out
}

/// Serialize a node the way libxml2's `xmlNodeDump` does: an element with no
/// children is `<a/>`, and only what XML requires is escaped.
pub fn serialize(node: NodeRef<'_, Node>, out: &mut String) {
    match node.value() {
        Node::Text(t) => escape(&t.text, false, out),
        Node::Comment(c) => out.push_str(&format!("<!--{}-->", c.comment)),
        Node::Doctype(d) => out.push_str(&format!("<!{}>", d.name)),
        Node::ProcessingInstruction(p) if p.data.is_empty() => {
            out.push_str(&format!("<?{}?>", p.target))
        }
        Node::ProcessingInstruction(p) => out.push_str(&format!("<?{} {}?>", p.target, p.data)),
        Node::Element(e) => {
            let name = qname(&e.name);
            out.push('<');
            out.push_str(&name);
            for (k, v) in &e.attrs {
                out.push_str(&format!(" {}=\"", qname(k)));
                escape(v, true, out);
                out.push('"');
            }
            if !node.has_children() {
                out.push_str("/>");
                return;
            }
            out.push('>');
            node.children().for_each(|c| serialize(c, out));
            out.push_str(&format!("</{name}>"));
        }
        // The document: one top-level node per line.
        _ => {
            for (i, c) in node.children().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                serialize(c, out);
            }
        }
    }
}

fn escape(s: &str, attr: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            '"' if attr => out.push_str("&quot;"),
            '\n' if attr => out.push_str("&#10;"),
            '\t' if attr => out.push_str("&#9;"),
            _ => out.push(c),
        }
    }
}

/// The tree under construction plus what the DTD declared.
struct Builder {
    html: Html,
    entities: HashMap<String, String>,
    /// A DTD this reader does not fetch may declare anything, so an unknown
    /// entity is then left as written instead of refused.
    external_dtd: bool,
    expanded: usize,
    /// How many entity expansions are open.
    entity_depth: usize,
}

impl Builder {
    fn append(&mut self, parent: NodeId, node: Node) -> NodeId {
        let mut p = self.html.tree.get_mut(parent).expect("parent is open");
        p.append(node).id()
    }

    /// Append character data, joining it to a text node already at the end:
    /// XPath 1.0 §5.7 puts as much text as possible in one node, so an entity or
    /// a CDATA section does not split it.
    fn text(&mut self, parent: NodeId, s: &str) {
        // White space between top-level nodes is markup layout, not a node.
        let at_root = parent == self.html.tree.root().id();
        if s.is_empty() || (at_root && s.trim().is_empty()) {
            return;
        }
        let mut p = self.html.tree.get_mut(parent).expect("parent is open");
        if let Some(mut last) = p.last_child() {
            if let Node::Text(t) = last.value() {
                t.text.push_slice(s);
                return;
            }
        }
        p.append(Node::Text(Text { text: s.into() }));
    }
}

/// Prefix bindings, innermost last.
#[derive(Clone)]
struct Scope(Vec<(String, String)>);

impl Scope {
    fn root() -> Scope {
        Scope(vec![("xml".into(), XML_NS.into())])
    }

    fn uri(&self, prefix: &str) -> &str {
        let hit = self.0.iter().rev().find(|(p, _)| p == prefix);
        hit.map_or("", |(_, u)| u)
    }

    /// An undeclared prefix keeps its spelling with no URI: a fragment cut out
    /// of a document by an earlier step no longer carries its declarations.
    fn name(&self, raw: &str, attr: bool) -> QualName {
        match raw.split_once(':') {
            Some((p, l)) => QualName::new(
                Some(Prefix::from(p)),
                Namespace::from(if p == "xmlns" { XMLNS_NS } else { self.uri(p) }),
                LocalName::from(l),
            ),
            None => {
                let ns = match (attr, raw) {
                    (true, "xmlns") => XMLNS_NS,
                    (true, _) => "",
                    (false, _) => self.uri(""),
                };
                QualName::new(None, Namespace::from(ns), LocalName::from(raw))
            }
        }
    }
}

struct Reader<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn line_at(&self, pos: usize) -> usize {
        1 + self.src[..pos].matches('\n').count()
    }

    fn err<T>(&self, msg: impl std::fmt::Display) -> Result<T, String> {
        Err(format!("xml: line {}: {msg}", self.line_at(self.pos)))
    }

    fn eat(&mut self, s: &str) -> bool {
        let hit = self.rest().starts_with(s);
        if hit {
            self.pos += s.len();
        }
        hit
    }

    fn skip_ws(&mut self) -> bool {
        let trimmed = self.rest().trim_start_matches([' ', '\t', '\r', '\n']);
        let at = self.src.len() - trimmed.len();
        let moved = at > self.pos;
        self.pos = at;
        moved
    }

    /// Everything up to `end`, which is consumed.
    fn until(&mut self, end: &str, unterminated: &str) -> Result<&'a str, String> {
        match self.rest().find(end) {
            Some(n) => {
                let s = &self.rest()[..n];
                self.pos += n + end.len();
                Ok(s)
            }
            None => self.err(unterminated),
        }
    }

    fn name(&mut self) -> Option<&'a str> {
        let rest = self.rest();
        let start = |c: char| c.is_alphabetic() || matches!(c, '_' | ':');
        if !rest.starts_with(start) {
            return None;
        }
        let more = |c: char| {
            start(c) || c.is_numeric() || matches!(c, '-' | '.' | '\u{b7}' | '\u{300}'..='\u{36f}')
        };
        let n = rest.find(|c| !more(c)).unwrap_or(rest.len());
        self.pos += n;
        Some(&rest[..n])
    }

    fn quoted(&mut self, what: &str) -> Result<&'a str, String> {
        for q in ["\"", "'"] {
            if self.eat(q) {
                return self.until(q, &format!("{what}: {} expected", q));
            }
        }
        self.err(format!("{what}: \" or ' expected"))
    }

    /// The children of `parent`, up to the end of input or the close tag of
    /// `open` (its name and the line it opened on).
    fn content(
        &mut self,
        b: &mut Builder,
        parent: NodeId,
        scope: &Scope,
        depth: usize,
        open: Option<(&str, usize)>,
    ) -> Result<(), String> {
        loop {
            let rest = self.rest();
            let text = &rest[..rest.find(['<', '&']).unwrap_or(rest.len())];
            self.pos += text.len();
            b.text(parent, &text.replace("\r\n", "\n"));
            match (self.rest(), open) {
                ("", None) => return Ok(()),
                ("", Some((name, line))) => {
                    return self.err(format!("Premature end of data in tag {name} line {line}"))
                }
                (r, _) if r.starts_with("</") => return self.close_tag(open),
                (r, _) if r.starts_with('&') => {
                    self.reference_in_content(b, parent, scope, depth)?
                }
                _ => self.markup(b, parent, scope, depth)?,
            }
        }
    }

    fn close_tag(&mut self, open: Option<(&str, usize)>) -> Result<(), String> {
        let at = self.pos;
        self.pos += 2;
        let got = self.name().unwrap_or_default();
        match open {
            None => {
                self.pos = at;
                self.err("StartTag: invalid element name")
            }
            Some((want, line)) if want != got => self.err(format!(
                "Opening and ending tag mismatch: {want} line {line} and {got}"
            )),
            Some(_) => {
                self.skip_ws();
                if self.eat(">") {
                    return Ok(());
                }
                self.err("expected '>'")
            }
        }
    }

    /// One `<…` construct that is not a close tag.
    fn markup(
        &mut self,
        b: &mut Builder,
        parent: NodeId,
        scope: &Scope,
        depth: usize,
    ) -> Result<(), String> {
        if self.eat("<!--") {
            let c = self.until("-->", "Comment not terminated")?;
            b.append(parent, Node::Comment(Comment { comment: c.into() }));
        } else if self.eat("<![CDATA[") {
            let s = self.until("]]>", "CData section not finished")?;
            b.text(parent, &s.replace("\r\n", "\n"));
        } else if self.eat("<!DOCTYPE") {
            let from = self.pos - "DOCTYPE".len();
            self.doctype(b)?;
            let doctype = Doctype {
                name: self.src[from..self.pos - 1].into(),
                public_id: "".into(),
                system_id: "".into(),
            };
            b.append(parent, Node::Doctype(doctype));
        } else if self.eat("<?") {
            let Some(target) = self.name() else {
                return self.err("xmlParsePI : no target name");
            };
            self.skip_ws();
            let data = self.until("?>", &format!("ParsePI: PI {target} never end ..."))?;
            let pi = ProcessingInstruction {
                target: target.into(),
                data: data.into(),
            };
            b.append(parent, Node::ProcessingInstruction(pi));
        } else {
            self.element(b, parent, scope, depth)?;
        }
        Ok(())
    }

    fn element(
        &mut self,
        b: &mut Builder,
        parent: NodeId,
        scope: &Scope,
        depth: usize,
    ) -> Result<(), String> {
        let line = self.line_at(self.pos);
        self.pos += 1;
        let Some(name) = self.name() else {
            return self.err("StartTag: invalid element name");
        };
        if depth == MAX_DEPTH {
            return self.err(format!(
                "Excessive depth in document: {MAX_DEPTH} use XML_PARSE_HUGE option"
            ));
        }
        let mut raw: Vec<(&str, String)> = Vec::new();
        let empty = loop {
            let spaced = self.skip_ws();
            if self.eat("/>") {
                break true;
            }
            if self.eat(">") {
                break false;
            }
            let Some(key) = self.name() else {
                return self.err(format!("Couldn't find end of Start Tag {name} line {line}"));
            };
            if !spaced {
                return self.err("attributes construct error");
            }
            self.skip_ws();
            if !self.eat("=") {
                return self.err(format!("Specification mandates value for attribute {key}"));
            }
            self.skip_ws();
            let value = self.quoted("AttValue")?;
            if value.contains('<') {
                return self.err("Unescaped '<' not allowed in attributes values");
            }
            if raw.iter().any(|(k, _)| *k == key) {
                return self.err(format!("Attribute {key} redefined"));
            }
            raw.push((key, self.attr_value(b, value)?));
        };
        let mut scope = std::borrow::Cow::Borrowed(scope);
        for (k, v) in &raw {
            let prefix = match k.split_once(':') {
                Some(("xmlns", p)) => p,
                None if *k == "xmlns" => "",
                _ => continue,
            };
            scope.to_mut().0.push((prefix.to_string(), v.clone()));
        }
        let attrs = raw.into_iter().map(|(k, v)| Attribute {
            name: scope.name(k, true),
            value: v.as_str().into(),
        });
        let node = Element::new(scope.name(name, false), attrs.collect());
        let id = b.append(parent, Node::Element(node));
        if empty {
            return Ok(());
        }
        self.content(b, id, &scope, depth + 1, Some((name, line)))
    }

    /// `<!DOCTYPE … [ … ]>`: only internal general entities matter to a reader
    /// that does not validate.
    fn doctype(&mut self, b: &mut Builder) -> Result<(), String> {
        const UNFINISHED: &str = "DOCTYPE improperly terminated";
        loop {
            self.skip_ws();
            if self.eat(">") {
                return Ok(());
            } else if self.eat("<!--") {
                self.until("-->", "Comment not terminated")?;
            } else if self.eat("<?") {
                self.until("?>", UNFINISHED)?;
            } else if self.eat("<!ENTITY") {
                self.entity_decl(b)?;
            } else if self.rest().starts_with(['"', '\'']) {
                self.quoted(UNFINISHED)?;
            } else if self.eat("SYSTEM") || self.eat("PUBLIC") {
                b.external_dtd = true;
            } else {
                // A name, `[`, `]`, `<!ELEMENT`, a content model: skip a char.
                match self.rest().chars().next() {
                    Some(c) => self.pos += c.len_utf8(),
                    None => return self.err(UNFINISHED),
                }
            }
        }
    }

    fn entity_decl(&mut self, b: &mut Builder) -> Result<(), String> {
        self.skip_ws();
        let parameter = self.eat("%");
        self.skip_ws();
        let Some(name) = self.name() else {
            return self.err("xmlParseEntityDecl: no name");
        };
        self.skip_ws();
        if self.rest().starts_with(['"', '\'']) {
            let value = self.quoted("EntityValue")?;
            if !parameter {
                // §4.5: the first declaration binds; character references are
                // expanded now and entity references when the entity is used.
                let value = self.char_refs(value)?;
                b.entities.entry(name.to_string()).or_insert(value);
            }
        } else if !parameter {
            b.external_dtd = true;
        }
        self.until(">", "xmlParseEntityDecl: entity not terminated")?;
        Ok(())
    }

    fn char_refs(&self, s: &str) -> Result<String, String> {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find("&#") {
            out.push_str(&rest[..i]);
            let (c, n) = self.char_ref(&rest[i..])?;
            out.push(c);
            rest = &rest[i + n..];
        }
        out.push_str(rest);
        Ok(out)
    }

    /// `&#10;` / `&#x1F600;` at the start of `s`: the character and its length.
    fn char_ref(&self, s: &str) -> Result<(char, usize), String> {
        let body = s[2..].split_once(';').map(|(b, _)| b);
        let code = body.and_then(|b| match b.strip_prefix('x') {
            Some(h) => u32::from_str_radix(h, 16).ok(),
            None => b.parse().ok(),
        });
        let legal = |c: &char| *c >= ' ' || matches!(c, '\t' | '\n' | '\r');
        match (body, code.and_then(char::from_u32).filter(legal)) {
            (Some(b), Some(c)) => Ok((c, b.len() + 3)),
            _ => self.err("xmlParseCharRef: invalid xmlChar value"),
        }
    }

    /// `&name;` at the start of `s`: the name.
    fn entity_name<'s>(&self, s: &'s str) -> Result<&'s str, String> {
        let mut r = Reader { src: s, pos: 1 };
        match r.name() {
            Some(n) if r.eat(";") => Ok(n),
            Some(_) => self.err("EntityRef: expecting ';'"),
            None => self.err("xmlParseEntityRef: no name"),
        }
    }

    /// A declared entity's replacement text, opening one expansion; the caller
    /// closes it by decrementing `entity_depth`.
    fn open_entity(&self, b: &mut Builder, name: &str) -> Result<String, String> {
        let Some(v) = b.entities.get(name) else {
            return self.err(format!("Entity '{name}' not defined"));
        };
        b.expanded += v.len();
        b.entity_depth += 1;
        if b.entity_depth > MAX_ENTITY_DEPTH {
            return self.err("Detected an entity reference loop");
        }
        if b.expanded > MAX_EXPANSION {
            return self.err("Maximum entity amplification factor exceeded");
        }
        Ok(v.clone())
    }

    fn reference_in_content(
        &mut self,
        b: &mut Builder,
        parent: NodeId,
        scope: &Scope,
        depth: usize,
    ) -> Result<(), String> {
        let rest = self.rest();
        if rest.starts_with("&#") {
            let (c, n) = self.char_ref(rest)?;
            b.text(parent, c.encode_utf8(&mut [0; 4]));
            self.pos += n;
            return Ok(());
        }
        let name = self.entity_name(rest)?;
        let whole = &rest[..name.len() + 2];
        match predefined(name) {
            Some(c) => b.text(parent, c),
            None if b.external_dtd && !b.entities.contains_key(name) => b.text(parent, whole),
            None => {
                // An entity's text is content in its own right (§4.3.2).
                let v = self.open_entity(b, name)?;
                Reader { src: &v, pos: 0 }.content(b, parent, scope, depth, None)?;
                b.entity_depth -= 1;
            }
        }
        self.pos += whole.len();
        Ok(())
    }

    /// §3.3.3 attribute-value normalization: references expanded, literal white
    /// space turned into spaces.
    fn attr_value(&self, b: &mut Builder, s: &str) -> Result<String, String> {
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(c) = rest.chars().next() {
            let mut used = c.len_utf8();
            match c {
                '&' if rest.starts_with("&#") => {
                    let (c, n) = self.char_ref(rest)?;
                    out.push(c);
                    used = n;
                }
                '&' => {
                    let name = self.entity_name(rest)?;
                    used = name.len() + 2;
                    match predefined(name) {
                        Some(c) => out.push_str(c),
                        None if b.external_dtd && !b.entities.contains_key(name) => {
                            out.push_str(&rest[..used])
                        }
                        None => {
                            let v = self.open_entity(b, name)?;
                            out.push_str(&self.attr_value(b, &v)?);
                            b.entity_depth -= 1;
                        }
                    }
                }
                '\r' if rest.starts_with("\r\n") => {}
                '\t' | '\n' | '\r' => out.push(' '),
                c => out.push(c),
            }
            rest = &rest[used..];
        }
        Ok(out)
    }
}

fn predefined(name: &str) -> Option<&'static str> {
    Some(match name {
        "lt" => "<",
        "gt" => ">",
        "amp" => "&",
        "quot" => "\"",
        "apos" => "'",
        _ => return None,
    })
}
