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

#[test]
fn preserve_all_five_explicit_result_annotation_styles() {
    let out = fixed_point(r#"pub fnc main(): int {
    const a = |int x| : int -> x + 1;
    const b = |int x| => int -> x + 1;
    const c = |int x| -> <int> x + 1;
    const d = |int x| -> (int) x + 1;
    const e = |int x| -> int {
        return x + 1;
    };
    const f = -> (int) 42;
    const g = -> <int> 42;
    const h = -> (int) {
        return 42;
    };
    return 42;
}
"#);
    for marker in [
        "|int x| : int -> x + 1",
        "|int x| => int -> x + 1",
        "|int x| -> <int> x + 1",
        "|int x| -> (int) x + 1",
        "|int x| -> int {",
        "-> (int) 42",
        "-> <int> 42",
        "-> (int) {",
    ] {
        assert!(out.contains(marker), "missing {marker:?} in {out}");
    }
}

#[test]
fn preserve_grouping_and_nested_callable_type_queries() {
    let out = fixed_point(r#"denote type F = ((). -> String);
denote type R = ReturnOf<F>;
pub fnc main(): int {
    val a = -> (x + y);
    val b = -> (factory)(42);
    val c = -> (x) + 1;
    val d = -> (items)[0];
    val e = -> (item).value;
    val f = -> <Option<Option<int>>> Some(Some(42));
    val g = -> <(). -> int> (-> 42);
    return 42;
}
"#);
    for marker in [
        "ReturnOf<F>",
        "-> (x + y)",
        "-> (factory)(42)",
        "-> (x) + 1",
        "-> (items)[0]",
        "-> (item).value",
        "-> <Option<Option<int>>>",
        "-> <(). -> int>",
    ] {
        assert!(out.contains(marker), "missing {marker:?} in {out}");
    }
}
