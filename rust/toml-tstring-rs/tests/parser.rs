use tstring_syntax::{
    InterpolationTypeRequirement, TemplateInput, TemplateInterpolation, TemplateSegment,
};
use tstring_toml::{
    TomlProfile, TomlStatementNode, TomlValueNode, check_template, check_template_with_profile,
    format_template, interpolation_type_requirements, parse_template, parse_validated_template,
    validate_template,
};

fn interpolation(index: usize, expression: &str) -> TemplateSegment {
    TemplateSegment::Interpolation(TemplateInterpolation {
        expression: expression.to_owned(),
        conversion: None,
        format_spec: String::new(),
        interpolation_index: index,
        raw_source: None,
    })
}

#[test]
fn parses_toml_assignments_and_interpolations() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("title = \"Hello ".to_owned()),
        interpolation(0, "name"),
        TemplateSegment::StaticText("\"\n".to_owned()),
    ]);

    let document = parse_template(&template).expect("expected TOML parse success");
    let TomlStatementNode::Assignment(assignment) = &document.statements[0] else {
        panic!("expected TOML assignment");
    };
    assert!(matches!(assignment.value, TomlValueNode::String(_)));
}

#[test]
fn toml_parse_errors_include_spans() {
    let template = TemplateInput::from_segments(vec![TemplateSegment::StaticText(
        "value = \"a\nb\"".to_owned(),
    )]);

    let error = parse_template(&template).expect_err("expected TOML parse failure");
    assert_eq!(error.diagnostics[0].code, "toml.parse");
    assert!(error.diagnostics[0].span.is_some());
}

#[test]
fn checks_valid_toml_templates() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("title = ".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "title".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 0,
            raw_source: Some("{title}".to_owned()),
        }),
        TemplateSegment::StaticText("\nname = \"Hello ".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "name".to_owned(),
            conversion: Some("s".to_owned()),
            format_spec: String::new(),
            interpolation_index: 1,
            raw_source: Some("{name!s}".to_owned()),
        }),
        TemplateSegment::StaticText("\"\n".to_owned()),
    ]);

    check_template(&template).expect("expected check success");
}

#[test]
fn validates_toml_templates_with_supported_interpolations() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("title = ".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "title".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 0,
            raw_source: Some("{title}".to_owned()),
        }),
        TemplateSegment::StaticText("\n".to_owned()),
    ]);

    validate_template(&template).expect("expected validate success");
    parse_validated_template(&template).expect("expected validated parse success");
}

#[test]
fn reports_contextual_interpolation_type_requirements() {
    let template = TemplateInput::from_segments(vec![
        interpolation(0, "table"),
        TemplateSegment::StaticText(".title = ".to_owned()),
        interpolation(1, "value"),
        TemplateSegment::StaticText("\nmessage = \"Hello ".to_owned()),
        interpolation(2, "fragment"),
        TemplateSegment::StaticText("\"\nmeta = { ".to_owned()),
        interpolation(3, "inline_key"),
        TemplateSegment::StaticText(" = ".to_owned()),
        interpolation(4, "inline_value"),
        TemplateSegment::StaticText(" }\n".to_owned()),
    ]);

    assert_eq!(
        interpolation_type_requirements(&template).expect("expected type requirements"),
        vec![
            InterpolationTypeRequirement::new(0, "str", "toml key"),
            InterpolationTypeRequirement::new(
                1,
                "str | int | float | bool | datetime.date | datetime.time | datetime.datetime | list[object] | tuple[object, ...] | dict[str, object]",
                "toml value"
            ),
            InterpolationTypeRequirement::new(2, "str", "toml string fragment"),
            InterpolationTypeRequirement::new(3, "str", "toml key"),
            InterpolationTypeRequirement::new(
                4,
                "str | int | float | bool | datetime.date | datetime.time | datetime.datetime | list[object] | tuple[object, ...] | dict[str, object]",
                "toml value"
            ),
        ]
    );
}

#[test]
fn formats_toml_templates_with_raw_interpolations() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("[".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "table".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 0,
            raw_source: Some("{table}".to_owned()),
        }),
        TemplateSegment::StaticText("]\nmessage = \"Hello ".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "name".to_owned(),
            conversion: Some("r".to_owned()),
            format_spec: ">5".to_owned(),
            interpolation_index: 1,
            raw_source: Some("{name!r:>5}".to_owned()),
        }),
        TemplateSegment::StaticText("\"\nitems = [".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "item".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 2,
            raw_source: Some("{item}".to_owned()),
        }),
        TemplateSegment::StaticText("]\n".to_owned()),
    ]);

    assert_eq!(
        format_template(&template).expect("expected format success"),
        "[{table}]\nmessage = \"Hello {name!r:>5}\"\nitems = [{item}]"
    );
}

#[test]
fn format_requires_raw_source_for_toml_interpolations() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("value = ".to_owned()),
        interpolation(0, "value"),
        TemplateSegment::StaticText("\n".to_owned()),
    ]);

    let error = format_template(&template).expect_err("expected format failure");
    assert_eq!(error.kind, tstring_syntax::ErrorKind::Semantic);
    assert_eq!(error.diagnostics[0].code, "toml.format");
}

/// Static text joined by interpolations: `["name = \"x\"\nname = ", "\n"]`.
fn template_with_values(parts: &[&str]) -> TemplateInput {
    let mut segments = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            segments.push(interpolation(index - 1, "value"));
        }
        segments.push(TemplateSegment::StaticText((*part).to_owned()));
    }
    TemplateInput::from_segments(segments)
}

