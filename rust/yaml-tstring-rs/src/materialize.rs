//! Builds saphyr nodes from parsed YAML templates.
//!
//! Rendering and `check_template` both use this module, so the value of a
//! node, and the rule that the keys of a mapping are unique
//! ([`YamlMappingKeys`]), have one implementation. Rendering supplies the
//! interpolation values through [`YamlInterpolations`]; `check_template` has
//! none and only evaluates the keys that do not depend on them.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use saphyr::{LoadableYamlNode, MappingOwned, ScalarOwned, YamlOwned};
use saphyr_parser::{ScalarStyle, Tag};
use tstring_syntax::{BackendError, BackendResult, SourceSpan};

use crate::{
    YamlBlockScalarNode, YamlChunk, YamlDecoratedNode, YamlInterpolationNode, YamlKeyNode,
    YamlKeyValue, YamlMappingNode, YamlScalarNode, YamlSequenceNode, YamlTagNode, YamlValueNode,
    canonical_core_tag_handle, is_empty_tagged_scalar, is_merge_key,
    scalar_text_for_core_tagged_value, scalar_text_for_tagged_value,
};

/// The text that the interpolations of a template contribute to scalars,
/// tags, anchors and aliases.
pub trait YamlFragments {
    /// The text of an interpolation inside a scalar, or inside a tag, anchor
    /// or alias name when `metadata` is true.
    fn fragment(&mut self, chunk: &YamlInterpolationNode, metadata: bool) -> BackendResult<String>;
}

/// What the interpolations of a template contribute to the nodes that
/// [`YamlMaterializer`] builds.
pub trait YamlInterpolations: YamlFragments {
    /// The YAML node that the formatted text of a whole-value interpolation
    /// holds, if the interpolation is formatted as YAML.
    fn payload(&mut self, node: &YamlInterpolationNode) -> BackendResult<Option<YamlValueNode>>;

    /// The node of a whole-value interpolation without a payload.
    fn value(&mut self, node: &YamlInterpolationNode) -> BackendResult<YamlOwned>;

    /// The key that a whole-key interpolation stands for.
    fn key(&mut self, node: &YamlInterpolationNode) -> BackendResult<YamlKeySource>;
}

/// What a whole-key interpolation stands for.
pub enum YamlKeySource {
    /// Formatted text read as a YAML node.
    Payload(YamlValueNode),
    /// A node built from the interpolation value.
    Node(YamlOwned),
}

/// The interpolations as `check_template` sees them: not known yet.
struct UnknownInterpolations;

impl UnknownInterpolations {
    fn unknown() -> BackendError {
        BackendError::semantic("YAML interpolation values are only known when rendering.")
    }
}

impl YamlFragments for UnknownInterpolations {
    fn fragment(
        &mut self,
        _chunk: &YamlInterpolationNode,
        _metadata: bool,
    ) -> BackendResult<String> {
        Err(Self::unknown())
    }
}

impl YamlInterpolations for UnknownInterpolations {
    fn payload(&mut self, _node: &YamlInterpolationNode) -> BackendResult<Option<YamlValueNode>> {
        Err(Self::unknown())
    }

    fn value(&mut self, _node: &YamlInterpolationNode) -> BackendResult<YamlOwned> {
        Err(Self::unknown())
    }

    fn key(&mut self, _node: &YamlInterpolationNode) -> BackendResult<YamlKeySource> {
        Err(Self::unknown())
    }
}

/// An anchored node of a document whose node is built only when an alias
/// needs it. Text rendering writes aliases as they are, so it keeps the
/// definitions instead of building every anchored node.
pub struct YamlAnchorDefinition<'t> {
    name: String,
    node: YamlAnchoredNode<'t>,
    visible: usize,
    built: Option<YamlOwned>,
}

/// The template node of a [`YamlAnchorDefinition`].
pub enum YamlAnchoredNode<'t> {
    Borrowed(&'t YamlValueNode),
    Owned(Box<YamlValueNode>),
}

