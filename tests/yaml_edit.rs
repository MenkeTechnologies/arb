//! Editing a YAML document and writing it back with `out.yaml`.
//!
//! An edit must reach the page and must leave everything it did not touch alone:
//! merge keys, anchors, comments and quoting. Every expectation was captured
//! from `yq v4.55.1 --yaml-fix-merge-anchor-to-spec`; headless, no yq needed.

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

const MERGE: &str = r#"base: &b
  x: 1
  y: 2
d:
  <<: *b
  y: 3
  z: 4
"#;

const NOTES: &str = r#"# h
a: 1 # one
# kb
b: "two" # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#;

/// `(document, expression, what yq wrote)`.
const EDITS: &[(&str, &str, &str)] = &[
    (
        MERGE,
        r#"."#,
        r#"base: &b
  x: 1
  y: 2
d:
  <<: *b
  y: 3
  z: 4
"#,
    ),
    (
        MERGE,
        r#".d.y = 9"#,
        r#"base: &b
  x: 1
  y: 2
d:
  <<: *b
  y: 9
  z: 4
"#,
    ),
    (
        MERGE,
        r#".d.w = 1"#,
        r#"base: &b
  x: 1
  y: 2
d:
  <<: *b
  y: 3
  z: 4
  w: 1
"#,
    ),
    (
        MERGE,
        r#"del(.d.z)"#,
        r#"base: &b
  x: 1
  y: 2
d:
  <<: *b
  y: 3
"#,
    ),
    (
        MERGE,
        r#".d.z |= . + 1"#,
        r#"base: &b
  x: 1
  y: 2
d:
  <<: *b
  y: 3
  z: 5
"#,
    ),
    (
        MERGE,
        r#".d.new.k = 1"#,
        r#"base: &b
  x: 1
  y: 2
d:
  <<: *b
  y: 3
  z: 4
  new:
    k: 1
"#,
    ),
    (
        MERGE,
        r#".d * {"x": 7}"#,
        r#"<<: *b
y: 3
z: 4
x: 7
"#,
    ),
    (
        MERGE,
        r#"explode(.)"#,
        r#"base:
  x: 1
  y: 2
d:
  x: 1
  y: 3
  z: 4
"#,
    ),
    (
        MERGE,
        r#".d"#,
        r#"<<: *b
y: 3
z: 4
"#,
    ),
    (
        MERGE,
        r#".base"#,
        r#"&b
x: 1
y: 2
"#,
    ),
    (
        NOTES,
        r#"."#,
        r#"# h
a: 1 # one
# kb
b: "two" # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#".a = 2"#,
        r#"# h
a: 2 # one
# kb
b: "two" # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#".a |= . + 1"#,
        r#"# h
a: 2 # one
# kb
b: "two" # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#".b = "three""#,
        r#"# h
a: 1 # one
# kb
b: "three" # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#".b = 3"#,
        r#"# h
a: 1 # one
# kb
b: 3 # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#".c = "bar""#,
        r#"# h
a: 1 # one
# kb
b: "two" # t
c: !x bar # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#".d = 5"#,
        r#"# h
a: 1 # one
# kb
b: "two" # t
c: !x foo # u
d: &q 5 # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#".e.f += 1"#,
        r#"# h
a: 1 # one
# kb
b: "two" # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 2 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#".a = .b"#,
        r#"# h
a: "two" # t
# kb
b: "two" # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#".g += [2]"#,
        r#"# h
a: 1 # one
# kb
b: "two" # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1, 2] # z
"#,
    ),
    (
        NOTES,
        r#".a line_comment = """#,
        r#"# h
a: 1
# kb
b: "two" # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#"del(.b)"#,
        r#"# h
a: 1 # one
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#". * {"a": 7, "b": "x"}"#,
        r#"# h
a: 7 # one
# kb
b: "x" # t
c: !x foo # u
d: &q {k: 1} # v
e: # open
  # in
  f: 1 # w
g: [1] # z
"#,
    ),
    (
        NOTES,
        r#".d"#,
        r#"&q {k: 1} # v
"#,
    ),
    (
        NOTES,
        r#".e"#,
        r#"# in
f: 1 # w
"#,
    ),
];

