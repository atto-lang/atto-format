use oreslang_format::format_source;

#[test]
fn explicit_negative_color_is_preserved_and_canonicalized() {
    for kind in ["fnc", "routine"] {
        let input = format!("pub nosusp {kind} compute() -> int {{\n  return 42;\n}}\n");
        let formatted = format_source(&input).unwrap();
        assert!(formatted.contains(&format!("pub nos {kind} compute()")), "{formatted}");
        assert_eq!(format_source(&formatted).unwrap(), formatted);
    }
}

#[test]
fn marker_spelling_is_contextual_not_a_global_replace() {
    let input = "fnc nosusp() -> int {\n  val int nos = 42;\n  // nosusp fnc not_a_declaration\n  return nos;\n}\n";
    let formatted = format_source(input).unwrap();
    assert!(formatted.contains("fnc nosusp()"), "{formatted}");
    assert!(formatted.contains("nos = 42"), "{formatted}");
    assert!(formatted.contains("// nosusp fnc not_a_declaration"), "{formatted}");
    assert_eq!(format_source(&formatted).unwrap(), formatted);
}

#[test]
fn conflicting_markers_are_not_repaired_by_formatter() {
    for markers in ["nosusp nos", "nosusp susp", "susp nosusp", "nosusp nosusp"] {
        let input = format!("{markers} fnc f() -> int {{\n  return 42;\n}}\n");
        if let Ok(formatted) = format_source(&input) {
            assert!(formatted.contains(markers), "invalid header rewritten: {formatted}");
        }
    }
}
