//! Context-specific quoting for explicit Record labels. Never rewrite values,
//! Map entries, Pair keys, inferred braces, comments or interpolated labels.
#[derive(Clone, Copy)]
struct Token { start: usize, end: usize, quote: bool }

fn trivia(b: &[u8], mut i: usize) -> Option<usize> {
    loop {
        if b.get(i).is_some_and(u8::is_ascii_whitespace) { i += 1; }
        else if b.get(i..i+2) == Some(b"//") {
            i += 2;
            while i < b.len() && b[i] != b'\n' { i += 1; }
        } else if b.get(i..i+2) == Some(b"/*") {
            i += 2;
            let mut depth = 1usize;
            while depth != 0 {
                if i >= b.len() { return None; }
                if b.get(i..i+2) == Some(b"/*") { depth += 1; i += 2; }
                else if b.get(i..i+2) == Some(b"*/") { depth -= 1; i += 2; }
                else { i += 1; }
            }
        } else { return Some(i); }
    }
}

fn quoted(b: &[u8], start: usize, depth: usize) -> Option<usize> {
    if depth > 32 { return None; }
    let q = *b.get(start)?;
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => { i += 2; }
            c if c == q => return Some(i + 1),
            b'$' if q == b'`' && b.get(i+1) == Some(&b'{') => {
                i += 2;
                let mut braces = 1usize;
                while braces != 0 {
                    i = trivia(b, i)?;
                    match *b.get(i)? {
                        b'\'' | b'"' | b'`' => i = quoted(b, i, depth + 1)?,
                        b'{' => { braces += 1; i += 1; }
                        b'}' => { braces -= 1; i += 1; }
                        _ => i += 1,
                    }
                }
            }
            _ => i += 1,
        }
    }
    None
}

fn tokens(s: &str) -> Option<Vec<Token>> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    loop {
        i = trivia(b, i)?;
        if i == b.len() { return Some(out); }
        let start = i;
        let quote = matches!(b[i], b'\'' | b'"' | b'`');
        if quote { i = quoted(b, i, 0)?; }
        else {
            let ch = s[i..].chars().next()?;
            i += ch.len_utf8();
            if ch.is_alphanumeric() || ch == '_' {
                while let Some(c) = s[i..].chars().next() {
                    if !c.is_alphanumeric() && c != '_' { break; }
                    i += c.len_utf8();
                }
            }
        }
        out.push(Token { start, end: i, quote });
    }
}

fn hex4(it: &mut impl Iterator<Item=char>) -> Option<u32> {
    let mut n = 0;
    for _ in 0..4 { n = n * 16 + it.next()?.to_digit(16)?; }
    Some(n)
}

// Only the shared, unambiguous escape subset is converted. Unsupported escapes,
// // raw line separators and computed template keys remain diagnostic input.
fn decoded(raw: &str) -> Option<String> {
    let q = raw.chars().next()?;
    let mut it = raw[q.len_utf8()..raw.len()-q.len_utf8()].chars().peekable();
    let mut out = String::new();
    while let Some(c) = it.next() {
        match c {
            '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}' => return None,
            '$' if q == '`' && it.peek() == Some(&'{') => return None,
            '\\' => match it.next()? {
                'n' => out.push('\n'), 'r' => out.push('\r'), 't' => out.push('\t'),
                c @ ('\\' | '\'' | '"' | '`' | '$') => out.push(c),
                'u' => {
                    let mut n = hex4(&mut it)?;
                    if (0xd800..=0xdbff).contains(&n) {
                        if it.next()? != '\\' || it.next()? != 'u' { return None; }
                        let low = hex4(&mut it)?;
                        if !(0xdc00..=0xdfff).contains(&low) { return None; }
                        n = 0x10000 + ((n-0xd800)<<10) + low-0xdc00;
                    }
                    out.push(char::from_u32(n)?);
                }
                _ => return None,
            },
            _ => out.push(c),
        }
    }
    Some(out)
}

fn encoded(value: &str, q: char) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    out.push(q);
    let mut it = value.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\n' => out.push_str("\\n"), '\r' => out.push_str("\\r"), '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '$' if q == '`' && it.peek() == Some(&'{') => out.push_str("\\$"),
            c if c == q => { out.push('\\'); out.push(c); }
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                write!(&mut out, "\\u{:04x}", c as u32).expect("String writes cannot fail");
            }
            _ => out.push(c),
        }
    }
    out.push(q);
    out
}