#[test]
fn checks_static_toml_table_structure() {
    for (parts, expected) in [
        (
            &["[project]\nname = \"x\"\nname = ", "\n"][..],
            "Duplicate TOML key \"name\" cannot be assigned more than once.",
        ),
        (
            &["a.b = 1\na.b = ", "\n"],
            "Duplicate TOML key \"b\" cannot be assigned more than once.",
        ),
        (
            &["value = { a = ", ", a = 2 }\n"],
            "Duplicate TOML key \"a\" cannot be assigned more than once.",
        ),
        (
            &["[a]\nb = ", "\n[a]\nc = 2\n"],
            "Duplicate TOML table \"a\" cannot be defined more than once.",
        ),
        (
            &["a.b = ", "\n[a]\n"],
            "Duplicate TOML table \"a\" cannot be defined more than once: dotted keys already defined it.",
        ),
        (
            &["a = ", "\n[a]\n"],
            "Conflicting TOML table structure: \"a\" already holds a value, so [a] cannot define it as a table.",
        ),
        (
            &["[[a]]\nb = ", "\n[a]\n"],
            "Conflicting TOML table \"a\" cannot redefine an array-of-tables.",
        ),
        (
            &["[a.b.c]\n[a]\nb.y = ", "\n[a.b]\n"],
            "Duplicate TOML table \"a.b\" cannot be defined more than once: dotted keys already defined it.",
        ),
    ] {
        let error = check_template(&template_with_values(parts))
            .expect_err("expected TOML table-structure failure");
        assert_eq!(error.kind, tstring_syntax::ErrorKind::Semantic, "{parts:?}");
        assert_eq!(error.diagnostics[0].code, "tstring.semantic", "{parts:?}");
        assert!(error.diagnostics[0].span.is_some(), "{parts:?}");
        assert_eq!(error.message, expected, "{parts:?}");
    }
}

#[test]
fn leaves_table_structure_under_interpolated_keys_to_render_time() {
    for parts in [
        &["[a]\n", " = 1\nb = 2\n"][..],
        &["[", "]\nname = 1\n[b]\nname = 2\n"],
        &["[[", "]]\nname = 1\n[[", "]]\nname = 2\n"],
        &["[[a]]\nname = ", "\n[[a]]\nname = 2\n"],
        &["[a.b]\nc = 1\n[a]\nd = ", "\n"],
        &["[a.b.c]\n[a]\nb.y = ", "\n[a.b.d]\n"],
    ] {
        check_template(&template_with_values(parts)).expect("expected check success");
    }
}

#[test]
fn toml_parse_errors_name_unclosed_collections() {
    for (parts, expected) in [
        (
            &["dependencies = [\"a\",\n"][..],
            "Unclosed TOML array: expected a value or ']'.",
        ),
        (
            &["value = [", ""],
            "Unclosed TOML array: expected ',' or ']'.",
        ),
        (
            &["value = [\"a\" \"b\"]\n"],
            "Expected ',' or ']' after a TOML array item.",
        ),
        (
            &["value = { a = ", ""],
            "Unclosed TOML inline table: expected ',' or '}'.",
        ),
        (
            &["value = {"],
            "Unclosed TOML inline table: expected a key or '}'.",
        ),
        (
            &["value = { a = ", ","],
            "Unclosed TOML inline table: expected a key or '}'.",
        ),
        (
            &["value = { a = ", "\nb = 2 }\n"],
            "Expected ',' or '}' after a TOML inline table entry.",
        ),
        (
            &["value = { a = 1\nb = 2 }\n"],
            "Expected ',' or '}' after a TOML inline table entry.",
        ),
        (
            &["value = { a = [1\nb = 2] }\n"],
            "Expected ',' or ']' after a TOML array item.",
        ),
    ] {
        let error =
            check_template(&template_with_values(parts)).expect_err("expected TOML parse failure");
        assert_eq!(error.diagnostics[0].code, "toml.parse", "{parts:?}");
        assert_eq!(error.message, expected, "{parts:?}");
    }
}

#[test]
fn toml_1_0_inline_tables_name_the_missing_key_after_a_comma() {
    let template = template_with_values(&["value = { a = ", ","]);
    let error = check_template_with_profile(&template, TomlProfile::V1_0)
        .expect_err("expected TOML parse failure");
    assert_eq!(
        error.message,
        "Unclosed TOML inline table: expected a key after ','."
    );
}

#[test]
fn toml_1_1_inline_tables_allow_line_breaks_between_entries() {
    for parts in [
        &["value = { a = ", "\n}\n"][..],
        &["value = { a = ", " # note\n, b = 2 }\n"],
        &["value = { a = 1\n, b = ", " }\n"],
        &["value = {\n  a = [1\n  , 2],\n  b = ", ",\n}\n"],
    ] {
        check_template_with_profile(&template_with_values(parts), TomlProfile::V1_1)
            .expect("expected check success");
    }
}

#[test]
fn checks_deeply_nested_dotted_keys() {
    let deep_key = vec!["a"; 120_000].join(".");

    let template = template_with_values(&[&format!("{deep_key} = "), "\n"]);
    check_template(&template).expect("expected check success");

    let template = template_with_values(&[&format!("{deep_key} = 1\n{deep_key} = "), "\n"]);
    let error = check_template(&template).expect_err("expected TOML table-structure failure");
    assert_eq!(
        error.message,
        "Duplicate TOML key \"a\" cannot be assigned more than once."
    );
}