impl<'t> YamlAnchorDefinition<'t> {
    /// The anchor `name` on `node`; `visible` is the number of definitions
    /// that precede `node` in the document, which its aliases may refer to.
    #[must_use]
    pub fn new(name: String, node: YamlAnchoredNode<'t>, visible: usize) -> Self {
        Self {
            name,
            node,
            visible,
            built: None,
        }
    }
}

/// The node of the last definition named `name` in `definitions`, built with
/// the definitions that were visible where it was defined.
pub fn resolve_anchor_definition<S: YamlInterpolations>(
    definitions: &mut [YamlAnchorDefinition<'_>],
    source: &mut S,
    directives: &HashMap<String, String>,
    name: &str,
) -> BackendResult<Option<YamlOwned>> {
    let Some(index) = definitions
        .iter()
        .rposition(|definition| definition.name == name)
    else {
        return Ok(None);
    };
    let (earlier, rest) = definitions.split_at_mut(index);
    let definition = &mut rest[0];
    if definition.built.is_none() {
        let visible = definition.visible.min(index);
        let node = match &definition.node {
            YamlAnchoredNode::Borrowed(node) => node,
            YamlAnchoredNode::Owned(node) => node.as_ref(),
        };
        let built = YamlMaterializer::with_definitions(directives, &mut earlier[..visible])
            .value(source, node)?;
        definition.built = Some(built);
    }
    Ok(definition.built.clone())
}

/// Builds the nodes of one YAML document, in document order, so that an
/// alias resolves to the node its anchor last named.
pub struct YamlMaterializer<'a, 'd, 't> {
    directives: &'a HashMap<String, String>,
    anchors: HashMap<String, YamlOwned>,
    definitions: &'d mut [YamlAnchorDefinition<'t>],
}

impl<'a> YamlMaterializer<'a, 'static, 'static> {
    /// `directives` maps the `%TAG` handles of the document to their prefixes
    /// (see [`parse_tag_directives`]).
    #[must_use]
    pub fn new(directives: &'a HashMap<String, String>) -> Self {
        YamlMaterializer::with_definitions(directives, &mut [])
    }
}

