//! Canonical, configuration-free formatting for Oreslang.
//!
//! The formatter deliberately has no style options. `format_source` is the SDK
//! entry point used by the CLI, editors, build tools, and language servers.

use std::fmt;

#[cfg(target_arch = "wasm32")]
mod browser_wasm;
mod inline_blocks;
mod keyword_blocks;
mod match_switch;
mod select;
mod unused_imports;

const INDENT: &str = "  ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError {
    line: usize,
    message: String,
}

impl FormatError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }

    pub fn line(&self) -> usize {
        self.line
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for FormatError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefineKind {
    Maybe,
    Try,
    Switch,
    Match,
    Select,
    Module,
    Class,
    Actor,
    Protocol,
    ProtocolState,
    Interface,
    Contract,
    Trait,
    Struct,
    Callable,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BraceKind {
    Callable,
    Module,
    Class,
    Interface,
    Contract,
    Trait,
    Struct,
    Actor,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BraceFrame {
    kind: BraceKind,
    indent: usize,
    order: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DefineFrame {
    kind: DefineKind,
    order: usize,
    brace_depth: usize,
    keyword_depth: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrevEvent {
    Other,
    CallableEnd(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeywordTerminator {
    FiKeyword,
    FiBraced(usize),
    Done,
}

#[derive(Debug, Default, Clone, Copy)]
struct LexState {
    block_comment: u32,
    quote: Option<char>,
    escape: bool,
}

/// Normalize visible binding queries without changing comments or literals.
fn canonicalize_typeof_queries(source: &str) -> Result<String, FormatError> {
    let mut out = String::with_capacity(source.len());
    let mut state = LexState::default();
    for (line_idx, line) in source.split_inclusive('\n').enumerate() {
        let words = visible_word_spans(line, state);
        scan_visible(line, &mut state);
        let mut previous = 0usize;
        for span in words {
            if span.start < previous || &line[span.start..span.end] != "typeof" {
                continue;
            }
            // Member selectors and symbols are not the type-query keyword.
            if line[..span.start].trim_end().ends_with(['.', '#']) {
                continue;
            }
            let tail = line[span.end..].trim_start();
            if tail.starts_with('!') {
                return Err(FormatError::new(
                    line_idx + 1,
                    "typeof! is not a type query; use 'typeof name'",
                ));
            }
            let Some(inner) = tail.strip_prefix('(') else {
                continue;
            };
            let inner = inner.trim_start();
            let Some(first) = inner.chars().next() else {
                continue;
            };
            if !first.is_ascii_alphabetic() && first != '_' {
                continue;
            }
            let end_name = inner
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(inner.len());
            let name = &inner[..end_name];
            let after = inner[end_name..].trim_start();
            if !after.starts_with(')') || name == "fnc" {
                continue;
            }
            let end = line.len() - after.len() + 1;
            out.push_str(&line[previous..span.start]);
            out.push_str("typeof ");
            out.push_str(name);
            previous = end;
        }
        out.push_str(&line[previous..]);
    }
    Ok(out)
}

fn normalize_header_type_source(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut block_depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escape = false;
    let mut i = 0usize;

    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();

        if block_depth > 0 {
            if c == '/' && next == Some('*') {
                block_depth += 1;
                i += 2;
                continue;
            }
            if c == '*' && next == Some('/') {
                block_depth -= 1;
                out.push(' ');
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }

        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }

        if c == '/' && next == Some('/') {
            break;
        }
        if c == '/' && next == Some('*') {
            block_depth = 1;
            out.push(' ');
            i += 2;
            continue;
        }
        if c == '"' || c == '\'' || c == '\u{60}' {
            out.push_str("__ores_literal_type__");
            quote = Some(c);
            i += 1;
            continue;
        }

        out.push(c);
        i += 1;
    }

    if block_depth != 0 || quote.is_some() {
        return None;
    }
    Some(out)
}

fn type_delimiters_balanced(text: &str) -> bool {
    let mut stack: Vec<char> = Vec::new();
    let mut previous: Option<char> = None;

    for c in text.chars() {
        match c {
            '(' | '[' | '{' | '<' => stack.push(c),
            ')' => {
                if stack.pop() != Some('(') {
                    return false;
                }
            }
            ']' => {
                if stack.pop() != Some('[') {
                    return false;
                }
            }
            '}' => {
                if stack.pop() != Some('{') {
                    return false;
                }
            }
            '>' => {
                if stack.last() == Some(&'<') {
                    stack.pop();
                } else if previous != Some('=') {
                    // The only unmatched '>' admitted by the type grammar is
                    // the second character of the function-type fat arrow.
                    return false;
                }
            }
            _ => {}
        }
        previous = Some(c);
    }

    stack.is_empty()
}

fn top_level_type_chunks(text: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut start: Option<usize> = None;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut angle = 0usize;

    for (index, c) in text.char_indices() {
        let top_level = paren == 0 && bracket == 0 && brace == 0 && angle == 0;
        if c.is_whitespace() && top_level {
            if let Some(chunk_start) = start.take() {
                chunks.push(&text[chunk_start..index]);
            }
            continue;
        }
        if start.is_none() {
            start = Some(index);
        }
        match c {
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            '{' => brace += 1,
            '}' => brace = brace.saturating_sub(1),
            '<' => angle += 1,
            '>' if angle > 0 => angle -= 1,
            _ => {}
        }
    }
    if let Some(chunk_start) = start {
        chunks.push(&text[chunk_start..]);
    }
    chunks
}

fn parse_type_chunks(chunks: &[&str], index: &mut usize) -> bool {
    if !parse_type_atom_chunks(chunks, index) {
        return false;
    }
    while *index < chunks.len() && chunks[*index] == "|" {
        *index += 1;
        if !parse_type_atom_chunks(chunks, index) {
            return false;
        }
    }
    true
}

fn parse_type_atom_chunks(chunks: &[&str], index: &mut usize) -> bool {
    if *index >= chunks.len() {
        return false;
    }

    match chunks[*index] {
        "!" | "type" => {
            *index += 1;
            return parse_type_atom_chunks(chunks, index);
        }
        "borrow" => {
            *index += 1;
            if *index < chunks.len() && chunks[*index] == "mut" {
                *index += 1;
            }
            return parse_type_atom_chunks(chunks, index);
        }
        "tuple" => {
            *index += 1;
            if *index >= chunks.len() || !chunks[*index].starts_with('(') {
                return false;
            }
            *index += 1;
            return true;
        }
        "struct" | "record" => {
            *index += 1;
            if *index >= chunks.len() || !chunks[*index].starts_with('{') {
                return false;
            }
            *index += 1;
            return true;
        }
        "typeof" => {
            *index += 1;
            if *index >= chunks.len() {
                return false;
            }
            if chunks[*index] == "fnc" {
                *index += 1;
                if *index >= chunks.len() || !chunks[*index].starts_with('(') {
                    return false;
                }
                *index += 1;
            } else if chunks[*index].starts_with("fnc(") {
                *index += 1;
            } else {
                let candidate = chunks[*index];
                if !candidate
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    || !candidate
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    return false;
                }
                *index += 1;
                return true;
            }
            if *index >= chunks.len() || chunks[*index] != "=>" {
                return false;
            }
            *index += 1;
            return parse_type_chunks(chunks, index);
        }
        "|" | "=>" | "." | "mut" => return false,
        _ => {}
    }

    let first = chunks[*index];
    *index += 1;

    if first.starts_with('(') && *index < chunks.len() && chunks[*index] == "=>" {
        *index += 1;
        return parse_type_chunks(chunks, index);
    }

    while *index + 1 < chunks.len() && chunks[*index] == "." {
        *index += 2;
    }
    while *index < chunks.len()
        && (chunks[*index].starts_with('<') || chunks[*index].starts_with('['))
    {
        *index += 1;
    }
    true
}

fn header_tail_is_complete_type(header_source: &str) -> bool {
    let Some(normalized) = normalize_header_type_source(header_source) else {
        return false;
    };
    let Some(arrow) = normalized.find("->") else {
        return false;
    };
    let type_source = normalized[arrow + 2..].trim();
    if !type_delimiters_balanced(type_source) {
        return false;
    }
    let chunks = top_level_type_chunks(type_source);
    if chunks.is_empty() {
        return false;
    }
    let mut index = 0usize;
    parse_type_chunks(&chunks, &mut index) && index == chunks.len()
}

fn visible_double_colon_span(line: &str, after: usize, initial: LexState) -> Option<WordSpan> {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut state = initial;
    let mut i = 0usize;

    while i < chars.len() {
        let (byte_index, c) = chars[i];
        let next = chars.get(i + 1).map(|(_, ch)| *ch);

        if state.block_comment > 0 {
            // AttoLang block comments nest (Java Lexer and LLVM agree).
            if c == '/' && next == Some('*') {
                state.block_comment += 1;
                i += 2;
                continue;
            }
            if c == '*' && next == Some('/') {
                state.block_comment -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if let Some(q) = state.quote {
            if state.escape {
                state.escape = false;
            } else if c == '\\' {
                state.escape = true;
            } else if c == q {
                state.quote = None;
            }
            i += 1;
            continue;
        }

        if c == '/' && next == Some('/') {
            return None;
        }
        if c == '/' && next == Some('*') {
            state.block_comment = 1;
            i += 2;
            continue;
        }
        if matches!(c, '"' | '\'' | '`') {
            state.quote = Some(c);
            i += 1;
            continue;
        }
        if byte_index > after && c == ':' && next == Some(':') {
            let (next_index, next_char) = chars[i + 1];
            return Some(WordSpan {
                start: byte_index,
                end: next_index + next_char.len_utf8(),
            });
        }

        i += 1;
    }

    None
}

/// Split the compiler's compact `::` end-delimited callable form
/// before the ordinary line-oriented indentation pass. This is deliberately
/// narrow: only free/module-style `fnc`/`routine` headers with an explicit
/// slim arrow and a final visible `end` are expanded. Unsupported actor,
/// static, or abstract callable forms remain untouched so the main formatter
/// can fail closed on them.
fn expand_compact_end_delimited_callables(source: &str) -> Result<String, FormatError> {
    let mut output = String::with_capacity(source.len());
    let mut lex = LexState::default();

    for (line_index, line) in source.split('\n').enumerate() {
        if line_index != 0 {
            output.push('\n');
        }

        let initial = lex;
        let words = visible_word_spans(line, initial);
        let mut next_lex = lex;
        let _ = scan_visible(line, &mut next_lex);
        lex = next_lex;

        let word = |span: WordSpan| &line[span.start..span.end];
        let forbidden = words
            .iter()
            .any(|span| matches!(word(*span), "actor" | "isoactor" | "static" | "abstract"));
        if forbidden
            || !words
                .iter()
                .any(|span| matches!(word(*span), "fnc" | "routine"))
        {
            output.push_str(line);
            continue;
        }

        let Some(close) = callable_parameter_close(line, line.len(), initial) else {
            output.push_str(line);
            continue;
        };
        let double_colon_span = visible_double_colon_span(line, close, initial);
        // Only 'as' before the body delimiter is a forbidden callable
        // separator. 'as' after '::' belongs to an ordinary body expression
        // (e.g. an if-binding) and must not be rejected by the formatter.
        let invalid_as_separator = words.iter().copied().any(|span| {
            span.start > close
                && word(span) == "as"
                && header_tail_is_complete_type(&line[close + 1..span.start])
                && double_colon_span.is_none_or(|delimiter| span.start < delimiter.start)
        });
        if invalid_as_separator {
            return Err(FormatError::new(
                line_index + 1,
                "callable bodies cannot use 'as'; use '::'",
            ));
        }
        let Some(separator_span) = double_colon_span else {
            output.push_str(line);
            continue;
        };
        let Some(end_span) = words.last().copied().filter(|span| word(*span) == "end") else {
            output.push_str(line);
            continue;
        };
        if separator_span.end > end_span.start {
            output.push_str(line);
            continue;
        }

        let header_tail = &line[close + 1..separator_span.start];
        let mut header_lex = LexState::default();
        let visible_header: String = scan_visible(header_tail, &mut header_lex)
            .into_iter()
            .collect();
        if !visible_header.contains("->")
            || visible_header.contains(';')
            || !header_tail_is_complete_type(header_tail)
        {
            output.push_str(line);
            continue;
        }

        // A trailing comment after the callable closer remains attached to
        // the `end` line. Validate the whole suffix lexically rather than
        // trusting its prefix: `end /* comment */ stray` must stay on the
        // fail-closed path instead of being partially normalized.
        let suffix = &line[end_span.end..];
        let mut suffix_lex = LexState::default();
        let visible_suffix: String = scan_visible(suffix, &mut suffix_lex).into_iter().collect();
        if !visible_suffix.trim().is_empty() {
            output.push_str(line);
            continue;
        }

        let body = line[separator_span.end..end_span.start].trim();
        let mut body_lex = LexState::default();
        let visible_body: String = scan_visible(body, &mut body_lex).into_iter().collect();
        let body_words = visible_word_spans(&visible_body, LexState::default());
        if visible_body.trim_start().starts_with(':')
            || body_words
                .first()
                .is_some_and(|span| &visible_body[span.start..span.end] == "as")
        {
            return Err(FormatError::new(
                line_index + 1,
                "callable body separator must be one contiguous '::'",
            ));
        }
        output.push_str(line[..separator_span.end].trim_end());
        output.push('\n');
        if !body.is_empty() {
            output.push_str(body);
            output.push('\n');
        }
        output.push_str(&line[end_span.start..]);
    }

    Ok(output)
}

/// Format Oreslang source using the one canonical style.
///
/// The current formatter is intentionally configuration-free:
///
/// - two-space indentation, never tabs for indentation;
/// - braced static select arms, indented one level inside the select;
/// - compact callable bodies expanded to one statement per line;
/// - inline keyword conditionals expanded into indented then/else/fi lines;
/// - safe single-line return expressions receive explicit semicolon terminators;
/// - LF line endings and exactly one final newline;
/// - trailing whitespace removed outside comment payloads;
/// - at most one ordinary blank line;
/// - exactly two blank lines between sibling executable callable bodies;
/// - executable callable return separators are canonicalized to `->`;
/// - interface/trait callable signatures are canonicalized to `=>`;
/// - legacy scheduler spelling `rt yield` is canonicalized to `rt cooperate`;
/// - bare forever-loop aliases `for { ... }` / `for do ... done` are canonicalized to `loop`;
/// - `end`, `fi`, `done`, braces, class/interface/contract/trait/struct/module nesting,
///   actor bodies, and strings/comments are indentation-aware.
///
/// It canonicalizes recognized declaration-modifier prefixes, but does not
/// reorder unrelated declarations or unknown grammar whose meaning depends on
/// the compiler's evolving syntax.
pub fn format_source(source: &str) -> Result<String, FormatError> {
    format_source_impl(source, false)
}

/// Explicit migration output: add the optional contextual `mtd` introducer
/// to immediate instance methods. Normal formatting remains style-neutral.
pub fn format_source_with_mtd(source: &str) -> Result<String, FormatError> {
    format_source_impl(source, true)
}

// Validate original code before any normalizer can repair invalid syntax.
fn reject_compact_bang_keywords(source: &str) -> Result<(), FormatError> {
    let mut lex = LexState::default();
    let mut lines = source.split('\n').peekable();
    let mut number = 0;
    while let Some(line) = lines.next() {
        number += 1;
        for span in visible_word_spans(line, lex) {
            let word = &line[span.start..span.end];
            if !matches!(word, "trap" | "throw" | "raise" | "panic" | "copy" | "take" | "move"
                | "borrow" | "share" | "pin" | "drop" | "pipe" | "rpipe" | "stop" | "expand")
                || line[..span.start].ends_with('#') {
                continue;
            }
            let Some(suffix) = line[span.end..].strip_prefix('!') else { continue; };
            if suffix.starts_with('=') || (suffix.starts_with("eq") &&
                suffix[2..].chars().next().is_none_or(|c| !(c.is_alphanumeric() || c == '_'))) {
                continue;
            }
            let rest = if word == "copy" { suffix.strip_prefix('!').unwrap_or(suffix) } else { suffix };
            let valid = rest.as_bytes().first().is_some_and(|b|
                matches!(*b, b' ' | b'\t' | b'\r' | 0x0b | 0x0c))
                || (rest.is_empty() && lines.peek().is_some());
            if !valid {
                return Err(FormatError::new(number,
                    "E_BANG_KEYWORD_WHITESPACE: whitespace required after bang keyword"));
            }
        }
        let _ = scan_visible(line, &mut lex);
    }
    Ok(())
}

fn format_source_impl(source: &str, insert_mtd: bool) -> Result<String, FormatError> {
    reject_compact_bang_keywords(source)?;
    reject_pointer_style_ownership_syntax(source)?;
    reject_multiline_literals(source)?;
    let normalized = source.replace("\r\n", "\n");
    // A bare CR is not normalized: the conformance spec (import-v1) ends a
    // `//` comment at CR, while the Java and LLVM lexers keep scanning to LF.
    // Rewriting CR to LF would expose (or hide) code such as an import that
    // the compilers currently treat as comment text. Fail closed instead.
    if let Some(at) = normalized.find('\r') {
        let line = normalized[..at].matches('\n').count() + 1;
        return Err(FormatError::new(
            line,
            "bare CR line terminator is ambiguous (comment boundaries differ between the compilers and the spec); convert the file to LF or CRLF first",
        ));
    }
    let normalized = canonicalize_typeof_queries(&normalized)?;
    let normalized = canonicalize_hash_symbol_quotes(&normalized);
    // Legacy/hand-formatted explicit callable headers may already split their
    // parameter list across physical lines. Reassemble only that narrow header
    // shape first so the canonical wrapping rule sees the entire parameter set.
    let normalized = collapse_multiline_explicit_callable_headers(&normalized);
    // Expand a compact end-delimited callable before nested dispatch
    // normalizers insert line breaks. Otherwise a body beginning with
    // `do select` / match / switch can be split before the outer callable
    // frame is recognized, causing an inner brace/end to steal ownership.
    let normalized = expand_compact_end_delimited_callables(&normalized)?;
    let normalized = match_switch::normalize(&normalized);
    let normalized = select::normalize(&normalized)?;
    let normalized = inline_blocks::normalize(&normalized);
    let normalized = keyword_blocks::normalize(&normalized);
    let mut out: Vec<String> = Vec::new();
    let mut indent = 0usize;
    let mut block_comment_indent_shift = 0isize;
    let mut pending_blank = false;
    let mut prev_event = PrevEvent::Other;
    let mut define_stack: Vec<DefineFrame> = Vec::new();
    // Atto maybe v1 requires one explicit value-failure else before end.
    let mut maybe_else_orders = std::collections::HashSet::<usize>::new();
    let mut brace_stack: Vec<BraceFrame> = Vec::new();
    let mut keyword_stack: Vec<KeywordTerminator> = Vec::new();
    let mut lex = LexState::default();
    let mut next_order = 0usize;
    // Expression-bodied pipe lambdas require an explicit statement semicolon.
    // While a body spans lines, indent it one continuation level without
    // changing the structural brace/keyword nesting used by the language.
    let mut lambda_expr_continuation: Option<usize> = None;
    let mut pending_assignment_continuation = false;
    // Parenthesized callable parameters can span lines. Preserve one
    // continuation indent without treating their declarations as statements.
    // Explicit fnc/routine headers also carry enough state to recognize
    // end-delimited callables when the return/body suffix is on the closing line.
    let mut pending_callable_parameter_depth = 0usize;
    let mut pending_explicit_callable_parameters = false;
    // Expression continuation: unclosed `(`/`[` across lines and trailing
    // binary operators indent the following lines one level. This is purely
    // presentational and is derived only from visible (non-literal,
    // non-comment) text, so it is stable under reformatting.
    let mut expr_paren_balance = 0usize;
    let mut expr_paren_levels: Vec<usize> = Vec::new();
    let mut operator_continuation = false;

    for (line_index, raw_line) in normalized.lines().enumerate() {
        let line_no = line_index + 1;

        // Interior lines of a block comment are opaque source text. Their
        // leading whitespace belongs to the comment, not Oreslang indentation.
        // Keep the bytes intact while still advancing the lexical state.
        if lex.block_comment > 0 {
            let mut comment_lex = lex;
            let visible = scan_visible(raw_line, &mut comment_lex);
            if visible.iter().all(|ch| ch.is_whitespace()) {
                // Reindent the whole comment uniformly relative to its opener,
                // preserving indentation *within* the comment and all text.
                let content = if raw_line.is_empty() {
                    String::new()
                } else if block_comment_indent_shift >= 0 {
                    format!(
                        "{}{}",
                        " ".repeat(block_comment_indent_shift as usize),
                        raw_line
                    )
                } else {
                    let leading = raw_line.len() - raw_line.trim_start_matches([' ', '\t']).len();
                    let removed = leading.min((-block_comment_indent_shift) as usize);
                    raw_line[removed..].to_owned()
                };
                out.push(content);
                lex = comment_lex;
                pending_blank = false;
                continue;
            }
        }

        // Ordinary trailing whitespace is canonicalized, but whitespace
        // *inside* a line comment or a continuing block comment is payload.
        let mut trailing_lex = lex;
        scan_visible(raw_line, &mut trailing_lex);
        let preserve_comment_tail =
            trailing_lex.block_comment > 0 || has_line_comment(raw_line, lex);
        let trimmed_end = if preserve_comment_tail {
            raw_line
        } else {
            raw_line.trim_end()
        };
        if trimmed_end.trim().is_empty() {
            pending_blank = true;
            continue;
        }

        let mut content = trimmed_end.trim_start().to_string();
        content = canonicalize_conditional_line(&content, lex);
        content = canonicalize_forever_loop_line(&content, lex);
        content = canonicalize_rt_cooperate_line(&content, lex);
        content = canonicalize_ownership_aliases_line(&content, lex);
        content = canonicalize_same_name_const_pair(&content, lex);
        // Generator declaration headers are preserved verbatim (apart from
        // indentation). The production backends currently admit disjoint
        // spellings: Java accepts `fnc gen*`, `async fnc gen*` and
        // `generator fnc` but rejects a top-level bare `gen*`, while LLVM
        // admits only bare sync `gen*`/`generator*` with a `:` return type.
        // No rewrite between them is accepted by both, so none is made.
        let generator_header = is_generator_declaration_header(&content, lex);
        content = canonicalize_export_line(&content);
        let instance_member =
            keyword_stack.is_empty() && in_direct_instance_container(&define_stack, &brace_stack);
        // Interface and trait signatures, and struct instance members, are
        // also methods. Do not broaden executable class/actor detection or
        // the opt-in --insert-mtd behavior in other contexts.
        let method_spelling_member = instance_member
            || (keyword_stack.is_empty()
                && pending_callable_parameter_depth == 0
                && in_direct_nominal_method_container(&define_stack, &brace_stack));
        if method_spelling_member && pending_callable_parameter_depth == 0
            && obsolete_method_introducer(&content, lex)
        {
            return Err(FormatError::new(line_no, "obsolete method introducer; use mtd"));
        }
        if !generator_header {
            content = canonicalize_declaration_line(
                &content,
                lex,
                method_spelling_member,
                keyword_stack.is_empty()
                    && in_direct_storage_container(&define_stack, &brace_stack),
            );
        }
        if keyword_stack.is_empty()
            && in_direct_storage_container(&define_stack, &brace_stack)
            && pending_callable_parameter_depth == 0
        {
            content = canonicalize_initialize_header(&content, lex, line_no)?;
        }
        if insert_mtd && instance_member && pending_callable_parameter_depth == 0 {
            content = insert_contextual_mtd(&content, lex);
        }
        // Field syntax is contextual: do not rewrite local const/let/val,
        // actor state, method bodies, or trait signatures.
        if keyword_stack.is_empty()
            && pending_callable_parameter_depth == 0
            && in_direct_storage_container(&define_stack, &brace_stack)
        {
            content = canonicalize_storage_field_line(&content, lex).unwrap_or(content);
        }
        content =
            canonicalize_legacy_catchall(&content, define_stack.last(), brace_stack.len(), lex);
        let mut structural_lex = lex;
        let structural_content: String = scan_visible(&content, &mut structural_lex)
            .into_iter()
            .collect();
        let structural = structural_content.trim_start();

        let starts_end = starts_block_keyword(structural, "end");
        // A completed braced conditional does not own a following outer fi.
        // Keep a legacy explicit fi only when no enclosing keyword-if owns it.
        while let Some(KeywordTerminator::FiBraced(depth)) = keyword_stack.last().copied() {
            if brace_stack.len() > depth {
                break;
            }
            let parent_keyword_if = keyword_stack[..keyword_stack.len() - 1]
                .iter().any(|frame| matches!(frame, KeywordTerminator::FiKeyword));
            let branch = starts_block_keyword(structural, "else")
                || starts_block_keyword(structural, "elif");
            if (branch && (structural.contains('{') || !parent_keyword_if))
                || (starts_block_keyword(structural, "fi") && !parent_keyword_if) {
                break;
            }
            keyword_stack.pop();
        }
        // Explicit legacy `} fi` is retained when it belongs to the braced form.
        let brace_fi = {
            let after_braces =
                structural.trim_start_matches(|c: char| c == '}' || c.is_whitespace());
            after_braces.len() < structural.len()
                && structural.trim_start().starts_with('}')
                && starts_block_keyword(after_braces, "fi")
                && after_braces.trim_end() == "fi"
        };
        if brace_fi && !matches!(keyword_stack.last(), Some(KeywordTerminator::FiBraced(_))) {
            return Err(FormatError::new(
                line_no,
                "encountered `} fi` without a matching brace-form `if`",
            ));
        }
        let starts_fi = starts_block_keyword(structural, "fi");
        let starts_done = starts_block_keyword(structural, "done");
        // A keyword/end try owns its catch/finally arms; braced try forms
        // are outside this stack and retain their original layout.
        let try_arm = (starts_word(structural, "catch")
            || starts_block_keyword(structural, "finally"))
            && define_stack.last().is_some_and(|frame| {
                frame.kind == DefineKind::Try
                    && frame.brace_depth == brace_stack.len()
                    && frame.keyword_depth == keyword_stack.len()
            });
        let maybe_else = starts_block_keyword(structural, "else")
            && define_stack.last().is_some_and(|frame| {
                frame.kind == DefineKind::Maybe
                    && frame.brace_depth == brace_stack.len()
                    && frame.keyword_depth == keyword_stack.len()
            });
        let branch_line =
            starts_block_keyword(structural, "else") || starts_block_keyword(structural, "elif");
        if maybe_else {
            let owner = define_stack.last().expect("matching maybe frame");
            if !maybe_else_orders.insert(owner.order) {
                return Err(FormatError::new(line_no, "duplicate maybe else handler"));
            }
        }

        let fi_keyword_indented =
            starts_fi && matches!(keyword_stack.last(), Some(KeywordTerminator::FiKeyword));
        let branch_keyword_indented =
            branch_line && matches!(keyword_stack.last(), Some(KeywordTerminator::FiKeyword));

        if starts_fi {
            match keyword_stack.pop() {
                Some(KeywordTerminator::FiKeyword | KeywordTerminator::FiBraced(_)) => {}
                Some(KeywordTerminator::Done) => {
                    return Err(FormatError::new(
                        line_no,
                        "encountered `fi` where `done` was expected",
                    ));
                }
                None => {
                    return Err(FormatError::new(
                        line_no,
                        "encountered `fi` without a matching `if ... then` block",
                    ));
                }
            }
        } else if brace_fi {
            keyword_stack.pop();
        } else if starts_done {
            match keyword_stack.pop() {
                Some(KeywordTerminator::Done) => {}
                Some(KeywordTerminator::FiKeyword | KeywordTerminator::FiBraced(_)) => {
                    return Err(FormatError::new(
                        line_no,
                        "encountered `done` where `fi` was expected",
                    ));
                }
                None => {
                    return Err(FormatError::new(
                        line_no,
                        "encountered `done` without a matching `... do` block",
                    ));
                }
            }
        }

        if branch_line
            && !maybe_else
            && !matches!(
                keyword_stack.last(),
                Some(KeywordTerminator::FiKeyword | KeywordTerminator::FiBraced(_))
            )
        {
            return Err(FormatError::new(
                line_no,
                "encountered `else`/`elif` without a matching `if ... then` block",
            ));
        }

        let leading_closing_braces = leading_closing_braces(structural);
        let keyword_dedent = usize::from(
            starts_end || starts_done || fi_keyword_indented || branch_keyword_indented || try_arm || maybe_else,
        );
        let pre_dedent = leading_closing_braces + keyword_dedent;
        indent = indent.saturating_sub(pre_dedent);

        let mut ended_end_callable = None;
        if starts_end {
            let frame = define_stack.last().ok_or_else(|| {
                FormatError::new(
                    line_no,
                    "encountered `end` without a matching define, callable, or dispatch block",
                )
            })?;
            if brace_stack.len() != frame.brace_depth || keyword_stack.len() != frame.keyword_depth
            {
                return Err(FormatError::new(
                    line_no,
                    "encountered `end` before closing a nested block",
                ));
            }
            if frame.kind == DefineKind::Callable {
                ended_end_callable = Some(indent);
            }
            if frame.kind == DefineKind::Maybe && !maybe_else_orders.remove(&frame.order) {
                return Err(FormatError::new(
                    line_no,
                    "maybe v1 requires an else handler before end",
                ));
            }
            define_stack.pop();
        }

        let signature_context = nearest_signature_context(&define_stack, &brace_stack);
        let closes_multiline_callable =
            pending_callable_parameter_depth > 0 && structural.trim_start().starts_with(')');
        // A class/actor instance method may omit 'fnc' even when its
        // parameter list spans lines. Its close line can still open a
        // keyword-delimited body, but only with the explicit '::' marker.
        let direct_instance_member = in_direct_instance_container(&define_stack, &brace_stack);
        let multiline_end_delimited_callable = closes_multiline_callable
            && (pending_explicit_callable_parameters || direct_instance_member)
            && is_multiline_end_delimited_callable_close(structural)
            && (!direct_instance_member || structural.trim_end().ends_with("::"));
        let end_delimited_callable = end_delimited_callable_allowed(&define_stack, &brace_stack)
            && (is_end_delimited_callable_header(structural, direct_instance_member)
                || multiline_end_delimited_callable);
        let callable_body = is_callable_body_header(structural, signature_context)
            || end_delimited_callable
            || (closes_multiline_callable && structural.contains('{'));
        let callable_signature = is_callable_signature(structural, signature_context)
            || (closes_multiline_callable
                && signature_context
                && structural.trim_end().ends_with(';'));
        if (callable_body || callable_signature) && !generator_header {
            content = canonicalize_callable_parameter_order(&content, lex);
        }
        // LLVM's actor-callable parser requires `:` before the return type,
        // and Java accepts `:` or `->` for every callable, so `:` is the only
        // actor-callable spelling both production compilers accept.
        let actor_member =
            keyword_stack.is_empty() && in_direct_actor_container(&define_stack, &brace_stack);
        if generator_header {
            // See the generator note above: the return separator is part of
            // the backend-specific header spelling.
        } else if callable_body
            && !end_delimited_callable
            && (actor_member
                || (define_stack.is_empty()
                    && brace_stack.is_empty()
                    && contains_word(structural, "suspend")
                    && contains_word(structural, "fnc")))
        {
            // A top-level legacy-spelled `suspend fnc` is LLVM's narrow
            // cooperative-loop declaration, which also requires `:`; Java
            // accepts either separator.
            content = canonicalize_callable_arrow(&content, ":", lex);
        } else if callable_body {
            content = canonicalize_callable_arrow(&content, "->", lex);
        } else if callable_signature {
            // Interface and contract member signatures use the type-level fat
            // arrow. Java's interface parser accepts only `=>`/`:` there and
            // LLVM requires a contiguous `=>` for contract signatures, so a
            // slim `->` is never emitted for a body-less signature.
            content = canonicalize_callable_arrow(&content, "=>", lex);
        }
        // Normalize either typed pipe-lambda parameter order before layout.
        content = canonicalize_pipe_lambda_parameter_order(&content, lex);
        let callable_parameter_layout = if callable_body || callable_signature {
            wrap_callable_parameter_list(&content, lex)
        } else {
            None
        };

        let brace_depth_before_line = brace_stack.len();
        let assignment_lambda_continuation =
            pending_assignment_continuation && starts_pipe_lambda_expression(structural);
        let in_callable_header = pending_callable_parameter_depth > 0;
        let leading_expr_closers = structural
            .trim_start()
            .chars()
            .take_while(|ch| matches!(ch, ')' | ']' | '}') || ch.is_whitespace())
            .filter(|ch| matches!(ch, ')' | ']'))
            .count();
        let balance_at_line_start = expr_paren_balance.saturating_sub(leading_expr_closers);
        let paren_continuation = if in_callable_header {
            0
        } else {
            expr_paren_levels
                .iter()
                .filter(|&&base| balance_at_line_start > base)
                .count()
        };
        let operator_indent = paren_continuation == 0
            && !in_callable_header
            && !assignment_lambda_continuation
            && lambda_expr_continuation.is_none()
            && (operator_continuation || starts_with_continuation_operator(structural));
        let current_indent = indent
            + usize::from(lambda_expr_continuation.is_some())
            + usize::from(assignment_lambda_continuation)
            + usize::from(pending_callable_parameter_depth > 0 && !closes_multiline_callable)
            + paren_continuation
            + usize::from(operator_indent);
        let annotation_line = structural.starts_with('@');
        // A callable whose parameter list is already expanded one-per-line
        // begins with `name(`; it must receive the same separation as the
        // single-line header it was produced from, or formatting is not
        // idempotent.
        let starts_multiline_callable_header = pending_callable_parameter_depth == 0
            && structural.trim_end().ends_with('(')
            && structural.chars().filter(|&ch| ch == '(').count()
                > structural.chars().filter(|&ch| ch == ')').count()
            && (contains_word(structural, "fnc")
                || contains_word(structural, "routine")
                || (keyword_stack.is_empty()
                    && in_direct_instance_container(&define_stack, &brace_stack)
                    && !structural.contains('=')
                    && !structural.contains('.')));
        let desired_blanks = if out.is_empty() || is_closer_line(structural) {
            0
        } else if (callable_body || annotation_line || starts_multiline_callable_header)
            && matches!(prev_event, PrevEvent::CallableEnd(i) if i == current_indent)
        {
            // Members of a named container remain adjacent unless the author
            // explicitly separated them. Top-level callables keep the existing
            // two-blank-line canonical style.
            let in_named_container = define_stack.iter().any(|frame| {
                matches!(
                    frame.kind,
                    DefineKind::Module
                        | DefineKind::Class
                        | DefineKind::Actor
                        | DefineKind::Interface
                        | DefineKind::Contract
                        | DefineKind::Trait
                        | DefineKind::Struct
                )
            }) || brace_stack.iter().any(|frame| {
                matches!(
                    frame.kind,
                    BraceKind::Module
                        | BraceKind::Class
                        | BraceKind::Interface
                        | BraceKind::Contract
                        | BraceKind::Trait
                        | BraceKind::Struct
                        | BraceKind::Actor
                )
            });
            if in_named_container {
                usize::from(pending_blank)
            } else {
                2
            }
        } else if pending_blank {
            1
        } else {
            0
        };
        push_blank_lines(&mut out, desired_blanks);
        pending_blank = false;

        if lex.block_comment == 0 && structural_lex.block_comment > 0 {
            let leading = raw_line.len() - raw_line.trim_start_matches([' ', '\t']).len();
            block_comment_indent_shift =
                (current_indent * INDENT.len()) as isize - leading as isize;
        }
        if let Some(layout) = callable_parameter_layout {
            for (indent_offset, line) in layout {
                out.push(format!(
                    "{}{}",
                    INDENT.repeat(current_indent + indent_offset),
                    line
                ));
            }
        } else {
            out.push(format!("{}{}", INDENT.repeat(current_indent), content));
        }

        let brace_events: Vec<char> = structural
            .chars()
            .filter(|c| matches!(c, '{' | '}'))
            .collect();
        lex = structural_lex;

        let opens = brace_events.iter().filter(|&&c| c == '{').count();
        let closes = brace_events.iter().filter(|&&c| c == '}').count();
        let mut callable_open_available = callable_body;
        let mut container_open_available = brace_container_kind(structural);
        let mut ended_callable = ended_end_callable;
        for event in brace_events {
            match event {
                '{' => {
                    let kind = if callable_open_available {
                        callable_open_available = false;
                        BraceKind::Callable
                    } else if let Some(kind) = container_open_available.take() {
                        kind
                    } else {
                        BraceKind::Other
                    };
                    next_order += 1;
                    brace_stack.push(BraceFrame {
                        kind,
                        indent: current_indent,
                        order: next_order,
                    });
                }
                '}' => {
                    if define_stack
                        .last()
                        .is_some_and(|frame| frame.brace_depth >= brace_stack.len())
                    {
                        return Err(FormatError::new(
                            line_no,
                            "encountered `}` before closing an end-delimited block",
                        ));
                    }
                    let frame = brace_stack.pop().ok_or_else(|| {
                        FormatError::new(line_no, "encountered `}` without a matching `{`")
                    })?;
                    if frame.kind == BraceKind::Callable {
                        ended_callable = Some(frame.indent);
                    }
                }
                _ => unreachable!(),
            }
        }

        if let Some(ended_indent) = ended_callable {
            prev_event = PrevEvent::CallableEnd(ended_indent);
        } else {
            prev_event = PrevEvent::Other;
        }

        let nonleading_closes = closes.saturating_sub(leading_closing_braces);
        if opens >= nonleading_closes {
            indent += opens - nonleading_closes;
        } else {
            indent = indent.saturating_sub(nonleading_closes - opens);
        }

        // Protocol state blocks are end-delimited only inside a protocol. A
        // plain actor state field or a call named state must not open a frame.
        let mut protocol_words = structural.split_whitespace();
        let state_header = matches!(
            (protocol_words.next(), protocol_words.next(),
             protocol_words.next(), protocol_words.next()),
            (Some("state"), Some(_name), Some("as"), None)
        );
        let protocol_state = define_stack.last().is_some_and(|f|
            f.kind == DefineKind::Protocol) && state_header;
        if let Some(kind) = if protocol_state {
            Some(DefineKind::ProtocolState)
        } else { define_kind(structural) } {
            // Empty type-only bodies may keep their matching `as end` on
            // one line; they must not leave a phantom block frame behind.
            let compact_empty_type = matches!(
                kind,
                DefineKind::Trait | DefineKind::Interface | DefineKind::Actor
            ) && structural.trim_end().ends_with(" as end");
            if !structural.contains('{') && !ends_statement(structural) && !compact_empty_type {
                next_order += 1;
                define_stack.push(DefineFrame {
                    kind,
                    order: next_order,
                    brace_depth: brace_stack.len(),
                    keyword_depth: keyword_stack.len(),
                });
                indent += 1;
            }
        }

        // "try" without an opening brace is an end-delimited block.
        // Store it alongside callable/dispatch frames so nested constructs
        // close at their own END and cannot steal the outer try terminator.
        if structural.trim() == "try" {
            next_order += 1;
            define_stack.push(DefineFrame {
                kind: DefineKind::Try,
                order: next_order,
                brace_depth: brace_stack.len(),
                keyword_depth: keyword_stack.len(),
            });
            indent += 1;
        }

        // These contextual forms open an end-delimited value-match scope.
        // A variable named maybe (e.g. return maybe;) is not a scope.
        if matches!(structural.trim(), "do maybe" | "return maybe") {
            next_order += 1;
            define_stack.push(DefineFrame {
                kind: DefineKind::Maybe,
                order: next_order,
                brace_depth: brace_stack.len(),
                keyword_depth: keyword_stack.len(),
            });
            indent += 1;
        }

        if try_arm || maybe_else {
            indent += 1;
        }

        if end_delimited_callable {
            next_order += 1;
            define_stack.push(DefineFrame {
                kind: DefineKind::Callable,
                order: next_order,
                brace_depth: brace_stack.len(),
                keyword_depth: keyword_stack.len(),
            });
            indent += 1;
        }

        // Switch subjects may end with an optional semicolon, but the block
        // itself always closes with end, independently of its braced arms.
        if let Some(kind) =
            end_delimited_dispatch_kind(structural).filter(|_| !structural.contains('{'))
        {
            next_order += 1;
            define_stack.push(DefineFrame {
                kind,
                order: next_order,
                brace_depth: brace_stack.len(),
                keyword_depth: keyword_stack.len(),
            });
            indent += 1;
        }

        if opens_conditional_block(structural) && !branch_line {
            keyword_stack.push(KeywordTerminator::FiKeyword);
            indent += 1;
        } else if starts_word(structural, "if") && structural.contains('{') {
            // A compact `if c { ... } fi` (or with `else { ... }`) whose braces
            // balance on this line is already closed by its trailing `fi`.
            let self_closed = opens == closes
                && structural
                    .trim_end()
                    .strip_suffix("fi")
                    .is_some_and(|rest| {
                        rest.ends_with(|c: char| c.is_whitespace() || c == '}')
                            && rest.trim_end().ends_with('}')
                    });
            if !self_closed {
                keyword_stack.push(KeywordTerminator::FiBraced(brace_depth_before_line));
            }
        } else if opens_do_block(structural) && !branch_line {
            keyword_stack.push(KeywordTerminator::Done);
            indent += 1;
        }

        if branch_line && branch_keyword_indented {
            indent += 1;
        }

        if let Some(base_brace_depth) = lambda_expr_continuation {
            // A semicolon inside a nested block lambda/object literal is not
            // the terminator for the outer expression-bodied lambda statement.
            if ends_statement(structural) && brace_stack.len() <= base_brace_depth {
                lambda_expr_continuation = None;
            }
        } else if opens_multiline_expression_body_pipe_lambda(structural) {
            lambda_expr_continuation = Some(brace_depth_before_line);
        }

        pending_assignment_continuation = structural.trim_end().ends_with('=');

        if !structural.trim().is_empty() {
            operator_continuation =
                ends_with_continuation_operator(&code_with_literal_placeholders(&content, lex));
        }
        if !in_callable_header && !starts_multiline_callable_header {
            let opens = structural
                .chars()
                .filter(|ch| matches!(ch, '(' | '['))
                .count();
            let closes = structural
                .chars()
                .filter(|ch| matches!(ch, ')' | ']'))
                .count();
            let before = expr_paren_balance;
            let after = (before + opens).saturating_sub(closes);
            let leaves_brace_open = structural.chars().filter(|&ch| ch == '{').count()
                > structural.chars().filter(|&ch| ch == '}').count();
            if after > before && !leaves_brace_open {
                expr_paren_levels.push(before);
            }
            expr_paren_levels.retain(|&base| base < after);
            expr_paren_balance = after;
        }

        let parens_open = structural.chars().filter(|&ch| ch == '(').count();
        let parens_close = structural.chars().filter(|&ch| ch == ')').count();
        if pending_callable_parameter_depth > 0 {
            let depth = pending_callable_parameter_depth + parens_open;
            if parens_close > depth {
                return Err(FormatError::new(
                    line_no,
                    "unbalanced multiline callable parameters",
                ));
            }
            pending_callable_parameter_depth = depth - parens_close;
            if pending_callable_parameter_depth == 0 {
                pending_explicit_callable_parameters = false;
            }
        } else {
            let explicit_callable =
                contains_word(structural, "fnc") || contains_word(structural, "routine");
            let instance_method = keyword_stack.is_empty()
                && in_direct_instance_container(&define_stack, &brace_stack)
                && !structural.contains('=')
                && !structural.contains('.');
            if structural.trim_end().ends_with('(')
                && (explicit_callable || instance_method)
                && parens_open > parens_close
            {
                pending_callable_parameter_depth = parens_open - parens_close;
                pending_explicit_callable_parameters = explicit_callable;
            }
        }
    }

    if pending_callable_parameter_depth != 0 {
        return Err(FormatError::new(
            normalized.lines().count().max(1),
            "unterminated multiline callable parameters",
        ));
    }

    if lambda_expr_continuation.is_some() {
        return Err(FormatError::new(
            normalized.lines().count().max(1),
            "unterminated expression-bodied lambda statement (expected explicit ';')",
        ));
    }

    if lex.block_comment > 0 || lex.quote.is_some() {
        return Err(FormatError::new(
            normalized.lines().count().max(1),
            "unterminated string or block comment",
        ));
    }
    if !brace_stack.is_empty() {
        return Err(FormatError::new(
            normalized.lines().count().max(1),
            "unterminated `{` block",
        ));
    }
    if !define_stack.is_empty() {
        return Err(FormatError::new(
            normalized.lines().count().max(1),
            "unterminated define, callable, or dispatch block (expected `end`)",
        ));
    }
    while matches!(keyword_stack.last(), Some(KeywordTerminator::FiBraced(depth)) if brace_stack.len() <= *depth) {
        keyword_stack.pop();
    }
    if let Some(terminator) = keyword_stack.last() {
        let message = match terminator {
            KeywordTerminator::FiKeyword | KeywordTerminator::FiBraced(_) => {
                "unterminated `if` block (expected `fi`)"
            }
            KeywordTerminator::Done => "unterminated `... do` block (expected `done`)",
        };
        return Err(FormatError::new(normalized.lines().count().max(1), message));
    }

    while out.last().is_some_and(|line| line.is_empty()) {
        out.pop();
    }

    let mut result = out.join("\n");
    result.push('\n');
    Ok(unused_imports::comment_unused(&result))
}

/// Returns `true` when `source` is already in canonical form.
pub fn is_formatted(source: &str) -> Result<bool, FormatError> {
    Ok(format_source(source)? == source)
}

fn push_blank_lines(out: &mut Vec<String>, count: usize) {
    while out.last().is_some_and(|line| line.is_empty()) {
        out.pop();
    }
    for _ in 0..count {
        out.push(String::new());
    }
}

/// Normalize catch-all aliases only while directly inside a legacy
/// end-delimited switch/match arm list. Nested arm bodies remain untouched.
fn canonicalize_legacy_catchall(
    line: &str,
    scope: Option<&DefineFrame>,
    brace_depth: usize,
    lex: LexState,
) -> String {
    // Never rewrite source text inside a continued multiline comment
    // or quoted literal. The structural lexer has not run yet.
    if lex.block_comment > 0 || lex.quote.is_some() {
        return line.to_owned();
    }
    let Some(scope) = scope.filter(|f| f.brace_depth == brace_depth) else {
        return line.to_owned();
    };
    match scope.kind {
        DefineKind::Switch if starts_word(line, "_") => {
            format!("default{}", &line[1..])
        }
        DefineKind::Match if starts_word(line, "on") => {
            let rest = line[2..].trim_start();
            // 'on _' is the only canonical catch-all spelling for match.
            // Do not turn it into the switch-only 'default' keyword.
            if starts_word(rest, "default") {
                format!("on _{}", &rest["default".len()..])
            } else {
                line.to_owned()
            }
        }
        _ => line.to_owned(),
    }
}

/// Recognize dispatch headers in expression position as well as statement
/// position. In particular, `return match<T> ... over` and a declaration
/// initializer `const T x = match<T> ... over` both own the following `end`.
/// Tokenization prevents literals/comments or `foo.match(...)` from opening a
/// fictitious block.
fn end_delimited_dispatch_kind(line: &str) -> Option<DefineKind> {
    let lexed = select::tokens(line);
    // A subject-elided pipeline stage owns its end just like a direct
    // match expression. The shared token scanner ignores comments/strings.
    // The outer formatting pass separately excludes brace-delimited heads.
    if lexed.windows(3).any(|w| w[0].text == "|" && w[1].text == ">"
        && w[0].end == w[1].start && w[2].text == "match"
        && lexed.iter().any(|t| t.start > w[2].end && t.text == "over")) {
        return Some(DefineKind::Match);
    }
    let mut index = 0usize;
    match lexed.first()?.text {
        "return" | "do" => index = 1,
        "nb" | "try" | "match" | "switch" | "select" => {}
        _ => {
            // Source declaration or assignment: only a direct RHS dispatch
            // expression may own the next end. Do not mistake '==' for '='.
            let eq = lexed.iter().position(|token| token.text == "=")?;
            if lexed.get(eq + 1).is_some_and(|token| token.text == "=")
                || eq > 0 && lexed[eq - 1].text == "="
            {
                return None;
            }
            index = eq + 1;
        }
    }

    // Static select's wait-mode prefix belongs to the dispatch header. This
    // must work both at statement start (`nb select over`) and after the
    // procedural marker (`do nb select over`). Without this, the formatter
    // leaves the corresponding `end` orphaned and rejects otherwise valid
    // compiler syntax.
    if lexed
        .get(index)
        .is_some_and(|token| matches!(token.text, "nb" | "try"))
    {
        index += 1;
    }

    match lexed.get(index)?.text {
        "match" if lexed.iter().skip(index + 1).any(|t| t.text == "over") => {
            Some(DefineKind::Match)
        }
        "switch" => Some(DefineKind::Switch),
        "select" if lexed.iter().skip(index + 1).any(|t| t.text == "over") => {
            Some(DefineKind::Select)
        }
        _ => None,
    }
}

fn starts_word(line: &str, word: &str) -> bool {
    if !line.starts_with(word) {
        return false;
    }
    line[word.len()..]
        .chars()
        .next()
        .is_none_or(|c| !is_ident_char(c))
}

// Contextual names such as fi(), else(), and done() are ordinary calls,
// not structural keyword lines. Preserve them even after inline expansion.
fn starts_block_keyword(line: &str, word: &str) -> bool {
    starts_word(line, word)
        && !matches!(
            line[word.len()..].trim_start().chars().next(),
            Some('(' | '[' | '.')
        )
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn leading_closing_braces(line: &str) -> usize {
    line.chars()
        .take_while(|c| c.is_whitespace() || *c == '}')
        .filter(|c| *c == '}')
        .count()
}

fn is_closer_line(line: &str) -> bool {
    line.starts_with('}')
        || starts_block_keyword(line, "end")
        || starts_block_keyword(line, "fi")
        || starts_block_keyword(line, "done")
}

fn ends_statement(line: &str) -> bool {
    line.trim_end().ends_with(';')
}

fn nearest_signature_context(defines: &[DefineFrame], braces: &[BraceFrame]) -> bool {
    let mut newest: Option<(usize, bool)> = None;

    for frame in defines {
        let is_signature = matches!(
            frame.kind,
            DefineKind::Interface | DefineKind::Contract | DefineKind::Trait
        );
        if newest.is_none_or(|(order, _)| frame.order > order) {
            newest = Some((frame.order, is_signature));
        }
    }

    for frame in braces {
        let is_signature = match frame.kind {
            BraceKind::Interface | BraceKind::Contract | BraceKind::Trait => Some(true),
            BraceKind::Callable
            | BraceKind::Module
            | BraceKind::Class
            | BraceKind::Struct
            | BraceKind::Actor => Some(false),
            BraceKind::Other => None,
        };
        if let Some(is_signature) = is_signature {
            if newest.is_none_or(|(order, _)| frame.order > order) {
                newest = Some((frame.order, is_signature));
            }
        }
    }

    newest
        .map(|(_, is_signature)| is_signature)
        .unwrap_or(false)
}

// Only class/actor immediate members can use implicit receivers. Nested
// local functions and expressions must not be rewritten as methods.
fn in_direct_instance_container(define_stack: &[DefineFrame], brace_stack: &[BraceFrame]) -> bool {
    let latest_define = define_stack.last().map(|frame| {
        (
            frame.order,
            matches!(frame.kind, DefineKind::Class | DefineKind::Actor),
        )
    });
    let latest_brace = brace_stack.last().map(|frame| {
        (
            frame.order,
            matches!(frame.kind, BraceKind::Class | BraceKind::Actor),
        )
    });
    match (latest_define, latest_brace) {
        (Some((a, value)), Some((b, other))) => {
            if a > b {
                value
            } else {
                other
            }
        }
        (Some((_, value)), None) | (None, Some((_, value))) => value,
        (None, None) => false,
    }
}

// Only direct nominal instance contracts/members use the method spelling
// rule. A module/namespace/static contract specifies free/static functions.
fn in_direct_nominal_method_container(define_stack: &[DefineFrame], brace_stack: &[BraceFrame]) -> bool {
    let latest_define = define_stack.last().map(|frame| {
        (frame.order, matches!(frame.kind, DefineKind::Interface | DefineKind::Trait | DefineKind::Struct))
    });
    let latest_brace = brace_stack.last().map(|frame| {
        (frame.order, matches!(frame.kind, BraceKind::Interface | BraceKind::Trait | BraceKind::Struct))
    });
    match (latest_define, latest_brace) {
        (Some((a, value)), Some((b, other))) => if a > b { value } else { other },
        (Some((_, value)), None) | (None, Some((_, value))) => value,
        (None, None) => false,
    }
}

fn in_direct_actor_container(define_stack: &[DefineFrame], brace_stack: &[BraceFrame]) -> bool {
    let latest_define = define_stack
        .last()
        .map(|frame| (frame.order, frame.kind == DefineKind::Actor));
    let latest_brace = brace_stack
        .last()
        .map(|frame| (frame.order, frame.kind == BraceKind::Actor));
    match (latest_define, latest_brace) {
        (Some((a, value)), Some((b, other))) => {
            if a > b {
                value
            } else {
                other
            }
        }
        (Some((_, value)), None) | (None, Some((_, value))) => value,
        (None, None) => false,
    }
}

// Concrete class member slots use final (fixed binding) and mut (mutable
// referent), while lexical bindings retain const/val/let. Do not rewrite
// unimplemented named-struct storage, actor state, trait contracts, or
// code nested within a callable.
fn in_direct_storage_container(define_stack: &[DefineFrame], brace_stack: &[BraceFrame]) -> bool {
    let latest_define = define_stack
        .last()
        .map(|frame| (frame.order, matches!(frame.kind, DefineKind::Class)));
    let latest_brace = brace_stack
        .last()
        .map(|frame| (frame.order, matches!(frame.kind, BraceKind::Class)));
    match (latest_define, latest_brace) {
        (Some((a, value)), Some((b, other))) => {
            if a > b {
                value
            } else {
                other
            }
        }
        (Some((_, value)), None) | (None, Some((_, value))) => value,
        (None, None) => false,
    }
}

// This is deliberately conservative until the formatter has a full parser:
// only single-line, typed member declarations with recognizable prefixes and
// an unambiguous initializer separator are normalized. Suspicious syntax,
// nested expression prefixes, comments, and multiline signatures are left
// unchanged for compiler diagnostics rather than rewritten by guesswork.
// Only a top-level declaration separator may become a field initializer.
// Named generic arguments use '=' (e.g. Box<messages=Message>) and must never
// be mistaken for the member initializer; nested type contracts may use ':'.
// Leave malformed, commented or callable prefixes untouched.
fn canonical_storage_field_separator(line: &str, initial: LexState) -> Option<usize> {
    if initial.block_comment > 0 || initial.quote.is_some() {
        return None;
    }
    let mut chars = line.char_indices().peekable();
    let mut generic_depth = 0usize;
    while let Some((at, ch)) = chars.next() {
        let next = chars.peek().map(|(_, c)| *c);
        if ch == '/' && matches!(next, Some('/' | '*')) {
            return None;
        }
        if matches!(ch, '"' | '\'' | '`') {
            return None; // literals never start a field declaration
        }
        if ch == '<' {
            generic_depth += 1;
            continue;
        }
        if ch == '>' {
            generic_depth = generic_depth.checked_sub(1)?;
            continue;
        }
        if generic_depth == 0 {
            if matches!(ch, '(' | ')' | '[' | ']' | '{' | '}') {
                return None; // callable or compound non-field prefix
            }
            if matches!(ch, '=' | ':' | ';') {
                return Some(at);
            }
        }
    }
    None
}

fn canonicalize_storage_field_line(line: &str, initial: LexState) -> Option<String> {
    let separator = canonical_storage_field_separator(line, initial)?;
    let lhs = &line[..separator];
    if lhs
        .chars()
        .any(|c| matches!(c, '(' | ')' | '{' | '}' | '[' | ']'))
        || lhs.contains("//")
        || lhs.contains("/*")
        || lhs.contains("->")
        || lhs.contains("=>")
    {
        return None;
    }
    let words = visible_word_spans(lhs, initial);
    if words.len() < 2 {
        return None;
    }
    let mut cursor = 0usize;
    let visibility = match &lhs[words[cursor].start..words[cursor].end] {
        "pub" | "private" => {
            cursor += 1;
            Some(&lhs[words[0].start..words[0].end])
        }
        _ => None,
    };
    if cursor >= words.len() {
        return None;
    }
    let binding = match &lhs[words[cursor].start..words[cursor].end] {
        "val" => {
            cursor += 1;
            Some("val")
        }
        "let" => {
            cursor += 1;
            Some("let")
        }
        "final" => {
            cursor += 1;
            Some("final")
        }
        "const" => {
            cursor += 1;
            Some("const")
        }
        _ => None,
    };
    // Binding qualifiers are semantic, never style. Both production
    // compilers give `val`, `let`, and `const` fields meanings distinct from a
    // bare type-first field (Java: bare type-first is LET via
    // parseTypeFirstClassField; LLVM: `val` sets final slot + mutable
    // referent, bare sets neither). Java's parseField also accepts only `=`
    // after an explicit val/let/const binding. Leave those lines untouched.
    if matches!(binding, Some("val" | "let" | "const")) {
        return None;
    }
    let mutable = cursor < words.len() && &lhs[words[cursor].start..words[cursor].end] == "mut";
    if mutable {
        cursor += 1;
    }
    // A repeated or conflicting declaration qualifier is a compiler error.
    // Do not accidentally remove its first modifier and turn the remainder
    // into a different (potentially valid) declaration.
    if cursor < words.len()
        && matches!(
            &lhs[words[cursor].start..words[cursor].end],
            "pub" | "private" | "val" | "let" | "const" | "final" | "mut"
        )
    {
        return None;
    }
    if words.len() < cursor + 2 {
        return None;
    }
    let field = words.last()?;
    if !lhs[field.end..].trim().is_empty() {
        return None;
    }
    let type_and_name = lhs[words[cursor].start..field.end].trim();
    if type_and_name.is_empty() || type_and_name.contains("::") {
        return None;
    }
    // Only an initialized bare or `final [mut]` type-first field has a
    // separator choice: both compilers accept `:` and `=` there.
    if line.as_bytes().get(separator) == Some(&b';') {
        return None;
    }
    let mut prefix = String::new();
    if let Some(vis) = visibility {
        prefix.push_str(vis);
        prefix.push(' ');
    }
    if let Some(binding) = binding {
        prefix.push_str(binding);
        prefix.push(' ');
    }
    if mutable {
        prefix.push_str("mut ");
    }
    prefix.push_str(type_and_name);
    prefix.push(':');
    prefix.push(' ');
    prefix.push_str(line[separator + 1..].trim_start());
    Some(prefix)
}

// Only erase the redundant qualifier in a proven single literal field.
// oreslang-format is not a compiler: even apparently pure calls, references
// and arithmetic must remain untouched until semantic constant folding exists.
fn canonicalize_final_const_literal_field(line: &str, words: &[WordSpan]) -> Option<String> {
    let word = |i: usize| words.get(i).map(|span| &line[span.start..span.end]);
    let mut i = 0;
    if matches!(word(i), Some("pub" | "private")) {
        i += 1;
    }
    if word(i) != Some("final") || word(i + 1) != Some("const") {
        return None;
    }
    let ty = word(i + 2)?;
    if !matches!(ty, "int" | "bool" | "string") {
        return None;
    }
    let name = *words.get(i + 3)?;
    if !plain_word_prefix(line, &words[..=i + 3]) {
        return None;
    }
    let tail = line[name.end..].trim_start();
    let initializer = tail
        .strip_prefix(':')
        .or_else(|| tail.strip_prefix('='))?
        .trim_start();
    if !is_single_compile_time_literal(initializer, ty) {
        return None;
    }
    let token = words[i + 1];
    let mut result = String::with_capacity(line.len());
    result.push_str(&line[..token.start]);
    result.push_str(line[token.end..].trim_start_matches(|c: char| c.is_whitespace()));
    Some(result)
}

// Literal-only: no evaluation, macro expansion, calls, names, or binary
// operators. Trailing semicolons and line comments are permitted.
fn is_single_compile_time_literal(initializer: &str, ty: &str) -> bool {
    let end = if ty == "string" {
        if !initializer.starts_with('"') {
            return false;
        }
        let mut escaped = false;
        let mut close = None;
        for (offset, ch) in initializer.char_indices().skip(1) {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                close = Some(offset + 1);
                break;
            }
        }
        match close {
            // Conservative UTF-8 source-byte limit: Java's constant evaluator
            // limits the decoded UTF-16 string to 65,536 code units. If the
            // literal's raw byte length exceeds that budget, leave 'const'
            // intact rather than potentially erasing a compiler diagnostic.
            // This can preserve some valid escaped/non-ASCII strings, which
            // is safe for an untyped standalone formatter.
            Some(pos) if pos.saturating_sub(2) <= 65_536 => pos,
            _ => return false,
        }
    } else if ty == "bool" {
        if initializer.starts_with("true") {
            4
        } else if initializer.starts_with("false") {
            5
        } else {
            return false;
        }
    } else {
        let end = initializer
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'_')
            .count();
        if end == 0 {
            return false;
        }
        let digits = &initializer[..end];
        if digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
            return false;
        }
        // Only normalize a lexical integer that the compiler can represent.
        // In particular never erase 'const' from an overflowing i64 literal.
        if digits.replace('_', "").parse::<i64>().is_err() {
            return false;
        }
        end
    };
    let tail = initializer[end..].trim_start();
    let tail = tail.strip_prefix(';').unwrap_or(tail).trim_start();
    tail.is_empty() || tail.starts_with("//")
}

// Used only when a caller explicitly requests the source-migration spelling.
// This is contextual and intentionally does not rewrite functions, statics,
// constructors, class fields, comments, literals or nested callable bodies.
// A leading generic type is not necessarily a generic method. For example,
// `List<int> items = []` must remain a class field during --insert-mtd.
// Require the generic header to close immediately before a parameter list.
fn generic_method_parameter_list(suffix: &str) -> bool {
    if !suffix.starts_with('<') {
        return false;
    }
    let mut depth = 0usize;
    for (i, ch) in suffix.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
                if depth == 0 {
                    return suffix[i + ch.len_utf8()..].trim_start().starts_with('(');
                }
            }
            _ => {}
        }
    }
    false
}

fn insert_contextual_mtd(line: &str, initial: LexState) -> String {
    let words = visible_word_spans(line, initial);
    if words.is_empty() {
        return line.to_string();
    }
    let word = |index: usize| &line[words[index].start..words[index].end];
    let mut index = 0;
    while index < words.len()
        && matches!(
            word(index),
            "pub"
                | "private"
                | "async"
                | "suspend"
                | "suspends"
                | "susp"
                | "⧖"
                | "∂"
                | "critical"
                | "structural"
                | "abstract"
        )
    {
        index += 1;
    }
    if index >= words.len()
        || matches!(
            word(index),
            "fnc" | "fn" | "static" | "constructor" | "let" | "val" | "const" | "final"
        )
    {
        // Existing contextual method and mtd prefixes are distinguished
        // below by the '(' immediately after a true method name.
        return line.to_string();
    }
    // Computed symbol methods are also immediate instance methods, but
    // their declaration begins with '[' rather than an identifier:
    //     pub [Symbol.iterator](): T {}
    // Do not mistake arbitrary array/map expressions for symbol methods.
    if word(index) == "Symbol" {
        if let Some(open) = line[..words[index].start].rfind('[') {
            let prefix = &line[..open];
            let prefix_ok = if index == 0 {
                prefix.trim().is_empty()
            } else {
                plain_word_prefix(prefix, &words[..index])
                    && prefix[words[index - 1].end..].trim().is_empty()
            };
            if prefix_ok {
                if let Some(tail) = line[words[index].end..].strip_prefix('.') {
                    if let Some((name, after)) = tail.split_once(']') {
                        if !name.is_empty()
                            && name.chars().all(is_ident_char)
                            && after.trim_start().starts_with('(')
                        {
                            let mut out = String::with_capacity(line.len() + 4);
                            out.push_str(&line[..open]);
                            out.push_str("mtd ");
                            out.push_str(&line[open..]);
                            return out;
                        }
                    }
                }
            }
        }
    }
    if !plain_word_prefix(line, &words[..=index]) {
        return line.to_string();
    }
    let suffix = line[words[index].end..].trim_start();
    if !suffix.starts_with('(') && !generic_method_parameter_list(suffix) {
        return line.to_string();
    }
    // A default parameter may contain '='; don't mistake that for an
    // assignment outside a method. The direct class/actor scope, plain
    // declaration prefix and name-adjacent '(' / '<' are the admission gate.
    let mut out = String::with_capacity(line.len() + 4);
    out.push_str(&line[..words[index].start]);
    out.push_str("mtd ");
    out.push_str(&line[words[index].start..]);
    out
}

fn canonicalize_export_line(line: &str) -> String {
    let mut out = line.to_string();

    // Scope aliases are syntax-only compatibility spellings. Canonical output
    // always uses brackets and the short package spelling.
    for (from, to) in [
        ("export(package)", "export[pkg]"),
        ("export(pkg)", "export[pkg]"),
        ("export(file)", "export[file]"),
        ("export[package]", "export[pkg]"),
    ] {
        if out.starts_with(from) {
            out.replace_range(..from.len(), to);
            break;
        }
    }

    // Same-Symbol self identity is redundant, not an alias. Collapse only
    // the exact simple form; invalid exports remain for compiler diagnostics.
    let words: Vec<&str> = out.split_whitespace().collect();
    if words.len() == 5
        && words[0] == "export"
        && words[1] == "symbol"
        && words[3] == "as"
        && words[2].starts_with('#')
        && words[4].ends_with(';')
    {
        let rhs = &words[4][..words[4].len() - 1];
        let lhs = words[2];
        let name = lhs.strip_prefix('#').unwrap_or("");
        if lhs == rhs
            && !name.is_empty()
            && name.chars().enumerate().all(|(i, ch)| {
                if i == 0 {
                    ch == '_' || ch.is_ascii_alphabetic()
                } else {
                    ch == '_' || ch.is_ascii_alphanumeric()
                }
            })
        {
            return format!("export symbol {lhs};");
        }
    }

    out
}

/// Bounded pilot: only normalize the negative marker on an unambiguous
/// explicitly introduced named callable. Leave other positions untouched.
fn canonicalize_negative_suspension_header(line: &str, words: &[WordSpan]) -> Option<String> {
    let word = |i: usize| &line[words[i].start..words[i].end];
    let mut i = 0;
    while i < words.len() && matches!(word(i), "pub" | "private" | "static" | "pure") {
        if (0..i).any(|j| word(i) == word(j)) { return None; }
        i += 1;
    }
    if i + 2 >= words.len() || !matches!(word(i), "nos" | "nosusp") ||
        !matches!(word(i + 1), "fnc" | "routine" | "mtd" | "method") ||
        !plain_word_prefix(line, &words[..=i + 2]) {
        return None;
    }
    let name = &words[i + 2];
    let tail = line[name.end..].trim_start();
    if !tail.starts_with('(') && !generic_method_parameter_list(tail) {
        return None;
    }
    let mut out = line.to_owned();
    out.replace_range(words[i].start..words[i].end, "nos");
    Some(out)
}

fn canonicalize_declaration_line(
    line: &str,
    initial: LexState,
    instance_member: bool,
    class_member: bool,
) -> String {
    let words = visible_word_spans(line, initial);
    if words.is_empty() {
        return line.to_string();
    }

    if let Some(colored) = canonicalize_negative_suspension_header(line, &words) {
        return colored;
    }

    if let Some(denotation) = canonicalize_denotation_prefix(line, &words) {
        return denotation;
    }

    (instance_member
        .then(|| canonicalize_instance_method_prefix(line, &words))
        .flatten())
    .or_else(|| {
        class_member
            .then(|| canonicalize_final_const_literal_field(line, &words))
            .flatten()
    })
    .or_else(|| canonicalize_declared_type_only(line, &words))
    .or_else(|| canonicalize_class_declaration(line, &words))
    .or_else(|| canonicalize_defined_interface_or_contract(line, &words))
    .or_else(|| canonicalize_defined_type_alias(line, &words))
    .or_else(|| canonicalize_simple_module_header(line, &words))
    .or_else(|| canonicalize_actor_declaration(line, &words))
    .or_else(|| canonicalize_callable_declaration(line, &words))
    .unwrap_or_else(|| line.to_string())
}

/// Normalize whitespace in the already-ordered contextual denotation prefix.
/// No migration from declare/define, no modifier reordering, and no RHS edits.
/// Package-qualified visibility and multiline/comment-split prefixes are
/// preserved until the compiler's full grammar is available.
fn canonicalize_denotation_prefix(line: &str, words: &[WordSpan]) -> Option<String> {
    let spelling = |i: usize| words.get(i).map(|span| &line[span.start..span.end]);
    if spelling(0) != Some("denote") {
        return None;
    }
    let kind_index = match spelling(1)? {
        "type" => 1,
        "pub" | "private" if spelling(2) == Some("type") => 2,
        _ => return None,
    };
    let name_index = kind_index + 1;
    if words.len() <= name_index || !plain_word_prefix(line, &words[..=name_index]) {
        return None;
    }
    // The next word must be a name, not a misplaced visibility or kind.
    if matches!(spelling(name_index)?, "denote" | "declare" | "define" | "pub" | "private" | "type") {
        return None;
    }
    let prefix = &words[..=name_index];
    let canonical: Vec<&str> = prefix.iter().map(|span| &line[span.start..span.end]).collect();
    Some(rewrite_word_prefix(line, prefix, &canonical))
}

/// Normalize only explicitly declared type-only source headers. The contextual
/// 'declare' token in callable names, strings or comments must remain untouched.
/// Legacy 'define trait/interface/type' source stays valid; this canonicalizer
/// does not silently change a historical declaration's source kind.
fn canonicalize_declared_type_only(line: &str, words: &[WordSpan]) -> Option<String> {
    let is_prefix_word = |word: &str| {
        matches!(
            word,
            "declare" | "pub" | "private" | "type" | "trait" | "interface"
        )
    };
    let prefix_len = words
        .iter()
        .take_while(|span| is_prefix_word(&line[span.start..span.end]))
        .count();
    if prefix_len < 2 || prefix_len >= words.len() {
        return None;
    }
    let prefix = &words[..prefix_len];
    if !plain_word_prefix(line, &words[..=prefix_len]) {
        return None;
    }

    let mut declaration = false;
    let mut visibility: Option<&str> = None;
    let mut kind: Option<&str> = None;
    for span in prefix {
        let word = &line[span.start..span.end];
        match word {
            "declare" if !declaration => declaration = true,
            "pub" | "private" if visibility.is_none() => visibility = Some(word),
            "type" | "trait" | "interface" if kind.is_none() => kind = Some(word),
            _ => return None,
        }
    }
    if !declaration {
        return None;
    }
    let kind = kind?;
    let mut canonical = vec!["declare"];
    if let Some(visibility) = visibility {
        canonical.push(visibility);
    }
    canonical.push(kind);
    Some(rewrite_word_prefix(line, prefix, &canonical))
}

/// Canonical simple, end-delimited module header: `define module M as`.
/// Do not touch qualified/contract headers, brace bodies, comments or strings.
fn canonicalize_simple_module_header(line: &str, words: &[WordSpan]) -> Option<String> {
    if words.len() != 3 || !plain_word_prefix(line, words) {
        return None;
    }
    if &line[words[0].start..words[0].end] != "define"
        || &line[words[1].start..words[1].end] != "module"
    {
        return None;
    }
    let name = &line[words[2].start..words[2].end];
    if name.is_empty() || matches!(name, "as" | "conforms") {
        return None;
    }
    let suffix = &line[words[2].end..];
    if !suffix.trim().is_empty() && !suffix.trim_start().starts_with("//") {
        return None;
    }
    let mut output = String::with_capacity(line.len() + 3);
    output.push_str(&line[..words[2].end]);
    output.push_str(" as");
    output.push_str(suffix);
    Some(output)
}

/// Order only the declaration prefix; never rewrite an alias's target,
/// generic parameters or a legacy type whose identifier is literally `alias`.
fn canonicalize_defined_type_alias(line: &str, words: &[WordSpan]) -> Option<String> {
    let is_prefix = |word: &str| matches!(word, "define" | "pub" | "private" | "type" | "alias");
    let prefix_len = words
        .iter()
        .take_while(|span| is_prefix(&line[span.start..span.end]))
        .count();
    if prefix_len < 3 || prefix_len >= words.len() {
        return None;
    }
    let prefix = &words[..prefix_len];
    // The very next word must be the actual alias name, with no intervening
    // '=' or punctuation. This protects `define type alias = int;`.
    if !plain_word_prefix(line, &words[..=prefix_len]) {
        return None;
    }

    let mut define_seen = false;
    let mut type_seen = false;
    let mut alias_seen = false;
    let mut visibility: Option<&str> = None;
    for span in prefix {
        match &line[span.start..span.end] {
            "define" if !define_seen => define_seen = true,
            "type" if !type_seen => type_seen = true,
            "alias" if type_seen && !alias_seen => alias_seen = true,
            "pub" | "private" if visibility.is_none() => {
                visibility = Some(&line[span.start..span.end])
            }
            _ => return None,
        }
    }
    if !define_seen
        || !type_seen
        || !alias_seen
        || &line[prefix.last()?.start..prefix.last()?.end] != "alias"
    {
        return None;
    }

    let mut canonical = vec!["define"];
    if let Some(visibility) = visibility {
        canonical.push(visibility);
    }
    canonical.extend(["type", "alias"]);
    Some(rewrite_word_prefix(line, prefix, &canonical))
}

// Diagnose only a contextual obsolete introducer, not an identifier named
// method(), a type field, a comment or a nested callable.
fn obsolete_method_introducer(line: &str, initial: LexState) -> bool {
    let words = visible_word_spans(line, initial);
    let mut index = 0;
    while index < words.len()
        && matches!(&line[words[index].start..words[index].end],
            "pub" | "private" | "async" | "suspend" | "suspends" |
            "critical" | "structural" | "abstract")
    {
        index += 1;
    }
    if index + 1 >= words.len()
        || &line[words[index].start..words[index].end] != "method"
        || !plain_word_prefix(line, &words[..=index + 1])
    {
        return false;
    }
    let tail = line[words[index + 1].end..].trim_start();
    tail.starts_with('(') || generic_method_parameter_list(tail)
}

// In a direct nominal method scope, legacy fnc becomes a bare declaration.
// Keep explicit mtd, statics, names, comments and nested bodies unchanged.
fn canonicalize_instance_method_prefix(line: &str, words: &[WordSpan]) -> Option<String> {
    let is_modifier = |word: &str| {
        matches!(
            word,
            "pub"
                | "private"
                | "async"
                | "suspends"
                | "susp"
                | "⧖"
                | "∂"
                | "suspend"
                | "critical"
                | "structural"
                | "abstract"
        )
    };
    let mut prefix_len = 0;
    let mut keyword: Option<&str> = None;
    let mut modifiers: Vec<&str> = Vec::new();
    for span in words {
        let word = &line[span.start..span.end];
        if word == "fnc" {
            if keyword.is_some() {
                // Do not normalize a repeated introducer into a new header.
                let following = line[span.end..].trim_start();
                if following.starts_with('(') || following.starts_with('<') {
                    break;
                }
                return None;
            }
            keyword = Some(word);
        } else if is_modifier(word) {
            if modifiers.contains(&word) {
                return None;
            }
            modifiers.push(word);
        } else {
            break;
        }
        prefix_len += 1;
    }
    if keyword.is_none() || prefix_len >= words.len() {
        return None;
    }
    // No static modifier, comments, punctuation or expressions may appear
    // among the declaration prefix. This also rejects invalid combinations
    // without manufacturing plausible-looking source.
    if !plain_word_prefix(line, &words[..=prefix_len])
        || (modifiers.contains(&"pub") && modifiers.contains(&"private"))
        || modifiers.iter().filter(|&&word| matches!(word, "suspend" | "suspends" | "susp" | "⧖" | "∂")).count() > 1
    {
        return None;
    }
    let name = &words[prefix_len];
    let suffix = line[name.end..].trim_start();
    if !(suffix.starts_with('(') || suffix.starts_with('<')) {
        return None;
    }

    let mut canonical: Vec<&str> = Vec::new();
    for modifier in [
        "pub",
        "private",
        "async",
        "suspend",
        "suspends",
        "susp",
        "⧖",
        "∂",
        "critical",
        "structural",
        "abstract",
    ] {
        if modifiers.contains(&modifier) {
            canonical.push(modifier);
        }
    }
    let mut out = String::with_capacity(line.len());
    out.push_str(&line[..words[0].start]);
    if !canonical.is_empty() {
        out.push_str(&canonical.join(" "));
        out.push(' ');
    }
    out.push_str(&line[name.start..]);
    Some(out)
}

fn canonicalize_class_declaration(line: &str, words: &[WordSpan]) -> Option<String> {
    let is_prefix_word =
        |word: &str| matches!(word, "define" | "class" | "pub" | "private" | "abstract");
    let prefix_len = words
        .iter()
        .take_while(|span| is_prefix_word(&line[span.start..span.end]))
        .count();
    if prefix_len == 0 || prefix_len == words.len() {
        return None;
    }

    let prefix = &words[..prefix_len];
    if !plain_word_prefix(line, prefix) {
        return None;
    }

    let mut saw_define = false;
    let mut visibility: Option<&str> = None;
    let mut is_abstract = false;
    let mut saw_class = false;

    for span in prefix {
        match &line[span.start..span.end] {
            "define" if !saw_define => saw_define = true,
            "pub" | "private" if visibility.is_none() => {
                visibility = Some(&line[span.start..span.end])
            }
            "abstract" if !is_abstract => is_abstract = true,
            "class" if !saw_class => saw_class = true,
            _ => return None,
        }
    }

    if !saw_define || !saw_class {
        return None;
    }

    let mut canonical = vec!["define"];
    if let Some(visibility) = visibility {
        canonical.push(visibility);
    }
    if is_abstract {
        canonical.push("abstract");
    }
    canonical.push("class");

    Some(rewrite_word_prefix(line, prefix, &canonical))
}

fn canonicalize_defined_interface_or_contract(line: &str, words: &[WordSpan]) -> Option<String> {
    let is_prefix_word = |word: &str| {
        matches!(
            word,
            "define" | "interface" | "contract" | "pub" | "private" | "static"
        )
    };
    let prefix_len = words
        .iter()
        .take_while(|span| is_prefix_word(&line[span.start..span.end]))
        .count();
    if prefix_len == 0 || prefix_len == words.len() {
        return None;
    }

    let prefix = &words[..prefix_len];
    if !plain_word_prefix(line, prefix) {
        return None;
    }

    let mut saw_define = false;
    let mut visibility: Option<&str> = None;
    let mut is_static = false;
    let mut kind: Option<&str> = None;

    for span in prefix {
        match &line[span.start..span.end] {
            "define" if !saw_define => saw_define = true,
            "pub" | "private" if visibility.is_none() => {
                visibility = Some(&line[span.start..span.end])
            }
            "static" if !is_static => is_static = true,
            "interface" | "contract" if kind.is_none() => kind = Some(&line[span.start..span.end]),
            _ => return None,
        }
    }

    let kind = kind?;
    if !saw_define || (is_static && kind != "contract") {
        return None;
    }

    let mut canonical = vec!["define"];
    if let Some(visibility) = visibility {
        canonical.push(visibility);
    }
    if is_static {
        canonical.push("static");
    }
    canonical.push(kind);

    Some(rewrite_word_prefix(line, prefix, &canonical))
}

fn canonicalize_actor_declaration(line: &str, words: &[WordSpan]) -> Option<String> {
    let is_prefix_word = |word: &str| {
        matches!(
            word,
            "pub"
                | "private"
                | "static"
                | "async"
                | "generator"
                | "nlex"
                | "pure"
                | "trap"
                | "structural"
                | "abstract"
                | "shared"
                | "untrusted"
                | "actor"
                | "isoactor"
                | "fnc"
                | "routine"
        )
    };

    let prefix_len = words
        .iter()
        .take_while(|span| is_prefix_word(&line[span.start..span.end]))
        .count();
    if prefix_len == 0 || prefix_len == words.len() {
        return None;
    }

    let prefix = &words[..prefix_len];
    if !plain_word_prefix(line, prefix) {
        return None;
    }

    // "fnc generator(...)" names an ordinary callable "generator". The same
    // contextual word is a generator modifier only when another callable name
    // follows it (or when the starred prepass has rewritten gen*/generator*).
    for (index, span) in prefix.iter().enumerate() {
        if &line[span.start..span.end] != "generator" {
            continue;
        }
        let kind_before = prefix[..index]
            .iter()
            .any(|part| matches!(&line[part.start..part.end], "fnc" | "routine"));
        if kind_before && line[span.end..].trim_start().starts_with('(') {
            return None;
        }
    }

    let mut visibility: Option<&str> = None;
    let mut is_static = false;
    let mut is_async = false;
    let mut is_generator = false;
    let mut is_nlex = false;
    let mut is_pure = false;
    let mut is_trap = false;
    let mut is_structural = false;
    let mut is_abstract = false;
    let mut actor_mode: Option<&str> = None;
    let mut actor_marker: Option<&str> = None;
    let mut kind: Option<&str> = None;

    for span in prefix {
        let word = &line[span.start..span.end];
        let duplicate = match word {
            "pub" | "private" => {
                if visibility.is_some() {
                    true
                } else {
                    visibility = Some(word);
                    false
                }
            }
            "static" => set_once(&mut is_static),
            "async" => set_once(&mut is_async),
            "generator" => set_once(&mut is_generator),
            "nlex" => set_once(&mut is_nlex),
            "pure" => set_once(&mut is_pure),
            "trap" => set_once(&mut is_trap),
            "structural" => set_once(&mut is_structural),
            "abstract" => set_once(&mut is_abstract),
            "shared" | "untrusted" => {
                if actor_mode.is_some() {
                    true
                } else {
                    actor_mode = Some(word);
                    false
                }
            }
            "actor" | "isoactor" => {
                if actor_marker.is_some() {
                    true
                } else {
                    actor_marker = Some(word);
                    false
                }
            }
            "fnc" | "routine" => {
                if kind.is_some() {
                    true
                } else {
                    kind = Some(word);
                    false
                }
            }
            _ => true,
        };
        if duplicate {
            return None;
        }
    }

    let actor_marker = actor_marker?;
    let mut canonical = Vec::new();
    if let Some(visibility) = visibility {
        canonical.push(visibility);
    }
    if is_static {
        canonical.push("static");
    }
    if is_async {
        canonical.push("async");
    }
    if is_generator {
        canonical.push("generator");
    }
    if is_nlex {
        canonical.push("nlex");
    }
    if is_pure {
        canonical.push("pure");
    }
    if is_trap {
        canonical.push("trap");
    }
    if is_structural {
        canonical.push("structural");
    }
    if is_abstract {
        canonical.push("abstract");
    }
    if let Some(actor_mode) = actor_mode {
        canonical.push(actor_mode);
    }
    canonical.push(actor_marker);
    if let Some(kind) = kind {
        canonical.push(kind);
    }

    Some(rewrite_word_prefix(line, prefix, &canonical))
}

fn canonicalize_callable_declaration(line: &str, words: &[WordSpan]) -> Option<String> {
    let is_prefix_word = |word: &str| {
        matches!(
            word,
            "pub"
                | "private"
                | "static"
                | "async"
                | "suspend"
                | "suspends"
                | "susp"
                | "⧖"
                | "∂"
                | "generator"
                | "nlex"
                | "pure"
                | "trap"
                | "structural"
                | "abstract"
                | "quantum"
                | "fnc"
                | "routine"
        )
    };

    let prefix_len = words
        .iter()
        .take_while(|span| is_prefix_word(&line[span.start..span.end]))
        .count();
    if prefix_len == 0 || prefix_len == words.len() {
        return None;
    }

    let prefix = &words[..prefix_len];
    if !plain_word_prefix(line, prefix) {
        return None;
    }

    // A contextual modifier immediately followed by the parameter list is
    // the callable name, not another declaration modifier.
    for (index, span) in prefix.iter().enumerate() {
        if &line[span.start..span.end] == "generator"
            && prefix[..index]
                .iter()
                .any(|part| matches!(&line[part.start..part.end], "fnc" | "routine"))
            && line[span.end..].trim_start().starts_with('(')
        {
            return None;
        }
    }

    let mut visibility: Option<&str> = None;
    let mut is_static = false;
    let mut is_async = false;
    let mut is_suspends = false;
    // `suspend` aliases `suspends` in the Java grammar, but LLVM admits a
    // top-level `suspend fnc` as a distinct cooperative-loop form and rejects
    // `suspends fnc`. Keep the author's spelling; reorder only.
    let mut suspends_word = "suspends";
    let mut is_generator = false;
    let mut is_nlex = false;
    let mut is_pure = false;
    let mut is_trap = false;
    let mut is_structural = false;
    let mut is_abstract = false;
    let mut is_quantum = false;
    let mut kind: Option<&str> = None;

    for span in prefix {
        let word = &line[span.start..span.end];
        let duplicate = match word {
            "pub" | "private" => {
                if visibility.is_some() {
                    true
                } else {
                    visibility = Some(word);
                    false
                }
            }
            "static" => set_once(&mut is_static),
            "async" => set_once(&mut is_async),
            "suspend" | "suspends" | "susp" | "⧖" | "∂" => {
                suspends_word = word;
                set_once(&mut is_suspends)
            }
            "generator" => set_once(&mut is_generator),
            "nlex" => set_once(&mut is_nlex),
            "pure" => set_once(&mut is_pure),
            "trap" => set_once(&mut is_trap),
            "structural" => set_once(&mut is_structural),
            "abstract" => set_once(&mut is_abstract),
            "quantum" => set_once(&mut is_quantum),
            "fnc" | "routine" => {
                if kind.is_some() {
                    true
                } else {
                    kind = Some(word);
                    false
                }
            }
            _ => true,
        };
        if duplicate {
            return None;
        }
    }

    let kind = kind?;
    // Preserve invalid effect combinations for compiler diagnostics.
    if is_async && is_suspends {
        return None;
    }

    // The compiler currently admits quantum only on fnc/static fnc. Keep
    // unsupported combinations untouched so semantic diagnostics remain the
    // compiler's job rather than being obscured by formatter normalization.
    if is_quantum && kind != "fnc" {
        return None;
    }

    let mut canonical = Vec::new();
    if let Some(visibility) = visibility {
        canonical.push(visibility);
    }
    if is_quantum {
        canonical.push("quantum");
    }
    if is_static {
        canonical.push("static");
    }
    if is_async {
        canonical.push("async");
    }
    if is_suspends {
        canonical.push(suspends_word);
    }
    if is_generator {
        canonical.push("generator");
    }
    if is_nlex {
        canonical.push("nlex");
    }
    if is_pure {
        canonical.push("pure");
    }
    if is_trap {
        canonical.push("trap");
    }
    if is_structural {
        canonical.push("structural");
    }
    if is_abstract {
        canonical.push("abstract");
    }
    canonical.push(kind);

    Some(rewrite_word_prefix(line, prefix, &canonical))
}

/// Code text with comments blanked and every literal (including its quotes)
/// replaced by `x`, so a trailing string is never mistaken for an operator.
fn code_with_literal_placeholders(line: &str, initial: LexState) -> String {
    let mut state = initial;
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if state.block_comment > 0 {
            if c == '/' && next == Some('*') {
                state.block_comment += 1;
                i += 2;
            } else if c == '*' && next == Some('/') {
                state.block_comment -= 1;
                i += 2;
            } else {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        if let Some(quote) = state.quote {
            if state.escape {
                state.escape = false;
            } else if c == '\\' {
                state.escape = true;
            } else if c == quote {
                state.quote = None;
            }
            out.push('x');
            i += 1;
            continue;
        }
        if c == '/' && next == Some('/') {
            break;
        }
        if c == '/' && next == Some('*') {
            state.block_comment = 1;
            i += 2;
            out.push(' ');
            continue;
        }
        if matches!(c, '"' | '\'' | '`') {
            state.quote = Some(c);
            out.push('x');
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// A visible line ending with a binary operator continues onto the next line.
fn ends_with_continuation_operator(structural: &str) -> bool {
    let line = structural.trim_end();
    for op in ["&&", "||", "|>", "==", "!=", ":="] {
        if line.ends_with(op) {
            return true;
        }
    }
    if line.ends_with("->") || line.ends_with("=>") || line.ends_with("++") || line.ends_with("--")
    {
        return false;
    }
    // Contextual bang spellings are aliases of the corresponding pipeline
    // words. Treat a contiguous, whole-word "pipe!" / "rpipe!" at the end
    // of a visible line as a continuation without rewriting its spelling.
    if let Some(prefix) = line.strip_suffix('!') {
        let word_start = prefix
            .char_indices()
            .rev()
            .find(|&(_, c)| !is_ident_char(c))
            .map_or(0, |(at, c)| at + c.len_utf8());
        if matches!(&prefix[word_start..], "pipe" | "rpipe") {
            return true;
        }
    }
    let mut chars = line.chars().rev();
    let Some(last) = chars.next() else {
        return false;
    };
    let before = chars.next();
    match last {
        // Require a preceding space so `gen*`, `int?` or `a/` paths inside
        // other syntax are not mistaken for an operator.
        '+' | '-' | '*' | '/' | '%' | '?' | '=' => before.is_some_and(char::is_whitespace),
        '.' => before.is_some_and(|c| is_ident_char(c) || c == ')' || c == ']'),
        _ => {
            // Advance past the boundary character by its UTF-8 width; a
            // non-ASCII boundary (e.g. `eq中`) must not split a code point.
            let word_start = line
                .char_indices()
                .rev()
                .find(|&(_, c)| !is_ident_char(c))
                .map_or(0, |(at, c)| at + c.len_utf8());
            matches!(&line[word_start..], "and" | "or" | "pipe" | "rpipe")
        }
    }
}

// Only whole contextual pipeline words may begin a continuation. A
// non-word immediately after the contiguous bang is required, so identifiers
// such as pipe!suffix or rpipe!suffix do not receive operator indentation.
fn starts_pipeline_keyword(line: &str, word: &str) -> bool {
    if !starts_word(line, word) {
        return false;
    }
    let suffix = &line[word.len()..];
    let Some(after_bang) = suffix.strip_prefix('!') else {
        return true;
    };
    !after_bang.starts_with('!')
        && after_bang
            .chars()
            .next()
            .is_none_or(|c| !is_ident_char(c))
}

/// A visible line beginning with a binary operator continues the previous one.
fn starts_with_continuation_operator(structural: &str) -> bool {
    let line = structural.trim_start();
    line.starts_with("&&")
        || line.starts_with("||")
        || line.starts_with("|>")
        || (line.starts_with('.') && !line.starts_with(".."))
        || starts_word(line, "and")
        || starts_word(line, "or")
        || starts_pipeline_keyword(line, "pipe")
        || starts_pipeline_keyword(line, "rpipe")
}

fn set_once(value: &mut bool) -> bool {
    if *value {
        true
    } else {
        *value = true;
        false
    }
}

fn plain_word_prefix(line: &str, words: &[WordSpan]) -> bool {
    let Some(first) = words.first() else {
        return false;
    };
    if !line[..first.start].trim().is_empty() {
        return false;
    }
    words
        .windows(2)
        .all(|pair| line[pair[0].end..pair[1].start].trim().is_empty())
}

fn rewrite_word_prefix(line: &str, words: &[WordSpan], canonical: &[&str]) -> String {
    let first = words.first().expect("non-empty declaration prefix");
    let last = words.last().expect("non-empty declaration prefix");
    let mut result = String::with_capacity(line.len());
    result.push_str(&line[..first.start]);
    result.push_str(&canonical.join(" "));
    result.push_str(&line[last.end..]);
    result
}

fn define_kind(line: &str) -> Option<DefineKind> {
    // Bare, end-delimited actor declarations are legal without 'define'.
    // Keep this narrow: actor callables (actor fnc) must never open a frame.
    let header: Vec<&str> = line.split_whitespace().collect();
    if header.last() == Some(&"as") {
        if let Some(actor_index) = header
            .iter()
            .position(|word| matches!(*word, "actor" | "isoactor"))
        {
            if actor_index + 3 == header.len()
                && header[..actor_index]
                    .iter()
                    .all(|word| matches!(*word, "pub" | "private" | "shared" | "untrusted"))
            {
                return Some(DefineKind::Actor);
            }
        }
    }
    // Java also admits a bare actor header without the trailing `as`
    // (`pub actor Echo`), closed by `end`. Require exactly modifiers, the
    // actor keyword and one name so expressions like `actor.gc()` never match.
    if let Some(actor_index) = header
        .iter()
        .position(|word| matches!(*word, "actor" | "isoactor"))
    {
        if actor_index + 2 == header.len()
            && header[..actor_index]
                .iter()
                .all(|word| matches!(*word, "pub" | "private" | "shared" | "untrusted"))
            && header[actor_index + 1]
                .chars()
                .all(|c| is_ident_char(c) || matches!(c, '<' | '>' | ','))
        {
            return Some(DefineKind::Actor);
        }
    }
    // Type-only 'declare' creates no executable value, but an interface or
    // trait with an end-delimited body still needs a formatting block frame.
    // A transparent alias (`declare type ... = ...;`) has no closing 'end'.
    if let Some(rest) = line.strip_prefix("declare ") {
        let mut words = rest.split_whitespace();
        let first = words.next()?;
        let kind = if matches!(first, "pub" | "private") {
            words.next()?
        } else {
            first
        };
        return match kind {
            "interface" => Some(DefineKind::Interface),
            "trait" => Some(DefineKind::Trait),
            _ => None,
        };
    }

    let mut words = line.split_whitespace().peekable();
    // Compatibility order `pub define trait ...` is accepted by Java; only
    // some kinds are reordered to `define pub ...`, so tolerate either.
    if words
        .next_if(|word| matches!(*word, "pub" | "private"))
        .is_some()
        && words.peek() != Some(&"define")
    {
        return None;
    }
    if words.next()? != "define" {
        return None;
    }

    for word in words {
        match word {
            "pub" | "private" | "abstract" | "shared" | "untrusted" | "static" => continue,
            "module" => return Some(DefineKind::Module),
            "class" => return Some(DefineKind::Class),
            "actor" | "isoactor" => return Some(DefineKind::Actor),
            "protocol" => return Some(DefineKind::Protocol),
            "interface" => return Some(DefineKind::Interface),
            "contract" => return Some(DefineKind::Contract),
            "trait" => return Some(DefineKind::Trait),
            "struct" => return Some(DefineKind::Struct),
            _ => return Some(DefineKind::Other),
        }
    }
    Some(DefineKind::Other)
}

fn brace_container_kind(line: &str) -> Option<BraceKind> {
    let prefix = line.split('{').next()?;
    let words: Vec<&str> = prefix
        .split(|c: char| !is_ident_char(c))
        .filter(|word| !word.is_empty())
        .collect();
    if words.contains(&"interface") {
        Some(BraceKind::Interface)
    } else if words.contains(&"contract") {
        Some(BraceKind::Contract)
    } else if words.contains(&"trait") {
        Some(BraceKind::Trait)
    } else if words.contains(&"class") {
        Some(BraceKind::Class)
    } else if words.contains(&"module") {
        Some(BraceKind::Module)
    } else if words.contains(&"struct") {
        Some(BraceKind::Struct)
    } else if words.contains(&"actor") {
        Some(BraceKind::Actor)
    } else {
        None
    }
}

fn end_delimited_callable_allowed(defines: &[DefineFrame], braces: &[BraceFrame]) -> bool {
    let mut newest: Option<(usize, bool)> = None;

    for frame in defines {
        let allowed = matches!(
            frame.kind,
            DefineKind::Module | DefineKind::Class | DefineKind::Actor
        );
        if newest.is_none_or(|(order, _)| frame.order > order) {
            newest = Some((frame.order, allowed));
        }
    }
    for frame in braces {
        let allowed = matches!(
            frame.kind,
            BraceKind::Module | BraceKind::Class | BraceKind::Actor
        );
        if newest.is_none_or(|(order, _)| frame.order > order) {
            newest = Some((frame.order, allowed));
        }
    }

    newest.map(|(_, allowed)| allowed).unwrap_or(true)
}

/// Restrict initializer rewriting to direct class members and a visible
/// typed header. No source-body or comment token is rewritten by guesswork.
fn canonicalize_initialize_header(
    line: &str,
    initial: LexState,
    line_no: usize,
) -> Result<String, FormatError> {
    // Constructor visibility prefixes are part of the class-member
    // declaration and must not prevent canonicalizing its return/body marker.
    // Never rewrite ordinary methods merely containing the word initialize.
    let header = line.trim_start();
    let header = header
        .strip_prefix("pub ")
        .or_else(|| header.strip_prefix("private "))
        .unwrap_or(header);
    if !starts_word(header, "initialize") {
        return Ok(line.to_string());
    }
    let canonical = canonicalize_callable_arrow(line, "->", initial);
    let line = canonical.as_str();
    let Some(close) = callable_parameter_close(line, line.len(), initial) else {
        return Ok(canonical);
    };
    let delimiter = visible_double_colon_span(line, close, initial);
    // A visible 'as' before the body delimiter is an invalid initializer
    // separator. 'as' inside the body may instead be a valid if-binding or
    // checked cast, including compact single-line initializer bodies.
    let invalid_as_separator = visible_word_spans(line, initial).into_iter().any(|span| {
        span.start > close
            && &line[span.start..span.end] == "as"
            && header_tail_is_complete_type(&line[close + 1..span.start])
            && delimiter.is_none_or(|marker| span.start < marker.start)
    });
    if invalid_as_separator {
        return Err(FormatError::new(
            line_no,
            "initialize bodies cannot use 'as'; use '-> void ::' or a braced body",
        ));
    }
    let Some(next_close) = callable_parameter_close(&canonical, canonical.len(), initial) else {
        return Ok(canonical);
    };
    let suffix = &canonical[next_close + 1..];
    // Preserve comments instead of moving a body marker through them.
    if contains_visible_comment(suffix, LexState::default()) {
        return Ok(canonical);
    }
    if suffix.trim() == "-> void" {
        return Ok(format!("{canonical} ::"));
    }
    Ok(canonical)
}

fn is_end_delimited_callable_header(structural: &str, instance_member: bool) -> bool {
    let line = structural.trim();
    // A static fnc *inside a class* is still a legitimate :: callable.
    // Do not relax the ban for top-level static declarations, nor treat an
    // arbitrary static member as a callable frame without an exact marker.
    let static_class_function = instance_member
        && contains_word(line, "static")
        && contains_word(line, "fnc")
        && line.ends_with("::");
    if line.ends_with(';')
        || contains_word(line, "actor")
        || contains_word(line, "isoactor")
        || (contains_word(line, "static") && !static_class_function)
        || contains_word(line, "abstract")
        || starts_word(line, "constructor")
    {
        return false;
    }
    // An out-of-line 'mtd (receiver) method(args) -> Type' has two
    // parenthesized groups. The first is the receiver, not the callable
    // parameters. Only accept a visible mtd introducer, never a stray 'mtd'
    // appearing inside a parameter, return type, string, or ordinary call.
    let without_visibility = line
        .strip_prefix("pub ")
        .or_else(|| line.strip_prefix("private "))
        .unwrap_or(line)
        .trim_start();
    // Inside a class, mtd is a normal single-parameter-list instance method.
    // Only free-standing mtd declarations have the separate receiver group.
    let out_of_line_mtd = !instance_member && starts_word(without_visibility, "mtd");
    let standalone =
        contains_word(line, "fnc") || contains_word(line, "routine") || out_of_line_mtd;
    // Bare class and actor methods have no 'fnc' introducer. Requiring an
    // explicit '::' avoids misclassifying a field, call or incomplete header.
    if !line.contains('(')
        || (!standalone && !instance_member)
        || (instance_member && !line.ends_with("::"))
    {
        return false;
    }
    let close = if out_of_line_mtd {
        let Some(receiver_close) = first_parameter_bounds(line, line.len(), LexState::default()).map(|(_, close)| close)
        else {
            return false;
        };
        let after_receiver = &line[receiver_close + 1..];
        let Some((method_open, method_close)) =
            callable_parameter_bounds(after_receiver, after_receiver.len(), LexState::default())
        else {
            return false;
        };
        let method_name = after_receiver[..method_open].trim();
        if !method_name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
            || !method_name.chars().all(is_ident_char)
        {
            return false;
        }
        receiver_close + 1 + method_close
    } else {
        let Some(close) = callable_parameter_close(line, line.len(), LexState::default()) else {
            return false;
        };
        close
    };
    let header_tail = line[close + 1..].trim();
    if !header_tail.starts_with("->") {
        return false;
    }
    // A record/struct return type may itself contain balanced braces. Such
    // braces are part of the type, not the beginning of an executable body.
    // Strip only an optional final body separator before checking the type.
    // Actual braced bodies leave extra tokens and must not be classified as
    // end-delimited callable headers.
    if line.contains('{') {
        let type_tail = header_tail
            .strip_suffix("::")
            .or_else(|| header_tail.strip_suffix(" as"))
            .unwrap_or(header_tail)
            .trim_end();
        return header_tail_is_complete_type(type_tail);
    }
    true
}

fn is_multiline_end_delimited_callable_close(structural: &str) -> bool {
    let trimmed = structural.trim_start();
    let Some(after_close) = trimmed.strip_prefix(')') else {
        return false;
    };
    let tail = after_close.trim_start();
    !tail.contains('{') && !tail.ends_with(';') && tail.starts_with("->")
}

fn is_callable_body_header(structural: &str, signature_context: bool) -> bool {
    if !structural.contains('{') || !structural.contains('(') {
        return false;
    }
    let lower = structural.trim_start();
    // The first parenthesis of a named typed binding belongs to its type,
    // not the initializer callable. Preserve type-level arrows. Require
    // whitespace after a binding qualifier so a method named final() still
    // receives ordinary executable arrow normalization.
    let binding_head = lower
        .strip_prefix("pub ")
        .or_else(|| lower.strip_prefix("private "))
        .unwrap_or(lower);
    if ["const", "let", "val", "final"].iter().any(|keyword| {
        binding_head
            .strip_prefix(keyword)
            .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    }) {
        return false;
    }
    for kw in [
        "if", "for", "while", "switch", "match", "catch", "recover", "defer", "when", "case",
        "default",
    ] {
        if starts_word(lower, kw) {
            return false;
        }
    }
    if lower.starts_with("obj{") || lower.starts_with("arr[") {
        return false;
    }
    if contains_word(lower, "fnc") || contains_word(lower, "routine") {
        return true;
    }
    // Methods omit `fnc`. A braced callable inside interface/trait is a default
    // implementation and therefore still uses executable `->` syntax.
    if signature_context
        || structural.contains("self")
        || structural.contains(") ->")
        || structural.contains("): ")
        || structural.contains(") =>")
    {
        return true;
    }
    // Class/actor method shape, including `[Symbol.iterator]()`.
    let prefix = lower.split('(').next().unwrap_or("").trim();
    !prefix.contains('=') && !prefix.contains('.') && !prefix.ends_with("new")
}

fn is_callable_signature(structural: &str, signature_context: bool) -> bool {
    signature_context
        && structural.trim_end().ends_with(';')
        && structural.contains('(')
        && !structural.contains('{')
}

fn contains_word(line: &str, word: &str) -> bool {
    line.split(|c: char| !is_ident_char(c))
        .any(|part| part == word)
}

fn canonicalize_callable_arrow(line: &str, desired: &str, initial: LexState) -> String {
    let Some(close_paren) = callable_parameter_close(line, line.len(), initial) else {
        return line.to_string();
    };
    // Braces within parameter types are not the callable's body delimiter.
    let after_parameters = close_paren + 1;
    let body_at = first_visible_char_index(&line[after_parameters..], '{', LexState::default())
        .map(|index| after_parameters + index)
        .or_else(|| line.rfind(';'))
        .unwrap_or(line.len());
    let tail = &line[close_paren + 1..body_at];
    let trimmed = tail.trim_start();
    let leading_ws = tail.len() - trimmed.len();
    let sep_len = if trimmed.starts_with("=>") || trimmed.starts_with("->") {
        2
    } else if trimmed.starts_with(':') {
        1
    } else {
        return line.to_string();
    };

    let absolute = close_paren + 1 + leading_ws;
    let before = line[..absolute].trim_end();
    // `:` attaches to the parameter list (`f(): int`); arrows are spaced.
    let desired = if desired == ":" {
        ":".to_string()
    } else {
        format!(" {desired}")
    };
    if line[body_at..].starts_with('{') {
        // Compact `):int{` source still gets one space before the body brace.
        let return_type = line[absolute + sep_len..body_at].trim();
        if !return_type.is_empty() {
            let body = &line[body_at..];
            return format!("{before}{desired} {return_type} {body}");
        }
    }
    let after = line[absolute + sep_len..].trim_start();
    format!("{before}{desired} {after}")
}

fn canonicalize_callable_parameter_order(line: &str, initial: LexState) -> String {
    let Some((open, close)) = callable_parameter_bounds(line, line.len(), initial) else {
        return line.to_string();
    };

    let parameters = &line[open + 1..close];
    if parameters.trim().is_empty() || contains_visible_comment(parameters, LexState::default()) {
        return line.to_string();
    }

    let Some(parts) = split_top_level_parameters(parameters) else {
        return line.to_string();
    };

    let mut changed = false;
    let mut canonical = Vec::with_capacity(parts.len());
    for part in parts {
        let trimmed = part.trim();
        if let Some(rewritten) = canonicalize_name_first_parameter(trimmed) {
            changed = true;
            canonical.push(rewritten);
        } else {
            canonical.push(trimmed.to_string());
        }
    }

    if !changed {
        return line.to_string();
    }

    let mut result = String::with_capacity(line.len());
    result.push_str(&line[..open + 1]);
    result.push_str(&canonical.join(", "));
    result.push_str(&line[close..]);
    result
}

fn collapse_multiline_explicit_callable_headers(source: &str) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut output = Vec::with_capacity(lines.len());
    let mut index = 0usize;
    let mut lex = LexState::default();

    while index < lines.len() {
        let first = lines[index];
        let initial = lex;
        let mut first_lex = initial;
        let first_structural: String = scan_visible(first, &mut first_lex).into_iter().collect();
        let explicit_callable =
            contains_word(&first_structural, "fnc") || contains_word(&first_structural, "routine");
        let method_candidate = looks_like_multiline_method_header_start(&first_structural);
        let has_unclosed_parameters = (explicit_callable || method_candidate)
            && first_structural.contains('(')
            && !first_structural.trim_end().ends_with('(')
            && callable_parameter_bounds(first, first.len(), initial).is_none()
            && first_structural.chars().filter(|&ch| ch == '(').count()
                > first_structural.chars().filter(|&ch| ch == ')').count();
        let comment_sensitive = contains_visible_comment(first, initial);

        if !has_unclosed_parameters || comment_sensitive {
            output.push(first.to_string());
            lex = first_lex;
            index += 1;
            continue;
        }

        let mut joined = first.trim_end().to_string();
        let mut joined_lex = first_lex;
        let mut cursor = index + 1;
        let mut complete = None;
        let mut unsafe_to_join = false;
        while cursor < lines.len() {
            let next = lines[cursor];
            let next_initial = joined_lex;
            let mut next_lex = next_initial;
            let _ = scan_visible(next, &mut next_lex);
            if contains_visible_comment(next, next_initial) || next.trim().is_empty() {
                unsafe_to_join = true;
                break;
            }

            joined.push(' ');
            joined.push_str(next.trim());
            joined_lex = next_lex;
            if callable_parameter_bounds(&joined, joined.len(), initial).is_some() {
                complete = Some(cursor);
                break;
            }
            cursor += 1;
        }

        let declaration_complete = explicit_callable || has_callable_declaration_suffix(&joined);
        if let Some(last) = complete.filter(|_| !unsafe_to_join && declaration_complete) {
            output.push(joined);
            lex = joined_lex;
            index = last + 1;
        } else {
            output.push(first.to_string());
            lex = first_lex;
            index += 1;
        }
    }

    output.join("\n")
}

fn looks_like_multiline_method_header_start(structural: &str) -> bool {
    let trimmed = structural.trim_start();
    for keyword in [
        "if", "for", "while", "switch", "match", "catch", "recover", "defer", "when", "case",
        "default", "return", "let", "const", "val", "await", "spawn",
    ] {
        if starts_word(trimmed, keyword) {
            return false;
        }
    }

    let prefix = trimmed.split('(').next().unwrap_or("").trim();
    !prefix.is_empty() && !prefix.contains('=') && !prefix.contains('.') && !prefix.ends_with("new")
}

fn has_callable_declaration_suffix(line: &str) -> bool {
    let Some((_, close)) = callable_parameter_bounds(line, line.len(), LexState::default()) else {
        return false;
    };
    let tail = line[close + 1..].trim_start();
    tail.starts_with(':')
        || tail.starts_with("->")
        || tail.starts_with("=>")
        || tail.starts_with('{')
}

fn wrap_callable_parameter_list(line: &str, initial: LexState) -> Option<Vec<(usize, String)>> {
    let (open, close) = callable_parameter_bounds(line, line.len(), initial)?;
    let parameters = &line[open + 1..close];
    if parameters.trim().is_empty() || contains_visible_comment(parameters, LexState::default()) {
        return None;
    }

    let parts = split_top_level_parameters(parameters)?;
    if parts.iter().any(|part| part.trim().is_empty()) {
        return None;
    }

    let should_wrap = if parts.len() >= 4 {
        true
    } else if parts.len() >= 3 {
        let names: Vec<Option<&str>> = parts
            .iter()
            .map(|part| callable_parameter_name(part.trim()))
            .collect();
        let has_underscore_heavy_name = names
            .iter()
            .flatten()
            .any(|name| name.chars().filter(|&ch| ch == '_').count() >= 2);
        let total_name_columns = names
            .iter()
            .flatten()
            .map(|name| name.chars().count())
            .sum::<usize>();
        has_underscore_heavy_name || (names.iter().all(Option::is_some) && total_name_columns > 60)
    } else {
        false
    };

    if !should_wrap {
        return None;
    }

    let mut lines = Vec::with_capacity(parts.len() + 2);
    lines.push((0, line[..open + 1].trim_end().to_string()));
    for (index, part) in parts.iter().enumerate() {
        let comma = if index + 1 == parts.len() { "" } else { "," };
        lines.push((1, format!("{}{}", part.trim(), comma)));
    }
    lines.push((0, line[close..].trim_start().to_string()));
    Some(lines)
}

fn callable_parameter_name(parameter: &str) -> Option<&str> {
    let binding = parameter_binding_prefix(parameter)?;
    let trimmed = binding.trim_end();

    if let Some(colon) = top_level_parameter_colon(trimmed) {
        let legacy_name = trimmed[..colon].trim();
        let mut chars = legacy_name.chars();
        if chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && chars.all(is_ident_char)
        {
            return Some(legacy_name);
        }
    }

    let end = trimmed.len();
    let start = trimmed
        .char_indices()
        .rev()
        .take_while(|(_, ch)| is_ident_char(*ch))
        .map(|(index, _)| index)
        .last()
        .unwrap_or(end);
    if start == end {
        return None;
    }

    let name = &trimmed[start..end];
    let first = name.chars().next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }

    let prefix = trimmed[..start].trim_end();
    if prefix.is_empty() {
        return None;
    }
    Some(name)
}

fn top_level_parameter_colon(parameter: &str) -> Option<usize> {
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut angle = 0usize;
    let mut quote: Option<char> = None;
    let mut escape = false;

    for (index, ch) in parameter.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            quote = Some(ch);
            continue;
        }

        match ch {
            '(' => paren += 1,
            ')' => paren = paren.checked_sub(1)?,
            '[' => bracket += 1,
            ']' => bracket = bracket.checked_sub(1)?,
            '{' => brace += 1,
            '}' => brace = brace.checked_sub(1)?,
            '<' => angle += 1,
            '>' => angle = angle.checked_sub(1)?,
            ':' if paren == 0 && bracket == 0 && brace == 0 && angle == 0 => return Some(index),
            _ => {}
        }
    }
    None
}

fn parameter_binding_prefix(parameter: &str) -> Option<&str> {
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut angle = 0usize;
    let mut quote: Option<char> = None;
    let mut escape = false;

    for (index, ch) in parameter.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            quote = Some(ch);
            continue;
        }

        match ch {
            '(' => paren += 1,
            ')' => paren = paren.checked_sub(1)?,
            '[' => bracket += 1,
            ']' => bracket = bracket.checked_sub(1)?,
            '{' => brace += 1,
            '}' => brace = brace.checked_sub(1)?,
            '<' => angle += 1,
            '>' => angle = angle.checked_sub(1)?,
            '=' if paren == 0 && bracket == 0 && brace == 0 && angle == 0 => {
                return Some(&parameter[..index]);
            }
            _ => {}
        }
    }

    if quote.is_some() || paren != 0 || bracket != 0 || brace != 0 || angle != 0 {
        return None;
    }
    Some(parameter)
}

