//! Source-fidelity only; no parser, type-checker or native guest certification.
use oreslang_format::{format_source, is_formatted};

fn fixed_point(source: &str) -> String {
    let first = format_source(source).expect("zero-arity lambda must format");
    let second = format_source(&first).expect("formatted lambda must reformat");
    assert_eq!(first, second, "formatter must reach a fixed point");
    assert!(is_formatted(&first).unwrap());
    first
}

#[test]
fn preserve_zero_arity_lambda_heads_and_grouped_types() {
    let source = r#"pub fnc main(): int {
    const a = -> "foo";
    const b = -> {
        return "foo";
    };
    const c = || {
        return "foo";
    };
    const d = { ->
        return "foo";
    };
    const e = || -> "foo";
    const ((). -> String) f = -> "foo";
    return 42;
}
"#;
    let out = fixed_point(source);
    for marker in [
        r#"const a = -> "foo";"#,
        "const b = -> {",
        "const c = || {",
        "const d = { ->",
        r#"const e = || -> "foo";"#,
        r#"const ((). -> String) f = -> "foo";"#,
    ] {
        assert!(out.contains(marker), "missing {marker:?} in {out}");
    }
}

#[test]
fn preserve_callback_arguments_and_infix_operators() {
    let source = r#"pub fnc main(): int {
    defer(-> stdio.println("foo"));
    defer(-> {
        stdio.println("foo");
    });
    defer(|| {
        stdio.println("foo");
    });
    defer({ ->
        stdio.println("foo");
    });
    scheduler.enqueue(-> process_task());
    button.on_click(-> close_window());
    val answer = false || true;
    return 42;
}
"#;
    let out = fixed_point(source);
    for marker in [
        r#"defer(-> stdio.println("foo"));"#,
        "defer(-> {",
        "defer(|| {",
        "defer({ ->",
        "scheduler.enqueue(-> process_task());",
        "button.on_click(-> close_window());",
        "false || true",
    ] {
        assert!(out.contains(marker), "missing {marker:?} in {out}");
    }
}

#[test]
fn lambda_like_text_inside_string_or_comment_is_not_rewritten() {
    let out = fixed_point(r#"pub fnc main(): int {
    // -> { } || { } { ->
    const text = "-> { } || { } { ->";
    return 42;
}
"#);
    assert!(out.contains("// -> { } || { } { ->"));
    assert!(out.contains(r#""-> { } || { } { ->""#));
}