impl<'a, 'd, 't> YamlMaterializer<'a, 'd, 't> {
    /// Like [`YamlMaterializer::new`], for nodes whose aliases may also refer
    /// to `definitions`: anchors defined before them in the document.
    #[must_use]
    pub fn with_definitions(
        directives: &'a HashMap<String, String>,
        definitions: &'d mut [YamlAnchorDefinition<'t>],
    ) -> Self {
        Self {
            directives,
            anchors: HashMap::new(),
            definitions,
        }
    }

    /// Builds the node of `node`. Every mapping in it must have unique keys.
    pub fn value<S: YamlInterpolations>(
        &mut self,
        source: &mut S,
        node: &YamlValueNode,
    ) -> BackendResult<YamlOwned> {
        match node {
            YamlValueNode::Decorated(node) => self.decorated(source, node),
            YamlValueNode::Mapping(node) => self.mapping(source, node),
            YamlValueNode::Sequence(node) => self.sequence(source, node),
            YamlValueNode::Interpolation(node) => match source.payload(node)? {
                Some(payload) => self.payload(source, &payload, &node.span),
                None => source.value(node),
            },
            YamlValueNode::Scalar(node) => self.scalar(source, node),
        }
    }

    /// Builds the node of a mapping key.
    pub fn key<S: YamlInterpolations>(
        &mut self,
        source: &mut S,
        node: &YamlKeyNode,
    ) -> BackendResult<YamlOwned> {
        match &node.value {
            YamlKeyValue::Interpolation(value) => match source.key(value)? {
                YamlKeySource::Payload(payload) => self.payload(source, &payload, &value.span),
                YamlKeySource::Node(node) => Ok(node),
            },
            YamlKeyValue::Scalar(value) => self.scalar(source, value),
            YamlKeyValue::Complex(value) => self.value(source, value),
        }
    }

    /// The node of the formatted text of the interpolation at `span`.
    fn payload<S: YamlInterpolations>(
        &mut self,
        source: &mut S,
        payload: &YamlValueNode,
        span: &SourceSpan,
    ) -> BackendResult<YamlOwned> {
        self.value(source, payload)
            .map_err(|error| payload_error(error, span))
    }

    fn scalar<S: YamlInterpolations>(
        &mut self,
        source: &mut S,
        node: &YamlScalarNode,
    ) -> BackendResult<YamlOwned> {
        match node {
            YamlScalarNode::Alias(node) => {
                let name = assemble_chunks(source, &node.chunks, true)?;
                self.resolve_alias(source, &name)
            }
            YamlScalarNode::Block(node) => block_scalar(source, node),
            YamlScalarNode::DoubleQuoted(node) => {
                scalar(source, &node.chunks, ScalarStyle::DoubleQuoted, None)
            }
            YamlScalarNode::SingleQuoted(node) => {
                scalar(source, &node.chunks, ScalarStyle::SingleQuoted, None)
            }
            YamlScalarNode::Plain(node) => scalar(source, &node.chunks, ScalarStyle::Plain, None),
        }
    }

    fn decorated<S: YamlInterpolations>(
        &mut self,
        source: &mut S,
        node: &YamlDecoratedNode,
    ) -> BackendResult<YamlOwned> {
        let tag = node
            .tag
            .as_ref()
            .map(|tag| materialize_tag(source, tag, self.directives))
            .transpose()?;
        let value = match node.value.as_ref() {
            YamlValueNode::Scalar(YamlScalarNode::Block(block)) => {
                let value = block_scalar(source, block)?;
                if let Some(tag) = tag {
                    YamlOwned::Tagged(tag, Box::new(value))
                } else {
                    value
                }
            }
            YamlValueNode::Scalar(YamlScalarNode::DoubleQuoted(node)) => scalar(
                source,
                &node.chunks,
                ScalarStyle::DoubleQuoted,
                tag.as_ref(),
            )?,
            YamlValueNode::Scalar(YamlScalarNode::SingleQuoted(node)) => scalar(
                source,
                &node.chunks,
                ScalarStyle::SingleQuoted,
                tag.as_ref(),
            )?,
            YamlValueNode::Scalar(YamlScalarNode::Plain(node)) => {
                scalar(source, &node.chunks, ScalarStyle::Plain, tag.as_ref())?
            }
            inner => {
                let value = self.value(source, inner)?;
                if let Some(tag) = tag {
                    YamlOwned::Tagged(tag, Box::new(value))
                } else {
                    value
                }
            }
        };

        if let Some(anchor) = &node.anchor {
            let name = assemble_chunks(source, &anchor.chunks, true)?;
            self.anchors.insert(name, value.clone());
        }
        Ok(value)
    }

    fn mapping<S: YamlInterpolations>(
        &mut self,
        source: &mut S,
        node: &YamlMappingNode,
    ) -> BackendResult<YamlOwned> {
        let mut keys = YamlMappingKeys::default();
        let mut mapping = MappingOwned::new();
        for entry in &node.entries {
            let key = self.key(source, &entry.key)?;
            keys.insert(key.clone(), Some(&entry.key.span))?;
            let value = self.value(source, &entry.value)?;
            mapping.insert(key, value);
        }
        Ok(YamlOwned::Mapping(mapping))
    }

    fn sequence<S: YamlInterpolations>(
        &mut self,
        source: &mut S,
        node: &YamlSequenceNode,
    ) -> BackendResult<YamlOwned> {
        node.items
            .iter()
            .map(|item| self.value(source, item))
            .collect::<BackendResult<Vec<_>>>()
            .map(YamlOwned::Sequence)
    }

    fn resolve_alias<S: YamlInterpolations>(
        &mut self,
        source: &mut S,
        name: &str,
    ) -> BackendResult<YamlOwned> {
        if let Some(node) = self.anchors.get(name) {
            return Ok(node.clone());
        }
        resolve_anchor_definition(self.definitions, source, self.directives, name)?.ok_or_else(
            || {
                BackendError::semantic(format!(
                    "Rendered YAML contains unknown anchor {name:?} during data materialization."
                ))
            },
        )
    }
}