fn canonicalize_pipe_lambda_parameter_order(line: &str, initial: LexState) -> String {
    let Some(open) = first_visible_char_index(line, '|', initial) else {
        return line.to_string();
    };
    let prefix = line[..open].trim_end();
    if !(prefix.is_empty()
        || prefix.ends_with('=')
        || prefix.ends_with('(')
        || prefix.ends_with("nlex")
        || prefix.ends_with("return"))
    {
        return line.to_string();
    }
    // The first pipe inside a typed parameter may be a union separator.
    // Only a visible pipe followed by the executable arrow closes the lambda.
    let mut search = open + 1;
    let close = loop {
        let Some(relative) = first_visible_char_index(&line[search..], '|', LexState::default())
        else {
            return line.to_string();
        };
        let candidate = search + relative;
        let suffix = line[candidate + 1..].trim_start();
        // A colon-annotated return type sits between the closing pipe and
        // the body arrow: |name: T| : void -> { ... }. Accept only a
        // bounded, comment-free type spelling here; do not mistake an OR
        // operator or a malformed colon suffix for a lambda header.
        let colon_result = suffix.strip_prefix(':').and_then(|after_colon| {
            let (ty, _) = after_colon.split_once("->")?;
            let ty = ty.trim();
            (!ty.is_empty() && ty.chars().all(|ch| {
                ch.is_ascii_alphanumeric()
                    || ch.is_ascii_whitespace()
                    || matches!(ch, '_' | '.' | '<' | '>' | ',' | '?' | '[' | ']')
            })).then_some(())
        }).is_some();
        if suffix.starts_with("->") || colon_result {
            break candidate;
        }
        search = candidate + 1;
    };
    let parameters = &line[open + 1..close];
    if parameters.contains("//") || parameters.contains("/*") {
        return line.to_string();
    }
    let Some(parts) = split_top_level_parameters(parameters) else {
        return line.to_string();
    };
    let mut changed = false;
    let mut canonical = Vec::with_capacity(parts.len());
    for part in parts {
        let part = part.trim();
        if let Some(typed) = canonicalize_name_first_parameter(part) {
            changed = true;
            canonical.push(typed);
        } else {
            canonical.push(part.to_string());
        }
    }
    if !changed {
        return line.to_string();
    }
    format!(
        "{}{}{}",
        &line[..open + 1],
        canonical.join(", "),
        &line[close..]
    )
}

