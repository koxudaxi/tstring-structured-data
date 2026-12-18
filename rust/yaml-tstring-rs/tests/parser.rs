use tstring_syntax::{
    InterpolationTypeRequirement, TemplateInput, TemplateInterpolation, TemplateSegment,
};
use tstring_yaml::{
    YamlValueNode, check_template, format_template, interpolation_type_requirements,
    parse_template, validate_template,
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
fn parses_yaml_mapping_with_interpolated_scalar_value() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("name: ".to_owned()),
        interpolation(0, "name"),
        TemplateSegment::StaticText("\n".to_owned()),
    ]);

    let stream = parse_template(&template).expect("expected YAML parse success");
    assert_eq!(stream.documents.len(), 1);
    assert!(matches!(
        stream.documents[0].value,
        YamlValueNode::Mapping(_)
    ));
}

#[test]
fn yaml_parse_errors_include_spans() {
    let template =
        TemplateInput::from_segments(vec![TemplateSegment::StaticText("a:\n\t- 1\n".to_owned())]);

    let error = parse_template(&template).expect_err("expected YAML parse failure");
    assert_eq!(error.diagnostics[0].code, "yaml.parse");
    assert!(error.diagnostics[0].span.is_some());
}

#[test]
fn checks_valid_yaml_templates() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("name: ".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "name".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 0,
            raw_source: Some("{name}".to_owned()),
        }),
        TemplateSegment::StaticText("\nmeta:\n  team: \"".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "team".to_owned(),
            conversion: Some("s".to_owned()),
            format_spec: String::new(),
            interpolation_index: 1,
            raw_source: Some("{team!s}".to_owned()),
        }),
        TemplateSegment::StaticText("\"\n".to_owned()),
    ]);

    check_template(&template).expect("expected check success");
}

#[test]
fn rejects_plain_scalars_that_mix_whitespace_and_interpolation() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("replicas: fdsa fff fds".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "replicas".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 0,
            raw_source: Some("{replicas}".to_owned()),
        }),
        TemplateSegment::StaticText("\n".to_owned()),
    ]);

    let error = check_template(&template).expect_err("expected YAML validation failure");
    assert_eq!(error.diagnostics[0].code, "yaml.parse");
    assert!(
        error
            .message
            .contains("Quote YAML plain scalars that mix whitespace and interpolations")
    );
}

#[test]
fn validates_token_like_plain_scalars_with_interpolation() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("plain: item-".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "user".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 0,
            raw_source: Some("{user}".to_owned()),
        }),
        TemplateSegment::StaticText("\n".to_owned()),
    ]);

    validate_template(&template).expect("expected YAML validation success");
}

#[test]
fn validates_plain_scalars_with_multiple_interpolations_and_no_whitespace() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("plain: ".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "foo".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 0,
            raw_source: Some("{foo}".to_owned()),
        }),
        TemplateSegment::StaticText("-".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "bar".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 1,
            raw_source: Some("{bar}".to_owned()),
        }),
        TemplateSegment::StaticText("\n".to_owned()),
    ]);

    validate_template(&template).expect("expected YAML validation success");
}

#[test]
fn reports_contextual_interpolation_type_requirements() {
    let template = TemplateInput::from_segments(vec![
        interpolation(0, "key"),
        TemplateSegment::StaticText(": ".to_owned()),
        interpolation(1, "value"),
        TemplateSegment::StaticText("\nmessage: \"Hello ".to_owned()),
        interpolation(2, "fragment"),
        TemplateSegment::StaticText("\"\ntagged: !<tag:".to_owned()),
        interpolation(3, "tag"),
        TemplateSegment::StaticText("> ".to_owned()),
        interpolation(4, "tagged_value"),
        TemplateSegment::StaticText("\n".to_owned()),
    ]);

    assert_eq!(
        interpolation_type_requirements(&template).expect("expected type requirements"),
        vec![
            InterpolationTypeRequirement::new(
                0,
                "str | int | float | bool | None | datetime.date | datetime.time | datetime.datetime | list[object] | tuple[object, ...] | dict[object, object]",
                "yaml mapping key"
            ),
            InterpolationTypeRequirement::new(
                1,
                "str | int | float | bool | None | datetime.date | datetime.time | datetime.datetime | list[object] | tuple[object, ...] | dict[object, object]",
                "yaml value"
            ),
            InterpolationTypeRequirement::new(2, "str", "yaml scalar fragment"),
            InterpolationTypeRequirement::new(3, "str", "yaml metadata fragment"),
            InterpolationTypeRequirement::new(
                4,
                "str | int | float | bool | None | datetime.date | datetime.time | datetime.datetime | list[object] | tuple[object, ...] | dict[object, object]",
                "yaml value"
            ),
        ]
    );
}