/// An error from the formatted text of the interpolation at `span`: its
/// spans point into that text, so they are moved to the interpolation.
#[must_use]
pub fn payload_error(mut error: BackendError, span: &SourceSpan) -> BackendError {
    for diagnostic in &mut error.diagnostics {
        if diagnostic.span.is_some() {
            diagnostic.span = Some(span.clone());
        }
    }
    error
}

/// The keys of one YAML mapping. YAML 1.2 requires them to be unique, and
/// compares them as nodes, not as the Python values they become: `a` and
/// `"a"` are the same string, while `1`, `1.0`, `true` and `"1"` are four
/// different keys. An alias is the node it refers to, and tags compare by
/// their full names. Every key that data normalization merges (`<<`, see
/// [`crate::is_merge_key`]) is the same key, so a mapping has one at most.
#[derive(Default)]
pub struct YamlMappingKeys {
    /// The keys of a small mapping, which a scan finds faster than a hash.
    few: Vec<YamlOwned>,
    many: HashSet<YamlOwned>,
}

impl YamlMappingKeys {
    const FEW: usize = 16;

    /// Records `key`, written at `span`; fails if the mapping already has it.
    pub fn insert(&mut self, key: YamlOwned, span: Option<&SourceSpan>) -> BackendResult<()> {
        let identity = if is_merge_key(&key) {
            YamlOwned::Value(ScalarOwned::String("<<".to_owned()))
        } else {
            node_identity(key)
        };
        let duplicate = if self.many.is_empty() && self.few.len() < Self::FEW {
            self.few.contains(&identity)
        } else {
            self.many.extend(self.few.drain(..));
            self.many.contains(&identity)
        };
        if duplicate {
            return Err(BackendError::semantic_at(
                "tstring.semantic",
                format!(
                    "Duplicate YAML mapping key {} cannot appear more than once in the same mapping.",
                    key_label(&identity)
                ),
                span.cloned(),
            ));
        }
        if self.many.is_empty() {
            self.few.push(identity);
        } else {
            self.many.insert(identity);
        }
        Ok(())
    }
}

/// The node of a mapping key at check time, if it does not depend on an
/// interpolation. A key that cannot be built yet, such as an alias of a node
/// outside the key, is left to rendering.
pub(crate) fn static_key(
    node: &YamlKeyNode,
    directives: &HashMap<String, String>,
) -> Option<YamlOwned> {
    YamlMaterializer::new(directives)
        .key(&mut UnknownInterpolations, node)
        .ok()
}

/// The form of a node that YAML equality compares: a mapping is a set of
/// entries, and a tagged scalar is its tag and text, resolved the way the
/// data is normalized.
fn node_identity(node: YamlOwned) -> YamlOwned {
    match node {
        YamlOwned::Mapping(entries) => {
            let mut entries = entries
                .into_iter()
                .map(|(key, value)| (node_identity(key), node_identity(value)))
                .collect::<Vec<_>>();
            entries.sort();
            YamlOwned::Mapping(entries.into_iter().collect())
        }
        YamlOwned::Sequence(items) => {
            YamlOwned::Sequence(items.into_iter().map(node_identity).collect())
        }
        YamlOwned::Tagged(tag, value) => tagged_identity(tag, *value),
        other => other,
    }
}