fn split_top_level_parameters(parameters: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut angle = 0usize;
    let mut quote: Option<char> = None;
    let mut escape = false;

    for (index, ch) in parameters.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            quote = Some(ch);
            continue;
        }

        match ch {
            '(' => paren += 1,
            ')' => paren = paren.checked_sub(1)?,
            '[' => bracket += 1,
            ']' => bracket = bracket.checked_sub(1)?,
            '{' => brace += 1,
            '}' => brace = brace.checked_sub(1)?,
            '<' => angle += 1,
            '>' => angle = angle.checked_sub(1)?,
            ',' if paren == 0 && bracket == 0 && brace == 0 && angle == 0 => {
                parts.push(&parameters[start..index]);
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }

    if quote.is_some() || paren != 0 || bracket != 0 || brace != 0 || angle != 0 {
        return None;
    }

    parts.push(&parameters[start..]);
    Some(parts)
}

fn canonicalize_name_first_parameter(parameter: &str) -> Option<String> {
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut angle = 0usize;
    let mut quote: Option<char> = None;
    let mut escape = false;
    let mut colon = None;

    for (index, ch) in parameter.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            quote = Some(ch);
            continue;
        }

        match ch {
            '(' => paren += 1,
            ')' => paren = paren.checked_sub(1)?,
            '[' => bracket += 1,
            ']' => bracket = bracket.checked_sub(1)?,
            '{' => brace += 1,
            '}' => brace = brace.checked_sub(1)?,
            '<' => angle += 1,
            '>' => angle = angle.checked_sub(1)?,
            ':' if paren == 0 && bracket == 0 && brace == 0 && angle == 0 && colon.is_some() => {
                return None;
            }
            ':' if paren == 0 && bracket == 0 && brace == 0 && angle == 0 => {
                colon = Some(index);
            }
            _ => {}
        }
    }

    let colon = colon?;
    let name = parameter[..colon].trim();
    let ty = parameter[colon + 1..].trim();

    let mut chars = name.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(is_ident_char)
        || ty.is_empty()
        || ty.contains('=')
    {
        return None;
    }

    Some(format!("{ty} {name}"))
}