#[test]
fn reports_complex_key_interpolation_requirements_in_key_context() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("? [".to_owned()),
        interpolation(0, "item"),
        TemplateSegment::StaticText("]\n: ok\n".to_owned()),
    ]);

    assert_eq!(
        interpolation_type_requirements(&template).expect("expected type requirements"),
        vec![InterpolationTypeRequirement::new(
            0,
            "str | int | float | bool | None | datetime.date | datetime.time | datetime.datetime | list[object] | tuple[object, ...] | dict[object, object]",
            "yaml mapping key"
        )]
    );
}

#[test]
fn formats_yaml_templates_with_raw_interpolations() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("name: ".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "name".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 0,
            raw_source: Some("{name}".to_owned()),
        }),
        TemplateSegment::StaticText("\nmessage: \"Hello ".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "user".to_owned(),
            conversion: Some("r".to_owned()),
            format_spec: ">5".to_owned(),
            interpolation_index: 1,
            raw_source: Some("{user!r:>5}".to_owned()),
        }),
        TemplateSegment::StaticText("\"\nitems:\n  - ".to_owned()),
        TemplateSegment::Interpolation(TemplateInterpolation {
            expression: "item".to_owned(),
            conversion: None,
            format_spec: String::new(),
            interpolation_index: 2,
            raw_source: Some("{item}".to_owned()),
        }),
        TemplateSegment::StaticText("\n".to_owned()),
    ]);

    assert_eq!(
        format_template(&template).expect("expected format success"),
        "name: {name}\nmessage: \"Hello {user!r:>5}\"\nitems:\n  - {item}"
    );
}

#[test]
fn format_requires_raw_source_for_yaml_interpolations() {
    let template = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText("name: ".to_owned()),
        interpolation(0, "name"),
        TemplateSegment::StaticText("\n".to_owned()),
    ]);

    let error = format_template(&template).expect_err("expected format failure");
    assert_eq!(error.kind, tstring_syntax::ErrorKind::Semantic);
    assert_eq!(error.diagnostics[0].code, "yaml.format");
}

#[test]
fn formats_explicit_complex_keys_as_flow_when_required() {
    let template = TemplateInput::from_segments(vec![TemplateSegment::StaticText(
        "?\n  a:\n    - 1\n    - 2\n: 1\n".to_owned(),
    )]);

    assert_eq!(
        format_template(&template).expect("expected format success"),
        "? { a: [ 1, 2 ] }\n: 1"
    );
}

#[test]
fn reads_a_flow_question_mark_as_the_explicit_key_indicator_only_before_a_separator() {
    let format = |source: &str| {
        let template =
            TemplateInput::from_segments(vec![TemplateSegment::StaticText(source.to_owned())]);
        format_template(&template).unwrap_or_else(|error| panic!("{source:?}: {error:?}"))
    };

    for (source, formatted) in [
        (
            "{?x: 1, ??y: 2, ? ?z: 3, \"?w\": 4}\n",
            "{ ?x: 1, ??y: 2, ?z: 3, \"?w\": 4 }",
        ),
        ("{ ?foo: bar,\nbar: 42\n}\n", "{ ?foo: bar, bar: 42 }"),
        ("{?x, ?, ?: 1}\n", "{ ?x: null, null: null, ?: 1 }"),
        ("{? # c\n  x: 1}\n", "{ x: 1 }"),
        (
            "[?x: 1, ?y, ? z, ? w: 2, ?]\n",
            "[ { ?x: 1 }, ?y, { z: null }, { w: 2 }, { null: null } ]",
        ),
    ] {
        assert_eq!(format(source), formatted, "{source:?}");
        assert_eq!(format(formatted), formatted, "{formatted:?}");
    }
}

#[test]
fn reads_an_entry_with_nothing_more_indented_after_it_as_empty() {
    let format = |source: &str| {
        let template =
            TemplateInput::from_segments(vec![TemplateSegment::StaticText(source.to_owned())]);
        format_template(&template).unwrap_or_else(|error| panic!("{source:?}: {error:?}"))
    };

    for (source, formatted) in [
        ("-\n- a\n", "- null\n- a"),
        ("-", "- null"),
        ("- -", "-\n  - null"),
        ("?", "null: null"),
        ("- a\n-", "- a\n- null"),
        ("a:\n-\n- b\n", "a:\n  - null\n  - b"),
        ("- &x\n- *x\n", "- &x null\n- *x"),
        ("- ? \n  : 1\n", "-\n  null: 1"),
        ("-\n  - a\n", "-\n  - a"),
        ("?\n- a\n: 1\n", "? [ a ]\n: 1"),
    ] {
        assert_eq!(format(source), formatted, "{source:?}");
    }
}