fn tagged_identity(tag: Tag, value: YamlOwned) -> YamlOwned {
    // Handles and suffixes can split the same tag in different places
    // (`%TAG !e! tag:example.com,2020:` and `%TAG !f! tag:example.com,2020:fl`
    // make `!e!flavor` and `!f!avor` one tag), so compare the full name.
    let mut name = canonical_core_tag_handle(&tag.handle).to_owned();
    name.push_str(&tag.suffix);
    let tag = match name.strip_prefix(CORE_TAG_PREFIX) {
        Some(suffix) => Tag {
            handle: CORE_TAG_PREFIX.to_owned(),
            suffix: suffix.to_owned(),
        },
        None => Tag {
            handle: name,
            suffix: String::new(),
        },
    };
    let value = &value;
    if tag.is_yaml_core_schema() {
        match (tag.suffix.as_str(), value) {
            ("map", YamlOwned::Mapping(_)) | ("seq", YamlOwned::Sequence(_)) => {
                return node_identity(value.clone());
            }
            ("null" | "bool" | "int" | "float" | "str", _) => {
                if is_empty_tagged_scalar(value) && matches!(tag.suffix.as_str(), "null" | "str") {
                    return YamlOwned::Value(if tag.suffix == "null" {
                        ScalarOwned::Null
                    } else {
                        ScalarOwned::String(String::new())
                    });
                }
                if let Some(text) = scalar_text_for_core_tagged_value(value)
                    && let Some(scalar) = ScalarOwned::parse_from_cow_and_metadata(
                        text,
                        ScalarStyle::Plain,
                        Some(&Cow::Borrowed(&tag)),
                    )
                {
                    return YamlOwned::Value(scalar);
                }
            }
            _ => {}
        }
    }
    let value = match scalar_text_for_tagged_value(value) {
        Some(text) => YamlOwned::Representation(text.into_owned(), ScalarStyle::Plain, None),
        None => node_identity(value.clone()),
    };
    YamlOwned::Tagged(tag, Box::new(value))
}

