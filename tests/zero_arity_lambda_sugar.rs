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
fn preserve_all_five_explicit_result_annotations() {
    let out = fixed_point(r#"pub fnc main(): int {
    const a = |int x| : int -> x + 1;
    const b = |int x| => int -> x + 1;
    const c = |int x| -> <int> x + 1;
    const d = |int x| -> (int) x + 1;
    const e = |int x| -> int {
        return x + 1;
    };
    return 42;
}
"#);
    for marker in [
        "const a = |int x| : int -> x + 1;",
        "const b = |int x| => int -> x + 1;",
        "const c = |int x| -> <int> x + 1;",
        "const d = |int x| -> (int) x + 1;",
        "const e = |int x| -> int {",
    ] {
        assert!(out.contains(marker), "missing {marker:?} in {out}");
    }
}

#[test]
fn preserve_parenthesized_annotation_and_grouping_boundaries() {
    let out = fixed_point(r#"pub fnc main(): int {
    const a = -> (int) 42;
    const b = -> (String) "foo";
    const c = -> (int) {
        return 42;
    };
    val d = -> (x + y);
    val e = -> (factory)(42);
    val f = -> (x) + 1;
    val g = -> (items)[0];
    val h = -> (item).value;
    const j = -> <int> -42;
    return 42;
}
"#);
    for marker in [
        "-> (int) 42;",
        r#"-> (String) "foo";"#,
        "-> (int) {",
        "-> (x + y);",
        "-> (factory)(42);",
        "-> (x) + 1;",
        "-> (items)[0];",
        "-> (item).value;",
        "-> <int> -42;",
    ] {
        assert!(out.contains(marker), "missing {marker:?} in {out}");
    }
}

#[test]
fn preserve_typed_imperative_and_returnof_syntax() {
    let out = fixed_point(r#"denote type R = ReturnOf<xyz>;
pub fnc main(): int {
    val a = -> (void) do if true then
        return;
    fi;
    val b = -> <void> do if true then
        return;
    fi;
    return 42;
}
"#);
    for marker in ["denote type R = ReturnOf<xyz>;", "-> (void) do if true then", "-> <void> do if true then"] {
        assert!(out.contains(marker), "missing {marker:?} in {out}");
    }
}


// atto-spec#458: syntax preservation only, not guest admission.
#[test]
fn preserve_unified_result_clauses() {
    let out = fixed_point(r#"pub fnc main(): int {
    val a = |int x| (: int) -> x + 1;
    val b = |x: int| (=> int) -> x + 1;
    val c = || (: int) -> 42;
    val d = || (=> int) -> {
        return 42;
    };
    val e = |int x| -> x + 1 as <int>;
    val f = |int x| -> [x, x * 2] as <List<int>>;
    val g = |int x| (: Result<List<int>, Error>) -> Ok([x]);
    val h = |int x| (: int) -> (x as <int>) + 1;
    val i = |int x| -> {
        return x + 1;
    } as <int>;
    return 42;
}
"#);
    // Whitespace layout can change, but not annotation spelling or placement.
    let compact: String = out.chars().filter(|c| !c.is_whitespace()).collect();
    for marker in [
        "|intx|(:int)->x+1;",
        "|x:int|(=>int)->x+1;",
        "||(:int)->42;",
        "||(=>int)->{return42;};",
        "|intx|->x+1as<int>;",
        "|intx|->[x,x*2]as<List<int>>;",
        "|intx|(:Result<List<int>,Error>)->Ok([x]);",
        "|intx|(:int)->(xas<int>)+1;",
        "|intx|->{returnx+1;}as<int>;",
    ] {
        assert!(compact.contains(marker), "missing {marker:?} in {out}");
    }
    assert!(!out.contains("= >"), "split fat arrow: {out}");
    assert!(!out.contains("- >"), "split body arrow: {out}");
}

#[test]
fn preserve_result_arm_and_near_miss_boundaries() {
    let out = fixed_point(r#"pub fnc main(): int {
    val r = (:);
    val s = (:v);
    val u = (.);
    val t = (||);
    val b = false || true;
    val c = a < b;
    val d = -> (factory)(42);
    val e = -> (items)[0];
    val z = match 1 over
        on _ as n when n > 0 (: int) -> n,
        on _ (=> int) -> 0,
    end;
    val text = "(: int) (=> int) as <int>";
    // (: int) (=> int) as <int>
    return 42;
}
"#);
    let compact: String = out.chars().filter(|c| !c.is_whitespace()).collect();
    for marker in [
        "valr=(:);", "vals=(:v);", "valu=(.);", "valt=(||);",
        "valb=false||true;", "valc=a<b;", "vald=->(factory)(42);",
        "vale=->(items)[0];", "on_asnwhenn>0(:int)->n,",
        "on_(=>int)->0,",
    ] {
        assert!(compact.contains(marker), "missing {marker:?} in {out}");
    }
    assert!(out.contains(r#""(: int) (=> int) as <int>""#));
    assert!(out.contains("// (: int) (=> int) as <int>"));
}


// atto-spec#458: owner-approved leading result spellings.
#[test]
fn preserve_leading_lambda_result_types() {
    let out = fixed_point(r#"pub fnc main(): int {
    const a = <int> |int x| -> x * 2;
    const b = int • |int x| -> x * 2;
    val c = <List<int>> |x: int| -> [x, x * 2];
    val d = List<int> • |x: int| -> [x, x * 2];
    val e = <int> || -> 42;
    val f = int • || -> { return 42; };
    val cmp = 1 < 2;
    val disjunction = false || true;
    val text = "<int> |int x| -> x * 2; int • |int x|";
    // int • |int x| -> x * 2
    return 42;
}
"#);
    let compact: String = out.chars().filter(|c| !c.is_whitespace()).collect();
    for marker in [
        "consta=<int>|intx|->x*2;",
        "constb=int•|intx|->x*2;",
        "valc=<List<int>>|x:int|->[x,x*2];",
        "vald=List<int>•|x:int|->[x,x*2];",
        "vale=<int>||->42;",
        "valf=int•||->{return42;};",
        "valcmp=1<2;",
        "valdisjunction=false||true;",
    ] {
        assert!(compact.contains(marker), "missing {marker:?} in {out}");
    }
    assert!(out.contains(r#""<int> |int x| -> x * 2; int • |int x|""#));
    assert!(out.contains("// int • |int x| -> x * 2"));
    assert!(!out.contains("- >"), "split body arrow: {out}");
}