#[test]
fn formats_a_tagged_empty_node_as_its_properties() {
    let format = |source: &str| {
        let template =
            TemplateInput::from_segments(vec![TemplateSegment::StaticText(source.to_owned())]);
        format_template(&template).unwrap_or_else(|error| panic!("{source:?}: {error:?}"))
    };

    // `!!str null` would be the string "null", so the empty node keeps no
    // text; a flow key needs a space before its `:`.
    for (source, formatted) in [
        ("- !!str\n- !!null\n- &x\n", "- !!str\n- !!null\n- &x null"),
        ("a: !!str\nb: 1\n", "a: !!str\nb: 1"),
        ("[!!str, !!str a]\n", "[ !!str, !!str a ]"),
        ("{a: !!str, !!str : b}\n", "{ a: !!str, !!str : b }"),
        ("!!str : a\n", "? !!str\n: a"),
        ("- &x !!str\n- *x\n", "- !!str &x\n- *x"),
    ] {
        assert_eq!(format(source), formatted, "{source:?}");
        assert_eq!(format(formatted), formatted, "{formatted:?}");
    }
}

#[test]
fn preserves_required_newline_for_empty_block_scalars() {
    let template =
        TemplateInput::from_segments(vec![TemplateSegment::StaticText("value: |\n".to_owned())]);

    assert_eq!(
        format_template(&template).expect("expected format success"),
        "value: |\n"
    );
}

#[test]
fn yaml_parse_errors_explain_indentation_and_leftover_content() {
    for (source, expected) in [
        (
            "spec:\n  containers:\n    - name: web\n      image: nginx\n     ports:\n       - 80\n",
            "Incorrect YAML indentation: this line is indented 5 spaces, between the enclosing levels 4 and 6; align it with one of them.",
        ),
        (
            "metadata:\n  name: x\n   labels:\n    app: web\n",
            "Incorrect YAML indentation: this line is indented 3 spaces, deeper than the mapping above it (2 spaces), but the previous value cannot contain nested content.",
        ),
        (
            "env:\n  - name: A\n    value: a\n   - name: B\n",
            "Incorrect YAML indentation: this line is indented 3 spaces, between the enclosing levels 2 and 4; align it with one of them.",
        ),
        (
            "metadata:\n  name: x\n   labels:\n  namespace: y\n",
            "Incorrect YAML indentation: this line is indented 3 spaces, deeper than the mapping above it (2 spaces), but the previous value cannot contain nested content.",
        ),
        (
            "items:\n  - a\n  b\n",
            "This line is aligned with the YAML sequence above it (2 spaces) but is not a '- ' item.",
        ),
        (
            "a: 1\n- b\n",
            "This line is aligned with the YAML mapping above it (0 spaces) but is not a 'key: value' entry.",
        ),
        (
            "  a: 1\nb: 2\n",
            "Incorrect YAML indentation: this line is indented 0 spaces, less than the top-level block (2 spaces).",
        ),
        (
            "a: x:\nb: 1\n",
            "Unexpected ':' after a YAML value; quote the whole value, or put the nested mapping on its own indented line.",
        ),
        (
            "a: b: c\n",
            "Unexpected ':' after a YAML value; quote the whole value, or put the nested mapping on its own indented line.",
        ),
        (
            "key: - a\n",
            "A YAML block sequence cannot start here; put each '- ' item on its own line.",
        ),
        (
            "a:\n  - x\nb: [] junk\n",
            "Unexpected trailing YAML content.",
        ),
        (
            "a:\n  - x\n b: 1\n",
            "Incorrect YAML indentation: this line is indented 1 space, between the enclosing levels 0 and 2; align it with one of them.",
        ),
        (
            "image: \"nginx\n",
            "Unterminated YAML double-quoted scalar.",
        ),
        (
            "image: \"nginx\nname: web\n",
            "Unterminated YAML double-quoted scalar: close the quote, or indent its continuation line.",
        ),
    ] {
        let template =
            TemplateInput::from_segments(vec![TemplateSegment::StaticText(source.to_owned())]);
        let error = check_template(&template).expect_err("expected YAML parse failure");
        assert_eq!(error.diagnostics[0].code, "yaml.parse", "{source:?}");
        assert!(error.diagnostics[0].span.is_some(), "{source:?}");
        assert_eq!(error.message, expected, "{source:?}");
    }
}