// Out-of-line methods have a receiver group before the ordinary parameter
// group. Only an explicit leading mtd header selects that second group.
fn explicit_receiver_method(line: &str, initial: LexState) -> bool {
    let words = visible_word_spans(line, initial);
    let mut iter = words.iter();
    let Some(mut span) = iter.next() else { return false; };
    if matches!(&line[span.start..span.end], "pub" | "private") {
        let Some(next) = iter.next() else { return false; };
        span = next;
    }
    &line[span.start..span.end] == "mtd"
        && line[span.end..].trim_start().starts_with('(')
}

fn callable_parameter_bounds(
    line: &str,
    limit: usize,
    initial: LexState,
) -> Option<(usize, usize)> {
    let first = first_parameter_bounds(line, limit, initial)?;
    if !explicit_receiver_method(&line[..limit], initial) {
        return Some(first);
    }
    let offset = first.1 + 1;
    let rest = &line[offset..limit];
    let (open, close) = first_parameter_bounds(rest, rest.len(), LexState::default())?;
    // The receiver is followed by the actual method name, not another
    // arbitrary parenthesized expression. Preserve the receiver verbatim.
    let name = rest[..open].trim();
    if !name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') || !name.chars().all(is_ident_char) {
        return None;
    }
    Some((offset + open, offset + close))
}

