# Changelog

All notable changes to this project are documented in this file.
This changelog is automatically generated from GitHub Releases.

---
## [0.4.0](https://github.com/koxudaxi/tstring-structured-data/releases/tag/0.4.0) - 2026-12-18

## Breaking Changes

### Template String Parsing Changes
* Duplicate YAML mapping keys now raise errors - Templates containing duplicate keys (whether literal, from interpolations, or from interpolated `dict` values) now raise `TemplateSemanticError` instead of silently using the last value. Keys are compared as YAML nodes: `a` and `"a"` are the same key, while `1`, `1.0`, `true` and `"1"` are different. Aliases resolve to their anchored node for comparison. This includes merge keys (`<<`), which may now only appear once per mapping. (#54)
```python
# Previously worked, now raises TemplateSemanticError
key = "a"
render_data(t"a: 1\n{key}: 2\n")  # Duplicate key "a"

# Merge keys also affected
render_data(Template("b: &b {x: 1}\nc: &c {y: 2}\nd:\n  <<: *b\n  <<: *c\n"))
```
* Trailing colon recognized as mapping indicator - A `:` at the end of YAML input is now a mapping indicator that gives a key with a null value. `x:` used to give the string `"x:"`, and `a: 1\nb:` used to raise `TemplateParseError`. (#54)
```python
# Now produces {"a": 1, "b": None}
render_data(Template("a: 1\nb:"))

# Now produces {"x": None}
render_data(Template("x:"))
```
* Flow `?` is now an indicator only before a separator - In flow collections, `?` is now only recognized as the explicit-key indicator when followed by a space, tab, line break, EOF, or flow indicator (`[`, `]`, `{`, `}`). Previously `{?x: 1}` was parsed as `{"x": 1}`, now it correctly parses as `{"?x": 1}` per YAML spec (yaml-test-suite 652Z). Templates using `?` at the start of flow mapping keys without a following space will now produce different data. (#57)

* JSON values need a separator - An interpolation followed by more text without a `,` or a closing bracket was joined into one string: `[{x} 2]` gave `["1 2"]`, `{"a": {x} 2}` gave `{"a": "1 2"}` and `{x} 2` gave `"1 2"`. These now raise `TemplateParseError`. (#51)
* YAML block mappings cannot start on their parent key's line - `a: b:` gave `{"a": "b:"}` and now raises `TemplateParseError`, as the YAML spec requires. (#51)
* Empty YAML block sequence entries are null - `-\n- a` gave `[["a"]]` and now gives `[None, "a"]`. (#56)

### Generated Output Changes
* Tagged empty nodes render as properties only - Empty nodes with tags now render without `null` text. For example, `- !!str` now reads as the empty string `""` instead of `"null"`, and renders back as `- !!str` instead of `- !!str null`. This follows yaml-test-suite FH7J and WZ62. (#57)
* Flow keys with only a tag or anchor stay empty - A flow key written as only a tag or anchor renders as `{ !!str : b }` instead of `{ !!str null: b }`. (#57)
* Floating-point values in collections preserve float representation - Floats nested inside mappings, sequences, or other collections now render with `.0` for whole numbers (`1.0` instead of `1`), preserving float type through YAML round-trips. Large floats and negative zero (`-0.0`) are also preserved. (#57)

## What's Changed
* Align 0.3.1 package versions by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/50
* Build macOS arm64 wheels on macos-15 runners by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/52
* Name the mistake in JSON, TOML and YAML parse errors by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/51
* Reject duplicate YAML keys and read a trailing ':' as a mapping by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/54
* Fix the TOML example and run the examples in the test suites by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/55
* Read empty YAML block entries as empty nodes and lint the examples by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/56
* Follow the YAML spec for flow '?', tagged empty nodes and nested floats by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/57
* Let the release draft be replayed for merges whose run did not start by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/58
* Align 0.4.0 package versions by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/59
* Replay the release draft for stacked PRs by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/60


**Full Changelog**: https://github.com/koxudaxi/tstring-structured-data/compare/0.3.1...0.4.0

---

## [0.3.1](https://github.com/koxudaxi/tstring-structured-data/releases/tag/0.3.1) - 2026-07-07

## What's Changed
* feat: add structural sites by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/49


**Full Changelog**: https://github.com/koxudaxi/tstring-structured-data/compare/0.3.0...0.3.1

---

## [0.3.0](https://github.com/koxudaxi/tstring-structured-data/releases/tag/0.3.0) - 2026-07-04

## Breaking Changes



### Generated Output Changes
* Float interpolations now render with explicit decimal notation - Floats like `1.0` are now rendered as `1.0` instead of `1`, and `-0.0` is now preserved as `-0.0`. This affects both YAML and TOML output when interpolating Python float values. (#46)
  ```python
  value = 1.0
  # Before: value: 1
  # After:  value: 1.0
  ```
* YAML plain scalar interpolations with structural characters are now quoted - When interpolated values concatenated with literal text produce content containing YAML structural characters (`: `, ` #`, newlines, or leading indicators like `-`, `?`, `:`, `[`, `{`, etc.), the result is now JSON-quoted to prevent parsing ambiguity. (#46)
  ```python
  colon = "foo: bar"
  t"key: pre{colon}"
  # Before: key: prefoo: bar  (ambiguous YAML)
  # After:  key: "prefoo: bar"
  ```

## What's Changed
* Harden YAML scalar rendering by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/46
* Improve runtime compatibility by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/47
* Publish packages from releases by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/48


**Full Changelog**: https://github.com/koxudaxi/tstring-structured-data/compare/0.2.2...0.3.0

---

## [0.2.2](https://github.com/koxudaxi/tstring-structured-data/releases/tag/0.2.2) - 2026-07-02

## What's Changed
* docs: add t-linter integration guide by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/27
* Add interpolation type requirements by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/45


**Full Changelog**: https://github.com/koxudaxi/tstring-structured-data/compare/0.2.1...0.2.2

---

## [0.2.1](https://github.com/koxudaxi/tstring-structured-data/releases/tag/0.2.1) - 2026-03-19

## What's Changed
* Annotate structured template render parameters by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/26


**Full Changelog**: https://github.com/koxudaxi/tstring-structured-data/compare/0.2.0...0.2.1

---

## [0.2.0](https://github.com/koxudaxi/tstring-structured-data/releases/tag/0.2.0) - 2026-03-18

## Breaking Changes

### Template String Parsing Changes
* YAML plain scalars with whitespace and interpolations now rejected - YAML templates containing plain scalars that mix whitespace-containing text with interpolations now fail validation at parse time with the error "Quote YAML plain scalars that mix whitespace and interpolations." This affects all YAML template parsing through Python bindings and Rust's `format_template*`/`check_template*` functions. To fix, wrap such scalar values in quotes. (#25)

  ```yaml
  # Previously accepted, now rejected:
  key: hello world {var}
  replicas: fdsa fff fds{count}

  # Still valid (no whitespace in text portion):
  key: item-{var}
  key: prefix{var}suffix

  # Fixed (use quotes):
  key: "hello world {var}"
  ```

## What's Changed
* Add llms.txt generation, docs version updater, and CHANGELOG integration by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/24
* build(deps): bump actions/github-script from 7 to 8 by @dependabot[bot] in https://github.com/koxudaxi/tstring-structured-data/pull/3
* build(deps): bump actions/checkout from 5 to 6 by @dependabot[bot] in https://github.com/koxudaxi/tstring-structured-data/pull/6
* build(deps): bump actions/upload-artifact from 4 to 7 by @dependabot[bot] in https://github.com/koxudaxi/tstring-structured-data/pull/8
* build(deps): bump criterion from 0.5.1 to 0.8.2 in /rust by @dependabot[bot] in https://github.com/koxudaxi/tstring-structured-data/pull/7
* Add YAML template validation API for plain scalar interpolations by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/25


**Full Changelog**: https://github.com/koxudaxi/tstring-structured-data/compare/0.1.1...0.2.0

---


## [0.1.1](https://github.com/koxudaxi/tstring-structured-data/releases/tag/0.1.1) - 2026-03-18

## What's Changed
* build(deps): bump actions/download-artifact from 4 to 8 by @dependabot[bot] in https://github.com/koxudaxi/tstring-structured-data/pull/2
* Add documentation site with Zensical and Cloudflare Pages by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/13
* feat: add Rust backend check and format APIs by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/12
* Align release workflows with datamodel-code-generator by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/14
* Limit release draft analysis input context by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/15
* Pin Claude base action to existing release by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/16
* Adapt release draft to Claude base action inputs by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/17
* Update Claude base action to current main commit by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/18
* Restore Claude action and filter bot comments by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/19
* Align release draft workflow with datamodel-code-generator by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/20
* Lockstep versioning by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/21
* Allow dirty tree in Rust release workflow by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/22
* Run Python publish automatically on release tags by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/23

## New Contributors
* @dependabot[bot] made their first contribution in https://github.com/koxudaxi/tstring-structured-data/pull/2

**Full Changelog**: https://github.com/koxudaxi/tstring-structured-data/compare/0.1.0...0.1.1

---

## [0.1.0](https://github.com/koxudaxi/tstring-structured-data/releases/tag/0.1.0) - 2026-03-18

<!--
Fill in the package sections before publishing.
Keep the required package headings unchanged so validation and changelog sync can parse the release body.
-->

## Highlights

- Summary of the release.

## json-tstring

- None.

## toml-tstring

- None.

## yaml-tstring

- None.

## tstring-core

- None.

## tstring-bindings

- None.

## Merged Changes

## What's Changed
* feat: add initial structured-data t-string backends and release automation by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/1
* feat: improve release draft versioning logic in release-draft.yml by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/9
* fix: refine package publishing conditions in Python workflow by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/10
* fix: add skip-existing option for PyPI publishing and setup uv environment by @koxudaxi in https://github.com/koxudaxi/tstring-structured-data/pull/11


**Full Changelog**: https://github.com/koxudaxi/tstring-structured-data/commits/0.1.0


---

