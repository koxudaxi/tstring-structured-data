# YAML

The `yaml-tstring` package provides `render_data`, `render_text`, and `render_result` for YAML templates.

## Docker Compose example

A realistic example building Docker Compose service definitions. The builder function returns a `Template` object — the caller renders at the point of use:

```python
--8<-- "examples/yaml_docker_compose.py"
```

### What to notice

- `compose_service_template()` returns a `Template`, not rendered text
- Quoted fragments build the image ref and port mapping strings
- `dict` values render as YAML mappings
- `list` values render as YAML sequences

## Release manifest example

This example demonstrates YAML-specific features: anchors, aliases, tags, and block scalars:

```python
--8<-- "examples/yaml_release_manifest.py"
```

### What to notice

- The anchor name is interpolated once and reused through an alias
- The release name uses quoted-string fragment interpolation
- The startup message uses YAML block-scalar assembly
- The local tag comes from static punctuation plus an interpolated suffix

## Interpolation contexts

| Context | Example | Description |
|---------|---------|-------------|
| Whole value | `key: {val}` | Any YAML-representable Python value |
| Map key | `{key}: value` | Same types as a whole value; `render_data` returns a `list` or `tuple` key as a `tuple` and a `dict` key as a `frozenset` of its items |
| String fragment | `"{name}-{env}"` | Inserted inside a quoted string |
| Anchor | `&{name}` | Must be `str`, non-empty, no whitespace |
| Alias | `*{name}` | Must be `str`, non-empty, no whitespace |
| Tag | `!{tag}` | Must be `str`, non-empty, no whitespace |
| Block scalar | Literal (`\|`) or folded (`>`) with `{fragments}` | Scalar assembly |

## Supported types

- `str`, `int`, `float`, `bool`, `None`
- `datetime.date`, `datetime.time`, `datetime.datetime` (rendered in ISO 8601 form; YAML 1.2 has
  no timestamp type, so `render_data` returns them as strings)
- `list`, `tuple` (rendered as YAML sequences)
- `dict` (rendered as YAML mappings)

!!! warning
    Although YAML 1.2.2 Core Schema supports `.inf` and `.nan`, this library rejects `float("inf")` and `float("nan")` to keep output portable across parsers. Anchor/tag fragments must be non-empty and whitespace-free.

## Mapping keys

YAML 1.2 requires the keys of a mapping to be unique, so a key that appears twice in one
mapping raises `TemplateSemanticError`, whether the template writes it, an interpolation
produces it, or two keys of an interpolated `dict` become the same YAML key. Keys are compared
as YAML nodes: `a` and `"a"` are the same key, while `1`, `1.0`, `true` and `"1"` are four
different keys. Tags are compared by their full names, and an alias key is the node its anchor
names. Every `<<` key, quoted or tagged, is the merge key, so a mapping has at most one; list
several mappings in it to merge them all. Explicit keys still override merged entries.

Each check applies to the keys of the output it produces. `render_text` writes a key
interpolation with a conversion or format spec as a quoted string, while `render_data` reads
its text as YAML: with `k = "1"`, `{k!s}` is the string key `"1"` in the text and the integer
key `1` in the data. `render_result` checks both.

Python dictionaries compare `1`, `1.0` and `True` as equal, so when one mapping uses more than
one of them, the `render_data` result has a single entry for them, holding the last value.

Nested `Template` objects are not rendered recursively when passed as interpolation values.
Compose templates with PEP 750 template concatenation before calling `render_data`,
`render_text`, or `render_result`.

## Profile

| Profile | Description | Default |
|---------|-------------|---------|
| `1.2.2` | YAML 1.2.2 | Yes |

```python
from yaml_tstring import render_data

data = render_data(template, profile="1.2.2")
```