fn key_label(key: &YamlOwned) -> String {
    match key {
        YamlOwned::Value(ScalarOwned::Null) => "null".to_owned(),
        YamlOwned::Value(ScalarOwned::Boolean(value)) => value.to_string(),
        YamlOwned::Value(ScalarOwned::Integer(value)) => value.to_string(),
        YamlOwned::Value(ScalarOwned::FloatingPoint(value)) => format!("{:?}", value.into_inner()),
        YamlOwned::Value(ScalarOwned::String(value)) | YamlOwned::Representation(value, _, _) => {
            format!("{value:?}")
        }
        YamlOwned::Sequence(items) => format!(
            "[{}]",
            items.iter().map(key_label).collect::<Vec<_>>().join(", ")
        ),
        YamlOwned::Mapping(entries) => format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(key, value)| format!("{}: {}", key_label(key), key_label(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        YamlOwned::Tagged(tag, value) => format!("{} {}", tag_label(tag), key_label(value)),
        YamlOwned::Alias(_) | YamlOwned::BadValue => "null".to_owned(),
    }
}

/// The label of a tag of a key identity, whose name is in its handle.
fn tag_label(tag: &Tag) -> String {
    if tag.is_yaml_core_schema() {
        format!("!!{}", tag.suffix)
    } else if tag.handle.starts_with('!') {
        tag.handle.clone()
    } else {
        format!("!<{}>", tag.handle)
    }
}

const CORE_TAG_PREFIX: &str = "tag:yaml.org,2002:";

/// Maps the `%TAG` handles of a document to their prefixes.
#[must_use]
pub fn parse_tag_directives(directives: &[String]) -> HashMap<String, String> {
    let mut handles = HashMap::new();
    for directive in directives {
        let mut parts = directive.split_whitespace();
        if parts.next() == Some("%TAG")
            && let (Some(handle), Some(prefix)) = (parts.next(), parts.next())
        {
            handles.insert(handle.to_owned(), prefix.to_owned());
        }
    }
    handles
}

/// Joins the text of `chunks`; `metadata` is true for tags, anchors and
/// aliases.
pub fn assemble_chunks<S: YamlFragments>(
    source: &mut S,
    chunks: &[YamlChunk],
    metadata: bool,
) -> BackendResult<String> {
    let mut text = String::new();
    for chunk in chunks {
        match chunk {
            YamlChunk::Text(chunk) => text.push_str(&chunk.value),
            YamlChunk::Interpolation(chunk) => text.push_str(&source.fragment(chunk, metadata)?),
        }
    }
    Ok(text)
}

/// Resolves a tag against the `%TAG` handles of its document.
pub fn materialize_tag<S: YamlFragments>(
    source: &mut S,
    tag: &YamlTagNode,
    directives: &HashMap<String, String>,
) -> BackendResult<Tag> {
    let suffix = assemble_chunks(source, &tag.chunks, true)?;
    if let Some(name) = suffix
        .strip_prefix('<')
        .and_then(|value| value.strip_suffix('>'))
    {
        return Ok(verbatim_tag(name));
    }
    let mut tag = parse_materialized_tag(&format!("!{suffix}"));
    if let Some(prefix) = directives.get(&tag.handle) {
        tag.handle = prefix.clone();
    } else if !matches!(tag.handle.as_str(), "!" | "!!" | "tag:yaml.org,2002:") {
        return Err(BackendError::semantic(format!(
            "Rendered YAML uses undeclared tag handle {:?}.",
            tag.handle
        )));
    }
    Ok(tag)
}

/// A verbatim tag (`!<name>`): its name is already in full, so no `%TAG`
/// handle applies to it.
fn verbatim_tag(name: &str) -> Tag {
    if let Some(suffix) = name.strip_prefix(CORE_TAG_PREFIX) {
        return Tag {
            handle: CORE_TAG_PREFIX.to_owned(),
            suffix: suffix.to_owned(),
        };
    }
    if let Some(suffix) = name.strip_prefix('!') {
        return Tag {
            handle: "!".to_owned(),
            suffix: suffix.to_owned(),
        };
    }
    Tag {
        handle: name.to_owned(),
        suffix: String::new(),
    }
}

fn parse_materialized_tag(tag: &str) -> Tag {
    if let Some(suffix) = tag.strip_prefix(CORE_TAG_PREFIX) {
        return Tag {
            handle: CORE_TAG_PREFIX.to_owned(),
            suffix: suffix.to_owned(),
        };
    }
    if let Some(suffix) = tag.strip_prefix("!!") {
        return Tag {
            handle: "!!".to_owned(),
            suffix: suffix.to_owned(),
        };
    }
    if let Some(rest) = tag.strip_prefix('!') {
        if let Some(separator) = rest.find('!') {
            return Tag {
                handle: format!("!{}!", &rest[..separator]),
                suffix: rest[separator + 1..].to_owned(),
            };
        }
        return Tag {
            handle: "!".to_owned(),
            suffix: rest.to_owned(),
        };
    }
    Tag {
        handle: "!".to_owned(),
        suffix: tag.to_owned(),
    }
}

/// Renders a block scalar with its header, its content indented by `indent`.
pub fn render_block_scalar<S: YamlFragments>(
    source: &mut S,
    node: &YamlBlockScalarNode,
    indent: usize,
) -> BackendResult<String> {
    let mut header = node.style.clone();
    if let Some(chomping) = &node.chomping {
        header.push_str(chomping);
    }
    if let Some(indent_indicator) = node.indent_indicator {
        header.push_str(&indent_indicator.to_string());
    }
    let content = assemble_chunks(source, &node.chunks, false)?;
    if content.is_empty() {
        return Ok(header);
    }

    let indentation_width = node
        .indent_indicator
        .map_or(indent, |indicator| indent.saturating_sub(2) + indicator);
    let indentation = " ".repeat(indentation_width);
    let trailing_breaks = content.chars().rev().take_while(|&ch| ch == '\n').count();
    let body_content = content.trim_end_matches('\n');
    let body = if body_content.is_empty() {
        String::new()
    } else {
        body_content
            .split('\n')
            .map(|line| format!("{indentation}{line}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let trailing = match node.chomping.as_deref() {
        Some("-") => 0,
        Some("+") => trailing_breaks.max(1),
        _ => usize::from(!content.is_empty()),
    };

    let mut rendered = header;
    rendered.push('\n');
    rendered.push_str(&body);
    for _ in 0..trailing {
        rendered.push('\n');
    }
    Ok(rendered)
}

fn block_scalar<S: YamlFragments>(
    source: &mut S,
    node: &YamlBlockScalarNode,
) -> BackendResult<YamlOwned> {
    let rendered = render_block_scalar(source, node, 2)?;
    let mut documents = YamlOwned::load_from_str(&rendered).map_err(|err| {
        BackendError::semantic(format!(
            "Rendered YAML block scalar could not be materialized for data output: {err}"
        ))
    })?;
    Ok(documents.pop().unwrap_or(YamlOwned::BadValue))
}

fn scalar<S: YamlFragments>(
    source: &mut S,
    chunks: &[YamlChunk],
    style: ScalarStyle,
    tag: Option<&Tag>,
) -> BackendResult<YamlOwned> {
    let has_interpolation = yaml_chunks_have_interpolation(chunks);
    let text = assemble_chunks(source, chunks, false)?;
    Ok(tagged_scalar_node(text, style, has_interpolation, tag))
}

/// The node of an untagged flow scalar written in `style`, whose chunks
/// assemble to `text`; `has_interpolation` is true when an interpolation
/// contributed to it, which makes a plain scalar a string.
#[must_use]
pub fn scalar_node(text: String, style: ScalarStyle, has_interpolation: bool) -> YamlOwned {
    tagged_scalar_node(text, style, has_interpolation, None)
}

fn tagged_scalar_node(
    mut text: String,
    style: ScalarStyle,
    has_interpolation: bool,
    tag: Option<&Tag>,
) -> YamlOwned {
    match style {
        ScalarStyle::Plain => {
            text = normalize_plain_scalar_text(text);
            if has_interpolation && tag.is_none() {
                return YamlOwned::Value(ScalarOwned::String(text));
            }
        }
        ScalarStyle::SingleQuoted => {
            text = normalize_single_quoted_scalar_text(&text);
        }
        _ => {}
    }
    scalar_value(text, style, tag)
}

fn scalar_value(text: String, style: ScalarStyle, tag: Option<&Tag>) -> YamlOwned {
    if style == ScalarStyle::Plain && text.is_empty() && tag.is_none() {
        return YamlOwned::Value(ScalarOwned::Null);
    }
    match tag {
        Some(tag) if !tag.is_yaml_core_schema() => YamlOwned::Tagged(
            tag.clone(),
            Box::new(YamlOwned::Representation(text, style, None)),
        ),
        _ => YamlOwned::Value(
            ScalarOwned::parse_from_cow_and_metadata(
                Cow::Owned(text),
                style,
                tag.map(Cow::Borrowed).as_ref(),
            )
            .unwrap_or_else(|| ScalarOwned::String(String::new())),
        ),
    }
}

#[must_use]
pub fn yaml_chunks_have_interpolation(chunks: &[YamlChunk]) -> bool {
    chunks
        .iter()
        .any(|chunk| matches!(chunk, YamlChunk::Interpolation(_)))
}

fn normalize_plain_scalar_text(mut text: String) -> String {
    if !text.contains('\n') {
        text.truncate(text.trim_end().len());
        return text;
    }
    text.lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

fn normalize_single_quoted_scalar_text(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if !normalized.contains('\n') {
        return normalized;
    }
    let lines = normalized.split('\n').collect::<Vec<_>>();
    let mut folded = lines.first().copied().unwrap_or_default().to_owned();
    let mut index = 1usize;

    while index < lines.len() {
        let mut breaks = 1usize;
        while index < lines.len() - 1 && lines[index].trim_matches([' ', '\t']).is_empty() {
            breaks += 1;
            index += 1;
        }

        let next_line = lines[index].trim_matches([' ', '\t']);
        trim_yaml_flow_folding_whitespace(&mut folded);
        if breaks == 1 {
            folded.push(' ');
        } else {
            folded.push_str(&"\n".repeat(breaks - 1));
        }
        folded.push_str(next_line);
        index += 1;
    }

    folded
}

fn trim_yaml_flow_folding_whitespace(text: &mut String) {
    let trimmed_len = text.trim_end_matches([' ', '\t']).len();
    text.truncate(trimmed_len);
}
