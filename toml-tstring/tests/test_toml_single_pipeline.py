from __future__ import annotations

from string.templatelib import Template

import pytest

from toml_tstring import TemplateSemanticError, render_result, render_text


def test_toml_render_text_reports_duplicate_keys_from_document_state() -> None:
    with pytest.raises(TemplateSemanticError, match="Duplicate TOML key"):
        render_text(Template("value = 1\nvalue = 2\n"))


def test_toml_render_text_reports_table_scalar_path_conflicts() -> None:
    with pytest.raises(TemplateSemanticError, match="Conflicting TOML"):
        render_text(Template("value = 1\n[value]\nname = 2\n"))


def test_toml_render_text_reports_array_of_tables_conflicts() -> None:
    with pytest.raises(TemplateSemanticError, match="Conflicting TOML"):
        render_text(Template("value = 1\n[[value]]\nname = 2\n"))


def test_toml_result_prefers_earlier_document_conflicts_over_later_payload_errors() -> (
    None
):
    broken = "[1,,2]"
    template = t"[owner]\nname = 'Alice'\n[owner]\nvalue = {broken!s}\n"

    with pytest.raises(TemplateSemanticError, match="Duplicate TOML table"):
        render_text(template)

    with pytest.raises(TemplateSemanticError, match="Duplicate TOML table"):
        render_result(template)


def test_toml_static_key_conflicts_are_reported_before_values_render() -> None:
    bad = object()
    template = t"value = {bad}\n[project]\nname = 'x'\nname = 'y'\n"

    with pytest.raises(TemplateSemanticError, match="Duplicate TOML key") as exc_info:
        render_text(template)

    exc = exc_info.value
    assert exc.code == "tstring.semantic"
    assert exc.span is not None


def test_toml_static_table_conflicts_name_the_table() -> None:
    with pytest.raises(
        TemplateSemanticError,
        match='Duplicate TOML table "a" cannot be defined more than once',
    ):
        render_text(Template("[a]\nb = 1\n[a]\nc = 2\n"))

    with pytest.raises(
        TemplateSemanticError,
        match='Conflicting TOML table "a" cannot redefine an array-of-tables',
    ):
        render_text(Template("[[a]]\nb = 1\n[a]\nc = 2\n"))


def test_toml_dotted_keys_define_implicit_tables() -> None:
    with pytest.raises(
        TemplateSemanticError,
        match='Duplicate TOML table "a.b" cannot be defined more than once',
    ):
        render_text(Template("[a.b.c]\n[a]\nb.y = 2\n[a.b]\n"))