fn first_parameter_bounds(
    line: &str,
    limit: usize,
    initial: LexState,
) -> Option<(usize, usize)> {
    let chars: Vec<(usize, char)> = line[..limit].char_indices().collect();
    let mut state = initial;
    let mut depth = 0usize;
    let mut open = None;
    let mut i = 0usize;

    while i < chars.len() {
        let (index, ch) = chars[i];
        let next = chars.get(i + 1).map(|(_, c)| *c);

        if state.block_comment > 0 {
            // AttoLang block comments nest (Java Lexer and LLVM agree).
            if ch == '/' && next == Some('*') {
                state.block_comment += 1;
                i += 2;
                continue;
            }
            if ch == '*' && next == Some('/') {
                state.block_comment -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if let Some(q) = state.quote {
            if state.escape {
                state.escape = false;
            } else if ch == '\\' {
                state.escape = true;
            } else if ch == q {
                state.quote = None;
            }
            i += 1;
            continue;
        }

        if ch == '/' && next == Some('/') {
            break;
        }
        if ch == '/' && next == Some('*') {
            state.block_comment = 1;
            i += 2;
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            state.quote = Some(ch);
            i += 1;
            continue;
        }

        match ch {
            '(' => {
                if depth == 0 {
                    open = Some(index);
                }
                depth += 1;
            }
            ')' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    return Some((open?, index));
                }
            }
            _ => {}
        }
        i += 1;
    }

    None
}

