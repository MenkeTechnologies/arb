//! `in.xml`: XML read as XML, not as HTML.
//!
//! The HTML parser folds names to lower case, lets `<Empty/>` swallow what
//! follows it and turns a processing instruction into a comment, so an XPath
//! over an XML document silently selected the wrong nodes. Expectations were
//! captured from `xmllint --xpath` (libxml2 20913; an attribute node is given as
//! its value, as `tests/xpath.rs` explains) and, for `from_xml`, from
//! `yq v4.55.1 -p=xml -o=json -I=0`. Headless: neither tool is needed.

use std::io::Write;
use std::process::{Command, Stdio};

/// Run `out { BODY }` over `input`; (stdout, stderr, exit status).
fn arb(body: &str, input: &str) -> (String, String, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_arb"))
        .args(["-e", &format!("out {{ {body} }}")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn arb");
    let mut stdin = child.stdin.take().unwrap();
    let _ = stdin.write_all(input.as_bytes());
    drop(stdin);
    let out = child.wait_with_output().expect("arb output");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

const XML: &str = r#"<?xml version="1.0"?>
<!-- top -->
<lib xmlns:x="urn:x" xml:lang="en"><?pi data?><Book id="b1"><title lang="en">A</title><p>1</p></Book><Empty/><empty/><Book id="b2"><title>B</title><p>2</p></Book><x:extra a="1" x:b="2">ns &amp; &#65;</x:extra></lib>"#;

const XPATHS: &[(&str, &str)] = &[
    (
        r#"/lib/Book/@id"#,
        r#"b1
b2"#,
    ),
    (r#"count(/lib/*)"#, r#"5"#),
    (r#"//Empty/following-sibling::*[1]"#, r#"<empty/>"#),
    (r#"local-name(//empty/following-sibling::*[1])"#, r#"Book"#),
    (r#"//book"#, r#""#),
    (
        r#"//*[local-name()='extra']/@*"#,
        r#"1
2"#,
    ),
    (r#"namespace-uri(//*[local-name()='extra'])"#, r#"urn:x"#),
    (r#"name(//*[local-name()='extra'])"#, r#"x:extra"#),
    (r#"//processing-instruction()"#, r#"<?pi data?>"#),
    (r#"//comment()"#, r#"<!-- top -->"#),
    (r#"count(//@*)"#, r#"6"#),
    (r#"count(//namespace::*)"#, r#"20"#),
    (
        r#"//title[lang('en')]/text()"#,
        r#"A
B"#,
    ),
    (r#"//Empty"#, r#"<Empty/>"#),
    (r#"/lib/Book[2]/title"#, r#"<title>B</title>"#),
    (r#"string(//*[local-name()='extra'])"#, r#"ns & A"#),
];

/// `(document, what yq decoded)`.
const DECODED: &[(&str, &str)] = &[
    (
        r#"<?xml version="1.0"?><a b="1">t</a>"#,
        r#"{"+p_xml":"version=\"1.0\"","a":{"+content":"t","+@b":"1"}}"#,
    ),
    (r#"<a><!-- in --><b>1</b></a>"#, r#"{"a":{"b":"1"}}"#),
    (r#"<a>x<!-- c -->y</a>"#, r#"{"a":["x","y"]}"#),
    (r#"<a><c/><c>2</c></a>"#, r#"{"a":{"c":[null,"2"]}}"#),
    (r#"<a><![CDATA[<raw>]]></a>"#, r#"{"a":"<raw>"}"#),
    (
        r#"<r xmlns:x="u"><x:a>1</x:a></r>"#,
        r#"{"r":{"+@xmlns:x":"u","x:a":"1"}}"#,
    ),
];

#[test]
fn xpath_over_xml_selects_what_libxml2_selects() {
    for (expr, want) in XPATHS {
        let want = if want.is_empty() {
            String::new()
        } else {
            format!("{want}\n")
        };
        assert_eq!(
            arb(&format!("in.xml; {expr}"), XML),
            (want, String::new(), 0),
            "`{expr}`"
        );
    }
}

#[test]
fn from_xml_decodes_as_yq_does() {
    for (doc, want) in DECODED {
        let line = serde_json::to_string(doc).expect("JSON string");
        assert_eq!(
            arb("in.json; from_xml", &line),
            (format!("{want}\n"), String::new(), 0),
            "{doc}"
        );
    }
}

/// libxml2 and yq both refuse these; the HTML parser guessed.
#[test]
fn malformed_xml_is_refused() {
    for doc in ["<a><b></a>", "<a", "<a x=1/>", "<a>&nope;</a>"] {
        let (out, err, code) = arb("in.xml; //a", doc);
        assert!(out.is_empty() && code != 0, "{doc}: {out:?} {code}");
        assert!(err.contains("xml: line 1"), "{doc}: {err}");
    }
}