struct Frame { close: char, target: Option<char>, item: bool }

pub(super) fn normalize(s: &str) -> String {
    let Some(ts) = tokens(s) else { return s.to_owned(); };
    let word = |i: usize| ts.get(i).map(|t| &s[t.start..t.end]).unwrap_or("");
    let mut stack: Vec<Frame> = Vec::new();
    let mut replacements = Vec::new();
    let mut i = 0;
    while i < ts.len() {
        let t = ts[i];
        let w = word(i);
        if let Some(frame) = stack.last_mut() {
            if frame.item && t.quote && word(i+1) == "=" && !matches!(word(i+2), "=" | ">") {
                if let Some(q) = frame.target {
                    if !w.starts_with(q) {
                        if let Some(value) = decoded(w) {
                            replacements.push((t.start, t.end, encoded(&value, q)));
                        }
                    }
                }
            }
            frame.item = w == ",";
        }
        match w {
            "(" => {
                let marked = word(i+1) == ":" && word(i+2) == ",";
                stack.push(Frame { close: ')', target: marked.then_some('\''), item: true });
                if marked { i += 2; }
            }
            "{" => {
                let dotted = i > 0 && word(i-1) == "." && ts[i-1].end == t.start
                    && !(i > 1 && word(i-2) == "." && ts[i-2].end == ts[i-1].start);
                let bar = word(i+1) == "|" && word(i+2) != "|";
                // Only the complete leading colon marker commits this brace
                // domain; an ordinary :name capture is not the marker.
                let marked = !dotted && word(i+1) == ":" && word(i+2) == ",";
                stack.push(Frame { close: '}', target: (dotted || bar || marked).then_some('`'), item: true });
                if marked { i += 2; }
                else if bar { i += 1; }
            }
            "[" => stack.push(Frame { close: ']', target: None, item: true }),
            ")" | "}" | "]" => {
                if stack.pop().map(|f| f.close) != w.chars().next() { return s.to_owned(); }
            }
            _ => {}
        }
        i += 1;
    }
    if !stack.is_empty() { return s.to_owned(); }
    let mut out = s.to_owned();
    for (start,end,replacement) in replacements.into_iter().rev() {
        out.replace_range(start..end, &replacement);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_record_key_profiles_and_nested_context() {
        let input = r#"const Record r = (:, "foo" = .{'a"b' = "bar", "it's" = 1}, 'age'=30);
const Record s = .{"foo" = (:, "name" = "Alice"), "a b" = 42};
const Record t = {| "field" = 3 |};"#;
        let expected = r#"const Record r = (:, 'foo' = .{`a"b` = "bar", `it's` = 1}, 'age'=30);
const Record s = .{`foo` = (:, 'name' = "Alice"), `a b` = 42};
const Record t = {| `field` = 3 |};"#;
        assert_eq!(normalize(input), expected);
        assert_eq!(normalize(expected), expected);
    }

    #[test]
    fn exact_decoded_value_and_escape_roundtrip() {
        for value in ["foo", "a'\"b", "a`b", "\\", "\n\r\t", "é", "e\u{301}", "😀", "$", "${x}", "\u{2028}", "\0"] {
            for from in ['\'','"','`'] {
                for to in ['\'','"','`'] {
                    let raw = encoded(value, from);
                    assert_eq!(decoded(&raw).as_deref(), Some(value));
                    assert_eq!(decoded(&encoded(&decoded(&raw).unwrap(),to)).as_deref(),Some(value));
                }
            }
        }
        assert_eq!(decoded(r#""\ud83d\ude00""#).as_deref(), Some("😀"));
        assert!(decoded(r#""\ud800""#).is_none());
        assert!(decoded(r#""\q""#).is_none());
        assert_eq!(normalize(r#"const r=.{"${x}"=1,"a`b"=2};"#),
            r#"const r=.{`\${x}`=1,`a\`b`=2};"#);
    }

    #[test]
    fn preserve_other_roles_and_computed_templates() {
        let s = r#"const m={"key" => 1};
const r={"key"=1};
const p="key" := 5;
const a = f("key"=1);
const b = .{"key" := 1, `${expr}` = 2, "other" = `${f("nested")}`};
const text = ".{'key'=1}";
// .{"comment"=1}
/* (:, "comment"=1) /* .{"inner"=1} */ */"#;
        let want = s.replace("\"other\" =", "`other` =");
        assert_eq!(normalize(s),want);
        assert_eq!(normalize(&want),want);
    }

    #[test]
    fn computed_key_operands_are_opaque_to_label_quoting() {
        let input = r#"const foo = "xyz";
const Record a = .{`${foo}` = "bar", [foo] = "bar", ["literal"] = 1};
const Record b = .{[choose("a", "b")] = .{"nested" = "value"}, "plain" = 2};
const Record c = (:, "foo" = "bar");"#;
        let expected = r#"const foo = "xyz";
const Record a = .{`${foo}` = "bar", [foo] = "bar", ["literal"] = 1};
const Record b = .{[choose("a", "b")] = .{`nested` = "value"}, `plain` = 2};
const Record c = (:, 'foo' = "bar");"#;
        assert_eq!(normalize(input), expected);
        assert_eq!(normalize(expected), expected);
    }

    #[test]
    fn computed_keys_whole_formatter_roundtrip() {
        let source = r#"const foo = "xyz";
const Record a = .{ `${foo}` = "bar" };
const Record b = .{ [foo] = "bar" };
const Record c = .{ ["literal"] = "bar", "it's" = "value" };"#;
        let out = crate::format_source(source).unwrap();
        assert!(out.contains("`${foo}`"), "{out}");
        assert!(out.contains("[foo]"), "{out}");
        assert!(out.contains("[\"literal\"]"), "{out}");
        assert!(out.contains("`it's`"), "{out}");
        assert_eq!(crate::format_source(&out).unwrap(), out);
    }
    #[test]
    fn brace_colon_marker_preserves_record_domain_and_roles() {
        let input = r#"const a = {:};
const b = {};
const c = {:, "first-name" = "Alice", name, :age,};
const d = {:, "outer" = {:, "inner" = 42}, [key] = "value"};
const e = {:name, "literal"=42};
const f = {:, "${key}" = 1, `${key}` = 2, "pair" := 3};
const m = {"key" => 1};
const n = {"key": 1};"#;
        let expected = r#"const a = {:};
const b = {};
const c = {:, `first-name` = "Alice", name, :age,};
const d = {:, `outer` = {:, `inner` = 42}, [key] = "value"};
const e = {:name, "literal"=42};
const f = {:, `\${key}` = 1, `${key}` = 2, "pair" := 3};
const m = {"key" => 1};
const n = {"key": 1};"#;
        assert_eq!(normalize(input), expected);
        assert_eq!(normalize(expected), expected);
    }

    #[test]
    fn brace_colon_whole_formatter_preserves_marker_and_is_idempotent() {
        let source = r#"const name = "Alice";
const age = 22;
const empty = {:};
const map = {};
const r = {:,
    name,
    :age,
    "first-name" = name,
};"#;
        let out = crate::format_source(source).unwrap();
        assert_eq!(crate::format_source(&out).unwrap(), out);
        // Inspect tokens rather than requiring a particular whitespace layout.
        let ts = tokens(&out).unwrap();
        let words: Vec<_> = ts.iter().map(|t| &out[t.start..t.end]).collect();
        assert!(words.windows(3).any(|w| w == ["{", ":", "}"]), "{out}");
        assert!(words.windows(2).any(|w| w == ["{", "}"]), "{out}");
        assert!(words.windows(3).any(|w| w == ["{", ":", ","]), "{out}");
        assert!(words.windows(2).any(|w| w == [":", "age"]), "{out}");
        assert!(words.contains(&"`first-name`"), "{out}");
    }

    #[test]
    fn whole_formatter_idempotence() {
        let src = r#"const Record r = (:,
    "foo" = "bar"
);
const Record s = .{
    'it"s' = "bar"
};"#;
        let out = crate::format_source(src).unwrap();
        assert!(out.contains("'foo' = \"bar\""), "{out}");
        assert!(out.contains("`it\"s` = \"bar\""), "{out}");
        assert_eq!(crate::format_source(&out).unwrap(),out);
    }
}