/// `(expression, what yq wrote)` for strings YAML cannot hold bare.
const STRINGS: &[(&str, &str)] = &[
    (
        r#"{"a": "x\ny"}"#,
        r#"a: |-
  x
  y
"#,
    ),
    (
        r#"{"a": "x\n  y\n"}"#,
        r#"a: |
  x
    y
"#,
    ),
    (
        r#"["x\ny\n", "a\tb", ["p\nq"]]"#,
        r#"- |
  x
  y
- "a\tb"
- - |-
    p
    q
"#,
    ),
    (
        r#"{"a": " x\ny"}"#,
        r#"a: |2-
   x
  y
"#,
    ),
    (
        r#"{"a": "x\n\n"}"#,
        r#"a: |+
  x

"#,
    ),
    (
        r#"{"a": ["x\ny"]} | .a style="flow""#,
        r#"a: ["x\ny"]
"#,
    ),
    (
        r#"{"a": ["b,c", "d]"]} | .a style="flow""#,
        r#"a: ['b,c', 'd]']
"#,
    ),
    (
        r#"{"a": "1_000", "b": "0b1", "c": "<<", "d": "---", "e": "1-2"}"#,
        r#"a: "1_000"
b: "0b1"
c: "<<"
d: '---'
e: 1-2
"#,
    ),
    (
        r#"{"a": [[1], [2, {"b": 1}]]}"#,
        r#"a:
  - - 1
  - - 2
    - b: 1
"#,
    ),
];

#[test]
fn an_edit_reaches_the_page_and_touches_nothing_else() {
    for (doc, expr, want) in EDITS {
        assert_eq!(
            arb(&format!("in.yaml; {expr}; out.yaml"), doc),
            (want.to_string(), String::new(), 0),
            "`{expr}` over\n{doc}"
        );
    }
}

/// A line break in a plain or single-quoted scalar reads back as a space, so
/// these were silently different strings after a round trip.
#[test]
fn strings_are_written_so_they_read_back() {
    for (expr, want) in STRINGS {
        let (yaml, err, code) = arb(&format!("in.yaml; {expr}; out.yaml"), "a: 1\n");
        assert_eq!(
            (yaml.as_str(), err.as_str(), code),
            (*want, "", 0),
            "`{expr}`"
        );
        assert_eq!(
            arb("in.yaml", &yaml).0,
            arb(&format!("in.yaml; {expr}"), "a: 1\n").0,
            "`{expr}` does not read back"
        );
    }
}

/// `- &a k: 1` anchors the KEY; the collection's own anchor ends the line.
#[test]
fn sequence_items_keep_their_own_anchor_and_comments() {
    for doc in [
        "- &a\n  k: 1\n- &b\n  - 1\n- !t\n  k: 2\n- - &z x\n  - 2\n",
        "- \"a\" # 1\n- [x] # 2\n- {k: \"v\"} # 3\n",
        "a: 'it''s' # q\nb: |\n  x\n    y\n",
        "a: |2-\n    x\n   y\n",
        "a: |+\n  x\n\n",
    ] {
        assert_eq!(
            arb("in.yaml; out.yaml", doc),
            (doc.to_string(), String::new(), 0)
        );
    }
}

#[test]
fn node_position_zone_and_variable_operators_answer_as_yq() {
    let doc = "# note\nt: 2024-07-15T10:30:00Z\nl:\n  - a\n  - b\n";
    for (expr, want) in [
        (".t | line", "2\n"),
        (".l[] | key", "0\n1\n"),
        (
            r#".t | tz("Australia/Sydney")"#,
            "2024-07-15T20:30:00+10:00\n",
        ),
        (
            r#".t | tz("America/New_York")"#,
            "2024-07-15T06:30:00-04:00\n",
        ),
        (r#".t | tz("UTC")"#, "2024-07-15T10:30:00Z\n"),
        ("env(CARGO_PKG_NAME) == strenv(CARGO_PKG_NAME)", "true\n"),
    ] {
        assert_eq!(
            arb(&format!("in.yaml; {expr}"), doc),
            (want.to_string(), String::new(), 0),
            "`{expr}`"
        );
    }
    let (out, err, code) = arb(r#"in.yaml; .t | tz("Nope/Zone")"#, doc);
    assert_eq!((out.as_str(), code), ("", 5));
    assert!(err.contains("unknown time zone Nope/Zone"), "{err}");
}