fn callable_parameter_close(line: &str, limit: usize, initial: LexState) -> Option<usize> {
    callable_parameter_bounds(line, limit, initial).map(|(_, close)| close)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WordSpan {
    start: usize,
    end: usize,
}

/// Quote the static lexical key in the narrow, inferred declaration form
/// `const name = name := value`. Do not treat a call argument, record field,
/// typed declaration, or name-derived binding as this production. The RHS
/// and its evaluation order are unchanged. Only plain ASCII identifiers
/// are rewritten; unsupported spellings and comments between tokens stay
/// untouched rather than guessing the compiler's lexical interpretation.
fn canonicalize_same_name_const_pair(line: &str, initial: LexState) -> String {
    if initial.block_comment > 0 || initial.quote.is_some() {
        return line.to_owned();
    }
    let words = visible_word_spans(line, initial);
    let [decl, binder, key, ..] = words.as_slice() else {
        return line.to_owned();
    };
    let name = &line[binder.start..binder.end];
    if &line[decl.start..decl.end] != "const"
        || !plain_word_prefix(line, &words[..2])
        || line[decl.end..binder.start].is_empty()
        || line[binder.end..key.start].trim() != "="
        || &line[key.start..key.end] != name
        || !line[key.end..].trim_start().starts_with(":=")
        || !name.bytes().next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return line.to_owned();
    }
    let mut result = line.to_owned();
    result.replace_range(key.start..key.end, &format!("\"{name}\""));
    result
}

fn canonicalize_conditional_line(line: &str, initial: LexState) -> String {
    let words = visible_word_spans(line, initial);
    if words.is_empty() {
        return line.to_string();
    }

    let word = |span: WordSpan| &line[span.start..span.end];
    let first = word(words[0]);

    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    let conditional = if first == "if" {
        true
    } else if first == "elseif" {
        replacements.push((words[0].start, words[0].end, "elif".to_string()));
        true
    } else if first == "elif" {
        true
    } else if first == "else" && words.get(1).is_some_and(|span| word(*span) == "if") {
        replacements.push((words[0].start, words[1].end, "elif".to_string()));
        true
    } else {
        false
    };

    if !conditional {
        return line.to_string();
    }

    // Braced conditionals do not use then/do. We still canonicalize branch
    // aliases above so all source converges on "elif".
    if first_visible_char_index(line, '{', initial).is_none() {
        if let Some(last) = words.last().copied() {
            let last_word = word(last);
            if last_word == "do" || last_word == "then" {
                let prefix = &line[..last.start];
                let before = prefix.trim_end();
                // The branch introducer is syntactic. A semicolon immediately
                // before then/do is legacy punctuation, not a statement end.
                // Preserve an explicit conditional separator while
                // normalizing whitespace without changing the branch category.
                let has_separator = before.ends_with(';');
                let replacement_start = if has_separator {
                    before.trim_end_matches(';').trim_end().len()
                } else {
                    before.len()
                };
                let replacement = if has_separator {
                    format!("; {last_word}")
                } else {
                    format!(" {last_word}")
                };
                replacements.push((replacement_start, last.end, replacement));
            }
        }
    }

    if replacements.is_empty() {
        return line.to_string();
    }

    replacements.sort_by_key(|(start, _, _)| *start);
    for pair in replacements.windows(2) {
        debug_assert!(
            pair[0].1 <= pair[1].0,
            "conditional rewrites must not overlap"
        );
    }

    let mut result = line.to_string();
    for (start, end, replacement) in replacements.into_iter().rev() {
        result.replace_range(start..end, &replacement);
    }
    result
}

fn canonicalize_forever_loop_line(line: &str, initial: LexState) -> String {
    let words = visible_word_spans(line, initial);
    let Some(first) = words.first().copied() else {
        return line.to_string();
    };
    if &line[first.start..first.end] != "for" {
        return line.to_string();
    }

    // Decide from visible syntax, not raw bytes, so comments cannot trick the
    // formatter into rewriting a conventional or iterator for-loop.
    let mut state = initial;
    let visible: String = scan_visible(line, &mut state).into_iter().collect();
    let trimmed = visible.trim_start();
    if !starts_word(trimmed, "for") {
        return line.to_string();
    }
    let rest = trimmed["for".len()..].trim_start();
    let bare_braced = rest.starts_with('{');
    let bare_keyword = starts_word(rest, "do") && rest["do".len()..].trim().is_empty();
    if !bare_braced && !bare_keyword {
        return line.to_string();
    }

    let mut result = line.to_string();
    result.replace_range(first.start..first.end, "loop");
    result
}

/// True when `line` begins a generator declaration in any accepted spelling:
/// bare `gen*`/`generator*`, `fnc gen*`, or the legacy `generator fnc|routine`
/// prefix. A callable literally named `generator` (`fnc generator(...)`) is
/// not a generator header.
fn is_generator_declaration_header(line: &str, initial: LexState) -> bool {
    let words = visible_word_spans(line, initial);
    let is_modifier_word = |word: &str| {
        matches!(
            word,
            "pub"
                | "private"
                | "static"
                | "async"
                | "suspend"
                | "suspends"
                | "susp"
                | "⧖"
                | "∂"
                | "generator"
                | "gen"
                | "nlex"
                | "pure"
                | "trap"
                | "structural"
                | "abstract"
                | "quantum"
                | "fnc"
                | "routine"
        )
    };
    let is_callable_kind = |word: &str| matches!(word, "fnc" | "routine");
    if words
        .first()
        .is_none_or(|first| !line[..first.start].trim().is_empty())
    {
        return false;
    }
    for (index, span) in words.iter().enumerate() {
        let word = &line[span.start..span.end];
        if !is_modifier_word(word) {
            return false;
        }
        if !matches!(word, "gen" | "generator") {
            continue;
        }
        let next_start = words.get(index + 1).map_or(line.len(), |part| part.start);
        let gap = &line[span.end..next_start];
        if gap.trim() == "*" {
            return words.get(index + 1).is_some();
        }
        if word == "generator" && gap.trim().is_empty() {
            let kind_after = words
                .get(index + 1)
                .is_some_and(|next| is_callable_kind(&line[next.start..next.end]));
            if kind_after {
                return true;
            }
        }
        return false;
    }
    false
}

fn starts_pipe_lambda_expression(line: &str) -> bool {
    let trimmed = line.trim_start();
    starts_word(trimmed, "nlex") && trimmed["nlex".len()..].trim_start().starts_with('|')
        || trimmed.starts_with('|')
}

fn opens_multiline_expression_body_pipe_lambda(line: &str) -> bool {
    if ends_statement(line) {
        return false;
    }
    let Some(arrow) = line.rfind("->") else {
        return false;
    };
    let before = &line[..arrow];
    if before.chars().filter(|c| *c == '|').count() < 2 {
        return false;
    }

    // The compiler's lexical rule is exact: only an immediate expression-level
    // '{' after the arrow selects the statement-block lambda form. Everything
    // else is an expression body and therefore needs the outer statement's
    // explicit semicolon.
    !line[arrow + 2..].trim_start().starts_with('{')
}

fn canonicalize_rt_cooperate_line(line: &str, initial: LexState) -> String {
    let words = visible_word_spans(line, initial);
    if words.len() < 2 {
        return line.to_string();
    }

    let first = &line[words[0].start..words[0].end];
    let second = &line[words[1].start..words[1].end];
    if first != "rt" || second != "yield" {
        return line.to_string();
    }

    // Rewrite only the runtime namespace operation token. Generator
    // `yield value` remains untouched, as do strings/comments containing
    // the compatibility spelling.
    let mut result = line.to_string();
    result.replace_range(words[1].start..words[1].end, "cooperate");
    result
}