#[test]
fn checks_duplicate_mapping_keys_that_contain_no_interpolation() {
    for (source, key, offset) in [
        ("a: 1\na: 2\n", "\"a\"", 5),
        ("a: 1\n\"a\": 2\n", "\"a\"", 5),
        ("a: 1\n'a': 2\n", "\"a\"", 5),
        ("{a: 1, a: 2}\n", "\"a\"", 7),
        ("- x: 1\n  x: 2\n", "\"x\"", 9),
        ("0x10: a\n16: b\n", "16", 8),
        ("~: a\nnull: b\n", "null", 5),
        ("!!str a: 1\na: 2\n", "\"a\"", 11),
        ("? [1, 2]\n: a\n? [1, 2]\n: b\n", "[1, 2]", 13),
        (
            "? {a: 1, b: 2}\n: x\n? {b: 2, a: 1}\n: y\n",
            "{\"a\": 1, \"b\": 2}",
            19,
        ),
        ("<<: {a: 1}\n<<: {b: 2}\n", "\"<<\"", 11),
        ("<<: {a: 1}\n!local \"<<\": {b: 2}\n", "\"<<\"", 11),
        (": a\n: b\n", "null", 4),
        ("{? x: 1, x: 2}\n", "\"x\"", 9),
        (
            "%TAG !e! tag:example.com,2020:\n%TAG !f! tag:example.com,2020:fl\n---\n!e!flavor \"x\": 1\n!f!avor \"x\": 2\n",
            "!<tag:example.com,2020:flavor> \"x\"",
            85,
        ),
    ] {
        let template =
            TemplateInput::from_segments(vec![TemplateSegment::StaticText(source.to_owned())]);
        let error = check_template(&template).expect_err("expected a duplicate key");
        assert_eq!(error.diagnostics[0].code, "tstring.semantic", "{source:?}");
        assert_eq!(
            error.message,
            format!(
                "Duplicate YAML mapping key {key} cannot appear more than once in the same mapping."
            ),
            "{source:?}"
        );
        let span = error.diagnostics[0].span.as_ref().expect("expected a span");
        assert_eq!(span.start.offset, offset, "{source:?}");
    }
}

#[test]
fn compares_yaml_mapping_keys_as_nodes() {
    for source in [
        "1: a\n\"1\": b\n",
        "1: a\n1.0: b\ntrue: c\n",
        "a: 1\n!foo a: 2\n",
        "base: &b {x: 1}\nd:\n  <<: *b\n  x: 2\n",
        "a: &a {x: 1}\nb: &b {y: 2}\nc:\n  <<: [*a, *b]\n  x: 3\n",
        "{\"?x\": 1, x: 2}\n",
        "{?x: 1, x: 2}\n",
        "{?x, ??x}\n",
        "a: 1\nb:\n  a: 2\n",
        "---\na: 1\n---\na: 2\n",
    ] {
        let template =
            TemplateInput::from_segments(vec![TemplateSegment::StaticText(source.to_owned())]);
        check_template(&template).unwrap_or_else(|error| panic!("{source:?}: {error:?}"));
    }
}

#[test]
fn leaves_keys_that_depend_on_interpolations_to_render_time() {
    let interpolated = TemplateInput::from_segments(vec![
        TemplateSegment::StaticText(String::new()),
        interpolation(0, "key"),
        TemplateSegment::StaticText(": 1\nkey: 2\n".to_owned()),
    ]);
    check_template(&interpolated).expect("expected the interpolated key to be left to rendering");

    let alias = TemplateInput::from_segments(vec![TemplateSegment::StaticText(
        "a: &k key\n*k : 1\nkey: 2\n".to_owned(),
    )]);
    check_template(&alias).expect("expected the alias key to be left to rendering");
}

#[test]
fn treats_a_colon_at_the_end_of_the_input_as_a_mapping_indicator() {
    let parse = |source: &str| {
        let template =
            TemplateInput::from_segments(vec![TemplateSegment::StaticText(source.to_owned())]);
        check_template(&template).unwrap_or_else(|error| panic!("{source:?}: {error:?}"));
        parse_template(&template).unwrap().documents.remove(0).value
    };

    for source in ["x:", ":", "a: 1\nb:"] {
        assert!(
            matches!(parse(source), YamlValueNode::Mapping(_)),
            "{source:?}"
        );
    }
    let YamlValueNode::Mapping(outer) = parse("a:\n  b:") else {
        panic!("expected a mapping");
    };
    assert!(matches!(outer.entries[0].value, YamlValueNode::Mapping(_)));
    let YamlValueNode::Sequence(sequence) = parse("- a:") else {
        panic!("expected a sequence");
    };
    assert!(matches!(sequence.items[0], YamlValueNode::Mapping(_)));

    for source in ["a: b:", "url: http:"] {
        let template =
            TemplateInput::from_segments(vec![TemplateSegment::StaticText(source.to_owned())]);
        let error = check_template(&template).expect_err("expected a YAML parse failure");
        assert_eq!(
            error.message,
            "Unexpected ':' after a YAML value; quote the whole value, or put the nested mapping on its own indented line.",
            "{source:?}"
        );
    }
}