fn visible_word_spans(line: &str, initial: LexState) -> Vec<WordSpan> {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut words = Vec::new();
    let mut state = initial;
    let mut i = 0usize;

    while i < chars.len() {
        let (start, c) = chars[i];
        let next = chars.get(i + 1).map(|(_, c)| *c);

        if state.block_comment > 0 {
            // AttoLang block comments nest (Java Lexer and LLVM agree).
            if c == '/' && next == Some('*') {
                state.block_comment += 1;
                i += 2;
                continue;
            }
            if c == '*' && next == Some('/') {
                state.block_comment -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if let Some(q) = state.quote {
            if state.escape {
                state.escape = false;
            } else if c == '\\' {
                state.escape = true;
            } else if c == q {
                state.quote = None;
            }
            i += 1;
            continue;
        }

        if c == '/' && next == Some('/') {
            break;
        }
        if c == '/' && next == Some('*') {
            state.block_comment = 1;
            i += 2;
            continue;
        }
        if matches!(c, '"' | '\'' | '`') {
            state.quote = Some(c);
            i += 1;
            continue;
        }

        if matches!(c, '⧖' | '∂') {
            words.push(WordSpan { start, end: start + c.len_utf8() });
            i += 1;
            continue;
        }

        if is_ident_char(c) {
            let mut end = start + c.len_utf8();
            i += 1;
            while i < chars.len() && is_ident_char(chars[i].1) {
                end = chars[i].0 + chars[i].1.len_utf8();
                i += 1;
            }
            words.push(WordSpan { start, end });
            continue;
        }

        i += 1;
    }

    words
}

fn opens_conditional_block(line: &str) -> bool {
    let t = line.trim_end();
    (starts_word(t.trim_start(), "if")
        || t.trim_start().strip_prefix("do ").is_some_and(|rest| starts_word(rest.trim_start(), "if")))
        && (t.ends_with(" then")
            || t.ends_with("; then")
            || t.ends_with(" do")
            || t.ends_with("; do"))
}

fn opens_do_block(line: &str) -> bool {
    let t = line.trim_end();
    (t.ends_with(" do") || t.ends_with("; do")) && !starts_word(t.trim_start(), "done")
}

/// Canonicalize only single-quoted # Symbols; normal strings/comments remain
/// byte-for-byte unchanged. The Oreslang lexer accepts both quote styles,
/// but the formatter renders the Symbol's decoded name with double quotes.
///
/// This is deliberately a source-aware pass, not a global quote replacement:
/// it tracks nested block comments, line comments, strings and backtick literals.
fn canonicalize_hash_symbol_quotes(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut result = String::with_capacity(source.len());
    let mut index = 0usize;
    let mut block_depth = 0usize;
    let mut quote: Option<u8> = None;
    while index < bytes.len() {
        let byte = bytes[index];
        let next = bytes.get(index + 1).copied();
        if block_depth > 0 {
            if byte == b'/' && next == Some(b'*') {
                block_depth += 1;
                result.push_str("/*");
                index += 2;
                continue;
            }
            if byte == b'*' && next == Some(b'/') {
                block_depth -= 1;
                result.push_str("*/");
                index += 2;
                continue;
            }
        } else if let Some(delimiter) = quote {
            if byte == b'\\' && next.is_some() {
                // A quoted escape may be followed by a multibyte Unicode
                // scalar. Never slice UTF-8 at an arbitrary byte index.
                let escaped = source[index + 1..].chars().next().expect("valid UTF-8");
                result.push('\\');
                result.push(escaped);
                index += 1 + escaped.len_utf8();
                continue;
            }
            if byte == delimiter {
                quote = None;
            }
        } else {
            if byte == b'/' && next == Some(b'/') {
                if let Some(end) = source[index..].find('\n') {
                    result.push_str(&source[index..index + end + 1]);
                    index += end + 1;
                } else {
                    result.push_str(&source[index..]);
                    break;
                }
                continue;
            }
            if byte == b'/' && next == Some(b'*') {
                block_depth = 1;
                result.push_str("/*");
                index += 2;
                continue;
            }
            if byte == b'#' && next == Some(b'\'') {
                if let Some((end, canonical)) = canonicalize_single_quoted_symbol(source, index) {
                    result.push_str(&canonical);
                    index = end;
                    continue;
                }
            }
            if matches!(byte, b'\'' | b'"' | b'`') {
                quote = Some(byte);
            }
        }
        let ch = source[index..].chars().next().expect("valid UTF-8");
        result.push(ch);
        index += ch.len_utf8();
    }
    result
}

/// Return the byte index after the closing quote and its equivalent
/// double-quoted hash Symbol. Malformed escapes stay unchanged for the
/// compiler's normal diagnostics, rather than being silently repaired.
fn canonicalize_single_quoted_symbol(source: &str, start: usize) -> Option<(usize, String)> {
    let mut result = String::from("#\"");
    let mut chars = source[start + 2..].char_indices();
    while let Some((offset, ch)) = chars.next() {
        match ch {
            '\'' => {
                result.push('"');
                return Some((start + 2 + offset + 1, result));
            }
            '\n' | '\r' => return None,
            '"' => result.push_str("\\\""),
            '\\' => {
                let (_, escaped) = chars.next()?;
                match escaped {
                    '\'' => result.push('\''),
                    '"' => result.push_str("\\\""),
                    '\\' => result.push_str("\\\\"),
                    'n' | 'r' | 't' => {
                        result.push('\\');
                        result.push(escaped);
                    }
                    'u' => {
                        result.push_str("\\u");
                        for _ in 0..4 {
                            let (_, hex) = chars.next()?;
                            if !hex.is_ascii_hexdigit() {
                                return None;
                            }
                            result.push(hex);
                        }
                    }
                    _ => return None,
                }
            }
            _ => result.push(ch),
        }
    }
    None
}

/// Rewrite only adjacent, lexically visible ownership prefix operators.
/// Normal identifier calls, comments, strings and comparison '!' operators
/// remain opaque. This is source canonicalization, not a borrow checker.
fn canonicalize_ownership_aliases_line(line: &str, initial: LexState) -> String {
    fn whitespace_only(text: &str) -> bool {
        text.chars().all(char::is_whitespace)
    }
    fn verb(text: &str) -> bool {
        matches!(text, "copy" | "take" | "borrow" | "share")
    }

    let words = visible_word_spans(line, initial);
    let mut rewrites: Vec<(usize, usize, &'static str)> = Vec::new();
    let word = |n: usize| &line[words[n].start..words[n].end];
    let mut i = 0usize;
    while i < words.len() {
        // Only the complete spaced contextual spelling is canonicalized.
        // Bare move, symbols, inequality and malformed mixed rt move forms
        // are not aliases.
        if word(i) == "move" && !line[..words[i].start].ends_with('#')
            && !(i > 0 && word(i - 1) == "rt"
                && whitespace_only(&line[words[i - 1].end..words[i].start]))
            && line[words[i].end..].strip_prefix('!')
                .is_some_and(|tail| tail.chars().next().is_some_and(char::is_whitespace))
        {
            rewrites.push((words[i].start, words[i].end + 1, "take!"));
            i += 1;
            continue;
        }
        if word(i) == "rt" && !line[..words[i].start].ends_with('#') && i + 1 < words.len()
            && whitespace_only(&line[words[i].end..words[i + 1].start])
        {
            let (end, replacement, consumed) = if i + 2 < words.len()
                && word(i + 1) == "mut" && word(i + 2) == "borrow"
                && whitespace_only(&line[words[i + 1].end..words[i + 2].start])
            {
                (words[i + 2].end, Some("borrow! mut"), 3)
            } else if i + 2 < words.len()
                && word(i + 1) == "borrow" && word(i + 2) == "mut"
                && whitespace_only(&line[words[i + 1].end..words[i + 2].start])
            {
                (words[i + 2].end, Some("borrow! mut"), 3)
            } else if verb(word(i + 1)) {
                let op = match word(i + 1) {
                    "copy" => "copy!",
                    "take" => "take!",
                    "borrow" => "borrow!",
                    "share" => "share!",
                    _ => unreachable!(),
                };
                (words[i + 1].end, Some(op), 2)
            } else {
                (0, None, 0)
            };
            if let Some(replacement) = replacement {
                // The qualifier follows the attached bang. Keep a separating
                // space when the legacy operand is adjacent (e.g. rt mut borrow(foo)).
                let replacement = if replacement == "borrow! mut"
                    && !line[end..].chars().next().is_some_and(char::is_whitespace)
                {
                    "borrow! mut "
                } else {
                    replacement
                };
                // A legacy marker with no expression operand must not be
                // fabricated into a valid operation. The compiler diagnoses it.
                let tail = line[end..].trim_start();
                // An adjacent 'rt copy!foo' is a malformed mixed spelling;
                // do not manufacture copy!!foo. But 'rt copy !foo' is a
                // legitimate ownership operation on logical negation and
                // must canonicalize to 'copy! !foo'.
                if !tail.is_empty() && !line[end..].starts_with('!')
                    && !tail.starts_with(';') && !tail.starts_with('}') {
                    rewrites.push((words[i].start, end, replacement));
                    i += consumed;
                    continue;
                }
            }
        }
        // A canonical borrow! mut qualifier belongs to the preceding borrow.
        // Do not treat it as the start of a new legacy mut borrow! prefix.
        // Skip the qualifier as a unit so nested canonical loans are stable.
        if word(i) == "borrow" && i + 1 < words.len() && word(i + 1) == "mut"
            && line[words[i].end..words[i + 1].start].strip_prefix('!')
                .is_some_and(|gap| !gap.is_empty() && whitespace_only(gap))
        {
            i += 2;
            continue;
        }
        // Older mutable-borrow prefix remains accepted but must never survive
        // canonical formatting. Rewriting requires visible words, whitespace
        // between mut/borrow, and borrow immediately adjacent to its bang.
        if word(i) == "mut" && !line[..words[i].start].ends_with('#') && i + 1 < words.len()
            && word(i + 1) == "borrow"
            && whitespace_only(&line[words[i].end..words[i + 1].start])
            && line[words[i + 1].end..].starts_with('!')
        {
            let end = words[i + 1].end + 1;
            let suffix = &line[end..];
            let tail = suffix.trim_start();
            let is_eq = suffix.starts_with("eq") &&
                suffix[2..].chars().next().is_none_or(|c|
                    !(c.is_alphabetic() || c.is_ascii_digit() || c == '_'));
            if !tail.is_empty() && !tail.starts_with(';') && !tail.starts_with('}')
                && !tail.starts_with("//") && !tail.starts_with("/*")
                && !suffix.starts_with('=') && !is_eq
            {
                let replacement = if suffix.chars().next().is_some_and(char::is_whitespace) {
                    "borrow! mut"
                } else {
                    "borrow! mut "
                };
                rewrites.push((words[i].start, end, replacement));
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    // Each reverse replace_range would shift an entire suffix. Dense prefix
    // chains could therefore turn a linear formatting pass into quadratic
    // work. Emit one monotonic forward stream instead.
    let mut result = String::with_capacity(line.len() + rewrites.len());
    let mut cursor = 0usize;
    for (start, end, replacement) in rewrites {
        result.push_str(&line[cursor..start]);
        result.push_str(replacement);
        cursor = end;
    }
    result.push_str(&line[cursor..]);
    // Normalize both compact and already-spaced forms to exactly one ASCII
    // space after '!'. The verb and bang must be adjacent. Comments and
    // strings never become candidate words; leave comments after '!' intact.
    let words = visible_word_spans(&result, initial);
    let mut inserts = Vec::new();
    for span in words {
        let name = &result[span.start..span.end];
        if !verb(name) || result[..span.start].ends_with('#') || !result[span.end..].starts_with('!') {
            continue;
        }
        let at = span.end + if name == "copy" && result[span.end..].starts_with("!!") { 2 } else { 1 };
        let suffix = &result[at..];
        if suffix.starts_with('=') || (suffix.starts_with("eq")
            // Java accepts BMP Unicode letters in identifiers; an ASCII
            // word-boundary test would incorrectly treat copy!eqé as !eq.
            // LLVM's currently ASCII-only identifier admission is tracked
            // separately in spec S-22; formatting must not corrupt Java ASTs.
            && suffix[2..].chars().next().is_none_or(|c|
                !(c.is_alphabetic() || c.is_ascii_digit() || c == '_'))) {
            continue;
        }
        let spaces = suffix.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
        let rest = &suffix[spaces..];
        if rest.is_empty() || rest.starts_with(';') || rest.starts_with('}')
            || rest.starts_with("//") || rest.starts_with("/*") {
            continue;
        }
        inserts.push((at, at + spaces));
    }
    let mut normalized = String::with_capacity(result.len() + inserts.len());
    let mut cursor = 0usize;
    for (start, end) in inserts {
        normalized.push_str(&result[cursor..start]);
        normalized.push(' ');
        cursor = end;
    }
    normalized.push_str(&result[cursor..]);

    // A mutable loan may have a parenthesized operand with no source gap
    // after its distinct 'mut' keyword: borrow!mut(value). Preserve the
    // parentheses and insert the canonical separator without touching
    // ordinary identifiers such as mutfoo or text inside comments/quotes.
    let mut qualifier_parens = Vec::new();
    for span in visible_word_spans(&normalized, initial) {
        if &normalized[span.start..span.end] == "borrow"
            && !normalized[..span.start].ends_with('#')
            && normalized[span.end..].starts_with("! mut(")
        {
            qualifier_parens.push(span.end + "! mut".len());
        }
    }
    if qualifier_parens.is_empty() {
        return normalized;
    }
    let mut formatted = String::with_capacity(normalized.len() + qualifier_parens.len());
    let mut cursor = 0usize;
    for at in qualifier_parens {
        formatted.push_str(&normalized[cursor..at]);
        formatted.push(' ');
        cursor = at;
    }
    formatted.push_str(&normalized[cursor..]);
    formatted
}

fn reject_pointer_style_ownership_syntax(source: &str) -> Result<(), FormatError> {
    let mut lex = LexState::default();
    for (index, line) in source.lines().enumerate() {
        let line_start = lex;
        let visible: String = scan_visible(line, &mut lex).into_iter().collect();
        // Keep literals as placeholders: `x == "id" && y` must not compact to
        // `==&&` and be mistaken for a unary `=&` borrow.
        let compact: String = code_with_literal_placeholders(line, line_start)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let words = visible_word_spans(&visible, LexState::default());
        let word = |span: WordSpan| &visible[span.start..span.end];

        for pair in words.windows(2) {
            if word(pair[0]) != "rt" {
                continue;
            }
            let message = match word(pair[1]) {
                "ref" => Some("rt ref is not Oreslang source syntax"),
                "deref" => Some("rt deref is not Oreslang source syntax"),
                "unref" => Some("rt unref is not Oreslang source syntax"),
                "raw" => Some("rt raw is not Oreslang source syntax"),
                _ => None,
            };
            if let Some(message) = message {
                return Err(FormatError::new(index + 1, message));
            }
        }

        for span in &words {
            let name = word(*span);
            if matches!(name, "Pointer" | "RawPointer")
                && visible[span.end..].trim_start().starts_with('<')
            {
                return Err(FormatError::new(
                    index + 1,
                    if name == "Pointer" {
                        "Pointer<T> is not Oreslang source syntax"
                    } else {
                        "RawPointer<T> is not Oreslang source syntax"
                    },
                ));
            }
        }

        // '& mut' is always a legacy pointer/borrow spelling, but an identifier
        // such as 'mutator' after binary '&' must remain legal.
        for (byte, _) in visible.match_indices('&') {
            let tail = visible[byte + 1..].trim_start();
            if let Some(rest) = tail.strip_prefix("mut") {
                let boundary = rest
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
                if boundary {
                    return Err(FormatError::new(
                        index + 1,
                        "&mut is not Oreslang borrow syntax",
                    ));
                }
            }
        }

        // Only the return keyword starts an operand here. Identifiers ending
        // in "return" may still be ordinary binary-operator operands.
        for span in &words {
            if word(*span) == "return" {
                let tail = visible[span.end..].trim_start();
                if tail.starts_with('&') || tail.starts_with('*') {
                    return Err(FormatError::new(
                        index + 1,
                        "unary pointer syntax is not valid Oreslang",
                    ));
                }
            }
        }

        // Reject unary address/dereference spellings at common expression and
        // type starts without confusing ordinary binary '&' or '*'.
        for (needle, message) in [
            ("=&", "unary & address/borrow syntax is not valid Oreslang"),
            ("(&", "unary & address/borrow syntax is not valid Oreslang"),
            (",&", "unary & address/borrow syntax is not valid Oreslang"),
            (":&", "unary & address/borrow syntax is not valid Oreslang"),
            ("->&", "unary & address/borrow syntax is not valid Oreslang"),
            ("[&", "unary & address/borrow syntax is not valid Oreslang"),
            ("{&", "unary & address/borrow syntax is not valid Oreslang"),
            ("=>&", "unary & address/borrow syntax is not valid Oreslang"),
            ("=*", "unary * dereference syntax is not valid Oreslang"),
            ("(*", "unary * dereference syntax is not valid Oreslang"),
            (",*", "unary * dereference syntax is not valid Oreslang"),
            (":*", "unary * dereference syntax is not valid Oreslang"),
            ("->*", "unary * dereference syntax is not valid Oreslang"),
            ("[*", "unary * dereference syntax is not valid Oreslang"),
            ("{*", "unary * dereference syntax is not valid Oreslang"),
            ("=>*", "unary * dereference syntax is not valid Oreslang"),
        ] {
            if compact.contains(needle) {
                return Err(FormatError::new(index + 1, message));
            }
        }
    }
    Ok(())
}

fn reject_multiline_literals(source: &str) -> Result<(), FormatError> {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut state = LexState::default();

    for (index, line) in lines.iter().enumerate() {
        let logical = line.strip_suffix('\r').unwrap_or(line);
        let mut next = state;
        scan_visible(logical, &mut next);

        if index + 1 < lines.len() && next.quote.is_some() {
            return Err(FormatError::new(
                index + 1,
                "multiline string/template literals are not formatted yet; refusing to change literal bytes",
            ));
        }

        state = next;
    }

    Ok(())
}

fn first_visible_char_index(line: &str, needle: char, initial: LexState) -> Option<usize> {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut state = initial;
    let mut i = 0usize;

    while i < chars.len() {
        let (byte_index, c) = chars[i];
        let next = chars.get(i + 1).map(|(_, c)| *c);

        if state.block_comment > 0 {
            // AttoLang block comments nest (Java Lexer and LLVM agree).
            if c == '/' && next == Some('*') {
                state.block_comment += 1;
                i += 2;
                continue;
            }
            if c == '*' && next == Some('/') {
                state.block_comment -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if let Some(q) = state.quote {
            if state.escape {
                state.escape = false;
            } else if c == '\\' {
                state.escape = true;
            } else if c == q {
                state.quote = None;
            }
            i += 1;
            continue;
        }

        if c == '/' && next == Some('/') {
            return None;
        }
        if c == '/' && next == Some('*') {
            state.block_comment = 1;
            i += 2;
            continue;
        }
        if matches!(c, '"' | '\'' | '`') {
            state.quote = Some(c);
            i += 1;
            continue;
        }
        if c == needle {
            return Some(byte_index);
        }

        i += 1;
    }

    None
}

// Detect genuine line comments without matching text in strings or blocks.
fn contains_visible_comment(line: &str, initial: LexState) -> bool {
    if initial.block_comment > 0 {
        return true;
    }

    let mut state = initial;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        let next = chars.peek().copied();
        if state.block_comment > 0 {
            // AttoLang block comments nest (Java Lexer and LLVM agree).
            if ch == '/' && next == Some('*') {
                state.block_comment += 1;
                chars.next();
                continue;
            }
            if ch == '*' && next == Some('/') {
                state.block_comment -= 1;
                chars.next();
            }
            continue;
        }
        if let Some(quote) = state.quote {
            if state.escape {
                state.escape = false;
            } else if ch == '\\' {
                state.escape = true;
            } else if ch == quote {
                state.quote = None;
            }
            continue;
        }
        if ch == '/' && matches!(next, Some('/' | '*')) {
            return true;
        }
        if matches!(ch, '"' | '\'' | '`') {
            state.quote = Some(ch);
        }
    }
    false
}

fn has_line_comment(line: &str, initial: LexState) -> bool {
    let mut state = initial;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        let next = chars.peek().copied();
        if state.block_comment > 0 {
            // AttoLang block comments nest (Java Lexer and LLVM agree).
            if ch == '/' && next == Some('*') {
                state.block_comment += 1;
                chars.next();
                continue;
            }
            if ch == '*' && next == Some('/') {
                state.block_comment -= 1;
                chars.next();
            }
            continue;
        }
        if let Some(quote) = state.quote {
            if state.escape {
                state.escape = false;
            } else if ch == '\\' {
                state.escape = true;
            } else if ch == quote {
                state.quote = None;
            }
            continue;
        }
        if ch == '/' && next == Some('/') {
            return true;
        }
        if ch == '/' && next == Some('*') {
            state.block_comment = 1;
            chars.next();
            continue;
        }
        if ch == '"' || ch == '\'' || ch == '\u{60}' {
            state.quote = Some(ch);
        }
    }
    false
}

fn scan_visible(line: &str, state: &mut LexState) -> Vec<char> {
    let chars: Vec<char> = line.chars().collect();
    let mut visible = Vec::new();
    let mut i = 0usize;

    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();

        if state.block_comment > 0 {
            // AttoLang block comments nest (Java Lexer and LLVM agree).
            if c == '/' && next == Some('*') {
                state.block_comment += 1;
                i += 2;
                continue;
            }
            if c == '*' && next == Some('/') {
                state.block_comment -= 1;
                if state.block_comment == 0 {
                    visible.push(' ');
                }
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if let Some(q) = state.quote {
            if state.escape {
                state.escape = false;
            } else if c == '\\' {
                state.escape = true;
            } else if c == q {
                state.quote = None;
            }
            i += 1;
            continue;
        }

        if c == '/' && next == Some('/') {
            break;
        }
        if c == '/' && next == Some('*') {
            visible.push(' ');
            state.block_comment = 1;
            i += 2;
            continue;
        }
        if matches!(c, '"' | '\'' | '`') {
            visible.push(' ');
            state.quote = Some(c);
            i += 1;
            continue;
        }

        visible.push(c);
        i += 1;
    }

    visible
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonicalizes_rt_yield_without_touching_generator_yield_or_literals() {
        let src = r#"fnc generator* values(): Iterator<int> {
  rt yield;
  rt yield();
  yield 1;
  yield* values();
  stdio.stdout.write("rt yield");
  // rt yield
  return;
}
"#;

        let got = format_source(src).unwrap();
        // Generator headers are preserved: Java and LLVM currently admit
        // disjoint generator spellings, so no rewrite is safe for both.
        assert!(got.contains("fnc generator* values(): Iterator<int>"));
        assert!(got.contains("rt cooperate;"));
        assert!(got.contains("rt cooperate();"));
        assert!(got.contains("yield 1;"));
        assert!(got.contains("yield* values();"));
        assert!(got.contains("\"rt yield\""));
        assert!(got.contains("// rt yield"));
        assert!(!got.contains("  rt yield;"));
        assert!(!got.contains("  rt yield();"));
    }

    #[test]
    fn canonicalizes_declaration_modifier_order() {
        let src = r#"pub define class X as {
}

class pub define Y as
end

define class pub abstract Z as {
}

fnc pub async foo() {
}

pure nlex async pub fnc bar() {
}

fnc nlex pure async pub baz() {
}

fnc structural static pub helper() {
}

static fnc quantum pub qsolve() {
}

fnc structural signature() => String;

actor pub fnc untrusted async worker() {
}

fnc pub actor untrusted async worker_after_fnc() {
}

routine shared pub actor async worker_routine_after_kind() {
}

actor shared pub Account {
}

interface pub define Api {
}

define contract pub Contract {
}
"#;

        let got = format_source(src).unwrap();
        assert!(got.contains("define pub class X as {"));
        assert!(got.contains("define pub class Y as"));
        assert!(got.contains("define pub abstract class Z as {"));
        assert!(got.contains("pub async fnc foo() {"));
        assert!(got.contains("pub async nlex pure fnc bar() {"));
        assert!(got.contains("pub async nlex pure fnc baz() {"));
        assert!(got.contains("pub static structural fnc helper() {"));
        assert!(got.contains("pub quantum static fnc qsolve() {"));
        assert!(got.contains("structural fnc signature() => String;"));
        assert!(got.contains("pub async untrusted actor fnc worker() {"));
        assert!(got.contains("pub async untrusted actor fnc worker_after_fnc() {"));
        assert!(got.contains("pub async shared actor routine worker_routine_after_kind() {"));
        assert!(got.contains("pub shared actor Account {"));
        assert!(got.contains("define pub interface Api {"));
        assert!(got.contains("define pub contract Contract {"));
        assert!(!got.contains("interface pub define"));
        assert!(!got.contains("define contract pub"));
        assert!(!got.contains("actor pub fnc"));
        assert!(!got.contains("actor shared pub"));
        assert!(!got.contains("pub define class"));
        assert!(!got.contains("class pub define"));
        assert!(!got.contains("define class pub"));
        assert!(!got.contains("fnc pub async"));
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn leaves_ambiguous_or_commented_modifier_prefixes_untouched() {
        let src = r#"pub /* keep */ define class X as {
}

pub private fnc conflict() {
}

shared untrusted actor Conflict {
}

define pub private interface Broken {
}
"#;

        let got = format_source(src).unwrap();
        assert!(got.contains("pub /* keep */ define class X as {"));
        assert!(got.contains("pub private fnc conflict() {"));
        assert!(got.contains("shared untrusted actor Conflict {"));
        assert!(got.contains("define pub private interface Broken {"));
    }

    #[test]
    fn contracts_are_signature_contexts_in_end_and_brace_forms() {
        let src = r#"define contract EndContract as
  fnc end_sig() -> String;
end

define contract BraceContract {
  fnc brace_sig(): String;
}
"#;

        let got = format_source(src).unwrap();
        assert!(got.contains("fnc end_sig() => String;"));
        assert!(got.contains("fnc brace_sig() => String;"));
        assert_eq!(format_source(&got).unwrap(), got);
    }

    fn permutations(tokens: &[&str]) -> Vec<Vec<String>> {
        fn visit(rest: Vec<String>, prefix: Vec<String>, out: &mut Vec<Vec<String>>) {
            if rest.is_empty() {
                out.push(prefix);
                return;
            }
            for index in 0..rest.len() {
                let mut next_rest = rest.clone();
                let token = next_rest.remove(index);
                let mut next_prefix = prefix.clone();
                next_prefix.push(token);
                visit(next_rest, next_prefix, out);
            }
        }

        let mut out = Vec::new();
        visit(
            tokens.iter().map(|token| (*token).to_string()).collect(),
            Vec::new(),
            &mut out,
        );
        out
    }

    #[test]
    fn canonicalizes_all_supported_modifier_permutations() {
        for order in permutations(&["define", "class", "pub", "abstract"]) {
            let source = format!("{} Box as {{\n}}\n", order.join(" "));
            let got = format_source(&source).unwrap();
            assert_eq!(got, "define pub abstract class Box as {\n}\n");
        }

        for order in permutations(&["pub", "async", "nlex", "fnc"]) {
            let source = format!("{} work() {{\n}}\n", order.join(" "));
            let got = format_source(&source).unwrap();
            assert_eq!(got, "pub async nlex fnc work() {\n}\n");
        }

        for order in permutations(&["pub", "quantum", "fnc"]) {
            let source = format!("{} qwork() {{\n}}\n", order.join(" "));
            let got = format_source(&source).unwrap();
            assert_eq!(got, "pub quantum fnc qwork() {\n}\n");
        }

        for order in permutations(&["pub", "quantum", "static", "fnc"]) {
            let source = format!("{} qstatic() {{\n}}\n", order.join(" "));
            let got = format_source(&source).unwrap();
            assert_eq!(got, "pub quantum static fnc qstatic() {\n}\n");
        }

        let invalid_quantum_actor = "quantum actor fnc bad() {\n}\n";
        assert_eq!(
            format_source(invalid_quantum_actor).unwrap(),
            invalid_quantum_actor,
            "formatter must leave unsupported quantum actor syntax for compiler diagnostics"
        );

        let mut actor_cases = 0;
        for order in permutations(&["pub", "async", "untrusted", "actor", "fnc"]) {
            actor_cases += 1;
            let source = format!("{} worker() {{\n}}\n", order.join(" "));
            let got = format_source(&source).unwrap();
            assert_eq!(got, "pub async untrusted actor fnc worker() {\n}\n");
        }
        assert_eq!(actor_cases, 120);

        let mut actor_routine_cases = 0;
        for order in permutations(&["pub", "async", "shared", "actor", "routine"]) {
            actor_routine_cases += 1;
            let source = format!("{} worker_routine() {{\n}}\n", order.join(" "));
            let got = format_source(&source).unwrap();
            assert_eq!(
                got,
                "pub async shared actor routine worker_routine() {\n}\n"
            );
        }
        assert_eq!(actor_routine_cases, 120);

        let mut isoactor_cases = 0;
        for order in permutations(&["pub", "async", "isoactor", "fnc"]) {
            isoactor_cases += 1;
            let source = format!("{} private_worker() {{\n}}\n", order.join(" "));
            let got = format_source(&source).unwrap();
            assert_eq!(got, "pub async isoactor fnc private_worker() {\n}\n");
        }
        assert_eq!(isoactor_cases, 24);
    }

    #[test]
    fn canonicalizes_static_contract_declaration_order_without_normalizing_static_interface() {
        let src = r#"static contract define pub Factory as
  fnc build(int id): int;
end
"#;
        let got = format_source(src).unwrap();
        assert!(got.starts_with("define pub static contract Factory as\n"));
        // Contract member signatures use the type-level arrow: Java's
        // interface parser rejects `->` there and LLVM requires `=>`.
        assert!(got.contains("fnc build(int id) => int;"));
        assert_eq!(format_source(&got).unwrap(), got);

        // The formatter must fail closed on a nonsensical static
        // instance-interface declaration rather than preserving a malformed
        // end-delimited frame or rewriting it into canonical-looking source.
        let invalid = "static interface define Bad as\nend\n";
        assert!(format_source(invalid).is_err());
    }

    #[test]
    fn formats_end_delimited_free_and_module_callables() {
        let src = r#"fnc classify(int x) -> int
if x > 0 then
return 1
else
return 0
fi
end

define module math as
fnc identity(int x) -> int
return x
end
end
"#;

        let got = format_source(src).unwrap();
        let expected = r#"fnc classify(int x) -> int
  if x > 0 then
    return 1;
  else
    return 0;
  fi
end

define module math as
  fnc identity(int x) -> int
    return x;
  end
end
"#;
        assert_eq!(got, expected);
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn retired_callable_do_separator_fails_closed() {
        assert!(format_source("fnc identity(int x) -> int do return x; end\n").is_err());
        assert!(format_source("routine identity(int x) -> int do return x; end\n").is_err());
    }

    #[test]
    fn expands_optional_as_compact_end_delimited_callables() {
        let compact = "fnc identity(int x) -> int :: return x; end\n";
        let expected = "fnc identity(int x) -> int ::\n  return x;\nend\n";
        let got = format_source(compact).unwrap();
        assert_eq!(got, expected);
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn expands_optional_double_colon_compact_end_delimited_callables() {
        let compact = "fnc identity(int x) -> int :: return x; end\n";
        let expected = "fnc identity(int x) -> int ::\n  return x;\nend\n";
        let got = format_source(compact).unwrap();
        assert_eq!(got, expected);
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn double_colon_separator_preserves_static_access_in_body() {
        let compact = "fnc lookup() -> int :: return Math::answer(); end\n";
        let got = format_source(compact).unwrap();
        assert!(got.starts_with("fnc lookup() -> int ::\n"));
        assert!(got.contains("  return Math::answer();\n"));
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn double_colon_separator_is_lexical_and_rejects_mixed_separators() {
        assert!(format_source("fnc bad() -> int as :: return 1; end\n").is_err());
        assert!(format_source("fnc bad() -> int :: as return 1; end\n").is_err());
        assert!(format_source("fnc bad() -> int /* :: */ return 1; end\n").is_err());

        let text = format_source("fnc text() -> string :: return \"::\"; end\n").unwrap();
        assert!(text.starts_with("fnc text() -> string ::\n"));
        assert!(text.contains("  return \"::\";\n"));

        let comment = format_source("fnc value() -> int /* :: */ :: return 1; end\n").unwrap();
        assert!(comment.starts_with("fnc value() -> int /* :: */ ::\n"));
    }

    #[test]
    fn expands_optional_as_compact_keyword_control_flow() {
        let compact =
            "fnc classify(int x) -> int :: if x > 0 then return 1; else return 0; fi end\n";
        let expected = r#"fnc classify(int x) -> int ::
  if x > 0 then
    return 1;
  else
    return 0;
  fi
end
"#;
        let got = format_source(compact).unwrap();
        assert_eq!(got, expected);
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn optional_body_separator_after_higher_order_return_type_is_preserved() {
        let compact_as = "fnc callback() -> () => void :: return factory(); end\n";
        let got_as = format_source(compact_as).unwrap();
        assert!(got_as.starts_with("fnc callback() -> () => void ::\n"));
        assert!(got_as.contains("  return factory();\n"));
        assert_eq!(format_source(&got_as).unwrap(), got_as);

        let compact_colon = "fnc callback() -> () => void :: return factory(); end\n";
        let got_colon = format_source(compact_colon).unwrap();
        assert!(got_colon.starts_with("fnc callback() -> () => void ::\n"));
        assert!(got_colon.contains("  return factory();\n"));
        assert_eq!(format_source(&got_colon).unwrap(), got_colon);
    }

    #[test]
    fn compact_callable_expands_before_nested_match_end_ownership() {
        let src = "fnc classify(int x) -> int :: match x 1 -> { return 1; } else -> { return 0; } end end\n";
        let got = format_source(src).unwrap();
        assert!(got.starts_with("fnc classify(int x) -> int ::\n"));
        assert!(got.contains("  match x"));
        assert!(got.contains("return 1;"));
        assert!(got.contains("return 0;"));
        assert!(got.ends_with("end\n"));
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn compact_separator_can_precede_real_do_select_body() {
        let src = r#"fnc consume(Channel<int> incoming) -> void :: do select { case readch incoming: val number { return; } } end
"#;
        let got = format_source(src).unwrap();
        assert!(got.starts_with("fnc consume(Channel<int> incoming) -> void ::\n"));
        assert!(got.contains("  do select {\n"));
        assert!(got.contains("    when readch incoming: val number {\n"));
        assert!(got.ends_with("end\n"));
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn next_line_do_select_remains_a_body_statement() {
        let src = r#"fnc consume(Channel<int> incoming) -> void
do select {
case readch incoming: val number {
return;
}
}
end
"#;
        let expected = r#"fnc consume(Channel<int> incoming) -> void
  do select {
    when readch incoming: val number {
      return;
    }
  }
end
"#;
        let got = format_source(src).unwrap();
        assert_eq!(got, expected);
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn multiline_callable_as_never_opens_a_done_frame() {
        let src = "fnc identity(int x) -> int ::\nreturn x\nend\n";
        let expected = "fnc identity(int x) -> int ::\n  return x;\nend\n";
        let got = format_source(src).unwrap();
        assert_eq!(got, expected);
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn compact_callable_as_preserves_trailing_end_comment() {
        let src = "fnc identity(int x) -> int :: return x; end // callable\n";
        let got = format_source(src).unwrap();
        assert!(got.contains("end // callable\n"));
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn compact_callable_rejects_visible_syntax_after_block_comment_suffix() {
        let src = "fnc identity(int x) -> int :: return x; end /* comment */ stray\n";
        assert!(format_source(src).is_err());
    }

    #[test]
    fn compact_callable_as_ignores_delimiters_hidden_in_comments_and_literals() {
        let src =
            "fnc value() -> int /* ; as do end */ :: /* ; end */ return 7; end // as do end\n";
        let got = format_source(src).unwrap();
        assert!(got.starts_with("fnc value() -> int /* ; as do end */ ::\n"));
        assert!(got.contains("  /* ; end */ return 7;\n"));
        assert!(got.ends_with("end // as do end\n"));
        assert_eq!(format_source(&got).unwrap(), got);

        let string_body = "fnc text() -> string :: return \"do end fi;\"; end\n";
        let string_got = format_source(string_body).unwrap();
        assert!(string_got.contains("  return \"do end fi;\";\n"));
        assert_eq!(format_source(&string_got).unwrap(), string_got);
    }

    #[test]
    fn compact_callable_as_preserves_nested_lambda_boundaries() {
        let src = "fnc make() -> () => string :: return || -> { return \"do end\"; }; end\n";
        let got = format_source(src).unwrap();
        assert!(got.starts_with("fnc make() -> () => string ::\n"));
        assert!(got.contains("return || -> {"));
        assert!(got.contains("\"do end\""));
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn body_level_cast_as_cannot_impersonate_callable_separator() {
        let src = "fnc casty() -> int return value as int; end\n";
        assert!(format_source(src).is_err());
        assert!(format_source("fnc casty() -> int value as Foo; end\n").is_err());
    }

    #[test]
    fn body_level_static_access_cannot_impersonate_double_colon_separator() {
        assert!(format_source("fnc bad() -> int Math::answer(); end\n").is_err());
        assert!(
            format_source("routine bad() -> Result<int, string> Math::answer(); end\n").is_err()
        );
    }

    #[test]
    fn separator_guard_accepts_complete_complex_return_types() {
        for source in [
            "fnc a() -> Result<int, string> :: return Ok(1); end\n",
            "fnc b() -> tuple (int, string) :: return (1, \"x\"); end\n",
            "fnc c() -> () => void :: return || -> { return; }; end\n",
            "fnc d() -> borrow Thing :: return value; end\n",
            "fnc e() -> borrow mut Thing :: return value; end\n",
            "fnc g() -> type Thing :: return value; end\n",
            "fnc h() -> typeof fnc(int x) => string :: return callback; end\n",
            "fnc j() -> \"ok value\" :: return \"ok value\"; end\n",
            "fnc k() -> {foo: int, bar: string} :: return value; end\n",
            "fnc l() -> struct {foo: int} :: return value; end\n",
            "fnc m() -> {foo: int} :: return value; end\n",
            "fnc n() -> record {foo: int} :: return value; end\n",
        ] {
            assert!(format_source(source).is_ok(), "{source}");
        }
    }

    #[test]
    fn record_shaped_return_type_does_not_open_a_braced_callable_body() {
        let source = "fnc shape() -> {foo: int, bar: string}\nreturn value;\nend\n";
        let rendered = format_source(source).unwrap();
        assert!(rendered.contains("fnc shape() -> {foo: int, bar: string}\n"));
        assert!(rendered.contains("  return value;\n"));
        assert_eq!(format_source(&rendered).unwrap(), rendered);
    }

    #[test]
    fn double_colon_separator_has_exact_lexical_boundaries() {
        for source in [
            "fnc a() -> int ::: return 1; end\n",
            "fnc b() -> int : : return 1; end\n",
            "fnc c() -> int; :: return 1; end\n",
        ] {
            assert!(format_source(source).is_err(), "{source}");
        }
    }

    #[test]
    fn separator_guard_rejects_unbalanced_or_stray_type_delimiters() {
        for source in [
            "fnc a() -> Result<int :: return value; end\n",
            "fnc b() -> tuple (int, string :: return value; end\n",
            "fnc c() -> {foo: int, bar: string :: return value; end\n",
            "fnc d() -> struct {foo: int :: return value; end\n",
            "fnc e() -> Thing> :: return value; end\n",
        ] {
            assert!(format_source(source).is_err(), "{source}");
        }
    }

    #[test]
    fn visible_semicolon_before_callable_as_is_not_reinterpreted_as_a_body() {
        let src = "fnc bad() -> int; as return 1; end\n";
        assert!(format_source(src).is_err());
    }

    #[test]
    fn shared_java_round_trip_corpus_formats_idempotently() {
        let source = include_str!("../tests/fixtures/end-delimited-roundtrip.atto");
        let once = format_source(source).unwrap();
        let twice = format_source(&once).unwrap();
        assert_eq!(twice, once);
        assert!(once.contains("fnc identity(int x) -> int ::\n"));
        assert!(once.contains("fnc identity_colon(int x) -> int ::\n"));
        assert!(once.contains("fnc callback() -> () => void ::\n"));
        assert!(once.contains("fnc text() -> string /* ; as do end */ ::\n"));
        assert!(once.contains("fnc double(int x) -> int ::\n"));
    }

    #[test]
    fn routine_uses_the_same_end_delimited_separator_formatting() {
        let compact_as = "routine identity(int x) -> int :: return x; end\n";
        let got_as = format_source(compact_as).unwrap();
        assert_eq!(
            got_as,
            "routine identity(int x) -> int ::\n  return x;\nend\n"
        );
        assert_eq!(format_source(&got_as).unwrap(), got_as);

        let compact_colon = "routine identity(int x) -> int :: return x; end\n";
        let got_colon = format_source(compact_colon).unwrap();
        assert_eq!(
            got_colon,
            "routine identity(int x) -> int ::\n  return x;\nend\n"
        );
        assert_eq!(format_source(&got_colon).unwrap(), got_colon);
    }

    #[test]
    fn contract_and_interface_signatures_use_the_type_level_arrow() {
        let src = r#"define contract ModuleApi as
  fnc load(int id) => tuple (int, string);
end

define static contract StaticApi as
  fnc build(int id): Result<Option<tuple (int, string)>, string>;
end

define interface InstanceApi as
  fnc run(int id) -> int;
end

define trait Retryable as
  fnc retry(): bool;
end
"#;

        let got = format_source(src).unwrap();
        assert!(got.contains("fnc load(int id) => tuple (int, string);"));
        assert!(got.contains("fnc build(int id) => Result<Option<tuple (int, string)>, string>;"));
        assert!(got.contains("run(int id) => int;"));
        assert!(got.contains("retry() => bool;"));
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn end_delimited_actor_or_class_methods_are_not_accepted_as_free_callable_frames() {
        let class_method = r#"define class C as
  run(int x) -> int
    return x
  end
end
"#;
        assert!(format_source(class_method).is_err());

        let actor_callable = r#"actor fnc run(int x) -> int
  return x
end
"#;
        assert!(format_source(actor_callable).is_err());
    }

    #[test]
    fn large_tuple_return_spelling_is_preserved_and_idempotent() {
        let slots = (0..65).map(|_| "int").collect::<Vec<_>>().join(", ");
        let src =
            format!("fnc identity(tuple ({slots}) value) -> tuple ({slots})\nreturn value\nend\n");
        let got = format_source(&src).unwrap();
        assert!(got.contains(&format!("tuple ({slots}) value")));
        assert!(got.contains(&format!("-> tuple ({slots})")));
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn delimiter_words_inside_literals_and_comments_do_not_close_callable() {
        let src = r#"fnc words() -> string
const string value = "end fi"
return value // end fi
end
"#;
        let got = format_source(src).unwrap();
        assert!(got.contains("\"end fi\""));
        assert!(got.contains("// end fi"));
        assert_eq!(format_source(&got).unwrap(), got);
    }

    #[test]
    fn static_or_abstract_end_delimited_free_callable_fails_closed() {
        let top_static = r#"static fnc run() -> int
return 1
end
"#;
        assert!(format_source(top_static).is_err());

        let module_static = r#"define module M as
static fnc run() -> int
return 1
end
end
"#;
        assert!(format_source(module_static).is_err());

        let top_abstract = r#"abstract fnc run() -> int
return 1
end
"#;
        assert!(format_source(top_abstract).is_err());
    }

    #[test]
    fn canonicalizes_executable_and_signature_arrows() {
        let src = r#"define interface Named
  fnc name(): String;
end

define trait Retryable
  fnc retry() -> bool;
end

define class User implements Named, Retryable as
  pub name() => String {
    return "u";
  }
end
"#;
        let got = format_source(src).unwrap();
        assert!(got.contains("name() => String;"));
        assert!(got.contains("retry() => bool;"));
        assert!(got.contains("pub name() -> String {"));
    }

    #[test]
    fn initializer_header_canonicalizes_visibilities_and_leaves_methods_unchanged() {
        for visibility in ["pub ", "private "] {
            let source = format!("{visibility}initialize(int id): void");
            let expected = format!("{visibility}initialize(int id) -> void ::");
            let result = canonicalize_initialize_header(&source, LexState::default(), 1).unwrap();
            assert_eq!(result, expected);
        }
        let ordinary_method = "pub initialize_now(int id): void";
        assert_eq!(
            canonicalize_initialize_header(ordinary_method, LexState::default(), 1).unwrap(),
            ordinary_method
        );
    }

    #[test]
    fn initializer_header_allows_as_in_body_but_not_as_separator() {
        let typed = "initialize(int id): void :: if maybe as const value then";
        let canonical = canonicalize_initialize_header(typed, LexState::default(), 1).unwrap();
        assert_eq!(
            canonical,
            "initialize(int id) -> void :: if maybe as const value then"
        );
        let braced = "initialize(int id): void { if maybe as const value then return; fi }";
        assert_eq!(
            canonicalize_initialize_header(braced, LexState::default(), 1).unwrap(),
            "initialize(int id) -> void { if maybe as const value then return; fi }"
        );
        assert!(format_source("fnc casty() -> int { return value as int; }\n").is_ok());
        let invalid = "initialize(int id) -> void as return;";
        assert!(canonicalize_initialize_header(invalid, LexState::default(), 1).is_err());
    }
    #[test]
    fn typeof_binding_query_uses_bare_canonical_spelling() {
        let source = "type T = typeof(value);\nfnc id(int x): typeof(x) { return x; }\n";
        let formatted = format_source(source).expect("canonical formatter");
        assert!(formatted.contains("typeof value"), "{formatted}");
        assert!(formatted.contains("typeof x"), "{formatted}");
        assert!(!formatted.contains("typeof("), "{formatted}");
        assert_eq!(format_source(&formatted).unwrap(), formatted);
    }

    #[test]
    fn typeof_query_is_literal_and_comment_safe() {
        let source = "// typeof(x) stays\nfnc show(): string { return \"typeof(x)\"; }\n";
        let formatted = format_source(source).unwrap();
        assert!(formatted.contains("// typeof(x)"), "{formatted}");
        assert!(formatted.contains("\"typeof(x)\""), "{formatted}");
    }

    #[test]
    fn typeof_bang_is_rejected_without_affecting_callable_signature() {
        assert!(format_source("fnc bad(int x): typeof! x { return x; }\n").is_err());
        assert!(format_source("fnc bad(int x): typeof !x { return x; }\n").is_err());
        assert!(format_source("type F = typeof fnc(int) => int;\n").is_ok());
    }
}

#[cfg(test)]
mod pair_capture_v3_tests {
    use super::*;

    #[test]
    fn pair_operator_is_a_continuation_but_capture_colon_is_not() {
        assert!(ends_with_continuation_operator("const x :="));
        assert!(ends_with_continuation_operator("x:="));
        assert!(!ends_with_continuation_operator("const z = {:age}"));
        assert!(!ends_with_continuation_operator(":age"));
    }

    #[test]
    fn aggregate_forms_keep_distinct_tokens_and_round_trip() {
        let src = r#"fnc example(): void {
const name = "Alice";
const age = 42;
const p := 5;
const r = {:name, :age};
const s = struct{:name, :age};
const t = (name := name, age := age);
foo(...r);
foo(x = p.value);
logger.info("Request completed", {:name}, {:age});
}"#;
        let output = format_source(src).unwrap();
        for fragment in ["const p := 5;", "{:name, :age}", "struct{:name, :age}",
            "(name := name, age := age)", "foo(...r);", "foo(x = p.value);",
            "logger.info(\"Request completed\", {:name}, {:age});"] {
            assert!(output.contains(fragment), "missing {fragment}: {output}");
        }
        assert_eq!(format_source(&output).unwrap(),output);
    }
}

#[cfg(test)]
mod denote_header_v1_tests {
    use super::*;

    fn prefix(line: &str) -> Option<String> {
        canonicalize_denotation_prefix(line, &visible_word_spans(line, LexState::default()))
    }

    #[test]
    fn canonicalizes_only_plain_ordered_header_whitespace() {
        for (input, expected) in [
            ("denote   type   Dice = 5 | 6 | 7;", "denote type Dice = 5 | 6 | 7;"),
            ("denote  pub  type  Pair<T> = [T, T];", "denote pub type Pair<T> = [T, T];"),
            ("denote  private type Name = String; // keep", "denote private type Name = String; // keep"),
        ] {
            let actual = prefix(input).unwrap();
            assert_eq!(actual, expected);
            assert_eq!(prefix(&actual).unwrap(), actual);
        }
    }

    #[test]
    fn leaves_comments_literals_legacy_and_unsupported_headers_alone() {
        for input in [
            "declare type Dice = 5 | 6 | 7;",
            "define type Dice as int;",
            "pub denote type Dice = int;",
            "denote pub[pkg] type Dice = int;",
            "denote /* keep */ type Dice = int;",
            "// denote type Dice = int;",
            "const s = \"denote type Dice = int;\";",
            "denote(type, value);",
            "denote actor Worker;",
            "denote type pub = int;",
            "denote type",
        ] {
            assert!(prefix(input).is_none(), "{input}");
        }
    }

    #[test]
    fn formatter_preserves_denotation_and_legacy_introducers() {
        let source = "denote   type   Dice = 5 | 6 | 7;\ndeclare type Existing = int;\n// denote type Comment = int;\n";
        let formatted = format_source(source).unwrap();
        assert!(formatted.contains("denote type Dice = 5 | 6 | 7;"), "{formatted}");
        assert!(formatted.contains("declare type Existing = int;"), "{formatted}");
        assert!(formatted.contains("// denote type Comment = int;"), "{formatted}");
        assert_eq!(format_source(&formatted).unwrap(), formatted);
    }
}

#[cfg(test)]
mod same_name_pair_format_tests {
    use super::*;

    #[test]
    fn canonical_pair_key_rewrite_is_narrow_and_idempotent() {
        for (src, expected) in [
            ("const v = v := 5;", "const v = \"v\" := 5;"),
            ("const key_2=key_2:=42;", "const key_2=\"key_2\":=42;"),
            ("const v = v := v;", "const v = \"v\" := v;"),
            ("const v = v := .{n=5};", "const v = \"v\" := .{n=5};"),
            ("const v := 5;", "const v := 5;"),
            ("const v = w := 5;", "const v = w := 5;"),
            ("const v = \"v\" := 5;", "const v = \"v\" := 5;"),
            ("const v = Pair.of(\"v\", 5);", "const v = Pair.of(\"v\", 5);"),
            ("const Pair<int> v = v := 5;", "const Pair<int> v = v := 5;"),
            ("foo(v = v := 5);", "foo(v = v := 5);"),
            ("const v = (v := 5);", "const v = (v := 5);"),
            ("const v = {v := 5};", "const v = {v := 5};"),
            ("const v = v : = 5;", "const v = v : = 5;"),
            ("const v = /* gap */ v := 5;", "const v = /* gap */ v := 5;"),
            ("const v = v/* gap */:= 5;", "const v = v/* gap */:= 5;"),
            ("// const v = v := 5;", "// const v = v := 5;"),
            ("const msg = \"const v = v := 5;\";", "const msg = \"const v = v := 5;\";"),
        ] {
            let actual = canonicalize_same_name_const_pair(src, LexState::default());
            assert_eq!(actual, expected, "{src}");
            assert_eq!(canonicalize_same_name_const_pair(&actual, LexState::default()), actual);
        }
    }

    #[test]
    fn whole_formatter_preserves_context_and_rewrites_same_name_pair() {
        let source = r#"fnc main(): int {
const v = v := 5;
const other = different := 8;
const note = "const v = v := 5;";
/* const v = v := 5; */
foo(v = v := 5);
return v.value;
}"#;
        let output = format_source(source).unwrap();
        for expected in [
            "const v = \"v\" := 5;",
            "const other = different := 8;",
            "const note = \"const v = v := 5;\";",
            "/* const v = v := 5; */",
            "foo(v = v := 5);",
        ] {
            assert!(output.contains(expected), "missing {expected}: {output}");
        }
        assert_eq!(format_source(&output).unwrap(), output);
    }
}
