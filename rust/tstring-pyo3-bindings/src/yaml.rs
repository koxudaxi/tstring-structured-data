use crate::{BoundTemplate, exact_integer_string, finite_float_string};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDateTime, PyDict, PyList, PyTime, PyTuple};
use saphyr::{MappingOwned, ScalarOwned, YamlOwned};
use saphyr_parser::{ScalarStyle, Tag};
use std::borrow::Cow;
use std::collections::HashMap;
use tstring_syntax::{BackendError, BackendResult, TemplateInput, TemplateSegment};
use tstring_yaml::{
    YamlAliasNode, YamlAnchorDefinition, YamlAnchoredNode, YamlChunk, YamlFragments,
    YamlInterpolationNode, YamlInterpolations, YamlKeyNode, YamlKeySource, YamlKeyValue,
    YamlMappingKeys, YamlMappingNode, YamlMaterializer, YamlPlainScalarNode, YamlProfile,
    YamlScalarNode, YamlStreamNode, YamlValueNode, empty_plain_scalar_text, flow_key_separator,
    parse_tag_directives, payload_error, resolve_anchor_definition, scalar_node,
    yaml_chunks_have_interpolation,
};

pub struct YamlRenderOutput {
    pub text: String,
    pub documents: Vec<YamlOwned>,
}

#[derive(Clone, Default)]
enum PreparedFormattedSlot {
    #[default]
    Unresolved,
    Resolved(Option<String>),
}

#[derive(Clone)]
enum StandalonePayloadParseResult {
    Unresolved,
    Missing,
    Invalid(String),
    Valid(YamlValueNode),
}

/// The interpolations of a template being rendered. Each one is read from
/// Python once, here, and every render path uses that reading, so the text
/// and the data that a render produces, and the checks on them, see the same
/// values.
struct YamlPreparedDocument<'a> {
    template: &'a BoundTemplate,
    formatted_slots: Vec<PreparedFormattedSlot>,
    standalone_payloads: Vec<StandalonePayloadParseResult>,
    fragments: Vec<Option<String>>,
    keys: Vec<Option<(String, YamlOwned)>>,
}

impl<'a> YamlPreparedDocument<'a> {
    fn new(template: &'a BoundTemplate) -> Self {
        Self {
            template,
            formatted_slots: vec![
                PreparedFormattedSlot::Unresolved;
                template.interpolation_count()
            ],
            standalone_payloads: vec![
                StandalonePayloadParseResult::Unresolved;
                template.interpolation_count()
            ],
            fragments: vec![None; template.interpolation_count()],
            keys: vec![None; template.interpolation_count()],
        }
    }

    /// The text of an interpolation without a format inside a scalar, tag,
    /// anchor or alias.
    fn fragment_text(
        &mut self,
        py: Python<'_>,
        chunk: &YamlInterpolationNode,
    ) -> BackendResult<String> {
        let index = chunk.interpolation_index;
        if let Some(Some(text)) = self.fragments.get(index) {
            return Ok(text.clone());
        }
        let value = self.template.bind_value(py, index)?;
        let text = if let Ok(value) = value.extract::<String>() {
            value
        } else {
            let fragment_error = |err: PyErr| {
                BackendError::unrepresentable_at(
                    "yaml.unrepresentable.fragment",
                    format!(
                        "Interpolation {:?} could not be rendered as a YAML fragment: {err}",
                        expression(self.template, chunk)
                    ),
                    Some(chunk.span.clone()),
                )
            };
            value
                .str()
                .map_err(fragment_error)?
                .extract::<String>()
                .map_err(fragment_error)?
        };
        if let Some(slot) = self.fragments.get_mut(index) {
            *slot = Some(text.clone());
        }
        Ok(text)
    }

    /// A whole-key interpolation without a format: the text that text
    /// rendering writes for it, and the node that text stands for.
    fn python_key(
        &mut self,
        py: Python<'_>,
        node: &YamlInterpolationNode,
    ) -> BackendResult<(String, YamlOwned)> {
        let index = node.interpolation_index;
        if let Some(Some(key)) = self.keys.get(index) {
            return Ok(key.clone());
        }
        let value = self.template.bind_value(py, index)?;
        let key = python_key(value, Some(node.span.clone()))?;
        if let Some(slot) = self.keys.get_mut(index) {
            *slot = Some(key.clone());
        }
        Ok(key)
    }

    fn formatted_text(
        &mut self,
        py: Python<'_>,
        interpolation_index: usize,
        span: tstring_syntax::SourceSpan,
    ) -> BackendResult<Option<String>> {
        let Some(slot) = self.formatted_slots.get_mut(interpolation_index) else {
            return Err(BackendError::semantic(format!(
                "Missing prepared YAML slot for interpolation index {interpolation_index}."
            )));
        };
        match slot {
            PreparedFormattedSlot::Resolved(formatted) => Ok(formatted.clone()),
            PreparedFormattedSlot::Unresolved => {
                let formatted = self.template.formatted_interpolation_text(
                    py,
                    interpolation_index,
                    Some(span),
                )?;
                *slot = PreparedFormattedSlot::Resolved(formatted.clone());
                Ok(formatted)
            }
        }
    }

    fn standalone_payload(
        &mut self,
        py: Python<'_>,
        profile: YamlProfile,
        interpolation_index: usize,
        expression: &str,
        span: &tstring_syntax::SourceSpan,
    ) -> BackendResult<Option<YamlValueNode>> {
        let formatted = self.formatted_text(py, interpolation_index, span.clone())?;
        let Some(slot) = self.standalone_payloads.get_mut(interpolation_index) else {
            return Err(BackendError::semantic(format!(
                "Missing prepared YAML payload slot for interpolation index {interpolation_index}."
            )));
        };
        match slot {
            StandalonePayloadParseResult::Missing => Ok(None),
            StandalonePayloadParseResult::Valid(value) => Ok(Some(value.clone())),
            StandalonePayloadParseResult::Invalid(message) => Err(BackendError::parse_at(
                "yaml.parse",
                message.clone(),
                Some(span.clone()),
            )),
            StandalonePayloadParseResult::Unresolved => {
                let Some(formatted) = formatted else {
                    *slot = StandalonePayloadParseResult::Missing;
                    return Ok(None);
                };
                let fragment =
                    TemplateInput::from_segments(vec![TemplateSegment::StaticText(formatted)]);
                let stream = tstring_yaml::parse_template_with_profile(&fragment, profile)
                    .map_err(|err| {
                        BackendError::parse_at(
                            "yaml.parse",
                            format!(
                                "Interpolation {:?} produced invalid formatted YAML payload: {err}",
                                expression
                            ),
                            Some(span.clone()),
                        )
                    })?;
                if stream.documents.len() != 1 {
                    let message = formatted_yaml_document_structure_message(expression);
                    *slot = StandalonePayloadParseResult::Invalid(message.clone());
                    return Err(BackendError::parse_at(
                        "yaml.parse",
                        message,
                        Some(span.clone()),
                    ));
                }
                let document = &stream.documents[0];
                if !document.directives.is_empty()
                    || document.explicit_start
                    || document.explicit_end
                {
                    let message = formatted_yaml_document_structure_message(expression);
                    *slot = StandalonePayloadParseResult::Invalid(message.clone());
                    return Err(BackendError::parse_at(
                        "yaml.parse",
                        message,
                        Some(span.clone()),
                    ));
                }
                *slot = StandalonePayloadParseResult::Valid(document.value.clone());
                Ok(Some(document.value.clone()))
            }
        }
    }
}

/// The interpolation text of a template being rendered.
struct PyYamlFragments<'a, 'b, 'py> {
    py: Python<'py>,
    prepared: &'a mut YamlPreparedDocument<'b>,
}

impl YamlFragments for PyYamlFragments<'_, '_, '_> {
    fn fragment(&mut self, chunk: &YamlInterpolationNode, metadata: bool) -> BackendResult<String> {
        interpolation_fragment(self.py, self.prepared, chunk, metadata)
    }
}

/// The interpolation values of a template being rendered, for
/// [`YamlMaterializer`].
struct PyYamlInterpolations<'a, 'b, 'py> {
    fragments: PyYamlFragments<'a, 'b, 'py>,
    profile: YamlProfile,
    output: YamlOutput,
}

/// Which output the nodes are built for. They differ in one place: text
/// rendering writes a formatted key as a quoted string, while data reads
/// the formatted text as YAML.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum YamlOutput {
    Text,
    Data,
}

impl<'a, 'b, 'py> PyYamlInterpolations<'a, 'b, 'py> {
    fn new(
        py: Python<'py>,
        prepared: &'a mut YamlPreparedDocument<'b>,
        profile: YamlProfile,
        output: YamlOutput,
    ) -> Self {
        Self {
            fragments: PyYamlFragments { py, prepared },
            profile,
            output,
        }
    }
}

impl YamlFragments for PyYamlInterpolations<'_, '_, '_> {
    fn fragment(&mut self, chunk: &YamlInterpolationNode, metadata: bool) -> BackendResult<String> {
        self.fragments.fragment(chunk, metadata)
    }
}

impl YamlInterpolations for PyYamlInterpolations<'_, '_, '_> {
    fn payload(&mut self, node: &YamlInterpolationNode) -> BackendResult<Option<YamlValueNode>> {
        let PyYamlFragments { py, prepared } = &mut self.fragments;
        let expression = prepared.template.expression_label(node.interpolation_index);
        prepared.standalone_payload(
            *py,
            self.profile,
            node.interpolation_index,
            &expression,
            &node.span,
        )
    }

    fn value(&mut self, node: &YamlInterpolationNode) -> BackendResult<YamlOwned> {
        let PyYamlFragments { py, prepared } = &mut self.fragments;
        let value = prepared
            .template
            .bind_value(*py, node.interpolation_index)?;
        materialize_python_value(value, Some(node.span.clone()))
    }

    fn key(&mut self, node: &YamlInterpolationNode) -> BackendResult<YamlKeySource> {
        let PyYamlFragments { py, prepared } = &mut self.fragments;
        match prepared.formatted_text(*py, node.interpolation_index, node.span.clone())? {
            Some(formatted) if self.output == YamlOutput::Text => Ok(YamlKeySource::Node(
                YamlOwned::Value(ScalarOwned::String(formatted)),
            )),
            Some(_) => match self.payload(node)? {
                Some(payload) => Ok(YamlKeySource::Payload(payload)),
                None => unreachable!("formatted interpolations have a payload"),
            },
            None => prepared
                .python_key(*py, node)
                .map(|(_, key)| YamlKeySource::Node(key)),
        }
    }
}

struct DocumentContextPlan {
    directives: HashMap<String, String>,
    validated_payload_sites: Vec<usize>,
}

impl DocumentContextPlan {
    fn new(directives: HashMap<String, String>) -> Self {
        Self {
            directives,
            validated_payload_sites: Vec::new(),
        }
    }
}

/// The anchors of a document seen so far while rendering or validating it.
#[derive(Default)]
struct ValidationContext<'t> {
    anchors: HashMap<String, ()>,
    /// The anchored nodes of text rendering, in document order, built only
    /// when an alias key needs one.
    definitions: Vec<YamlAnchorDefinition<'t>>,
}

impl<'t> ValidationContext<'t> {
    fn define(&mut self, name: String, node: YamlAnchoredNode<'t>, visible: usize) {
        self.anchors.insert(name.clone(), ());
        self.definitions
            .push(YamlAnchorDefinition::new(name, node, visible));
    }
}

/// A mapping key as text rendering writes it, with the node it stands for.
struct RenderedKey {
    text: String,
    node: YamlOwned,
    /// The text is only the tag or anchor of an empty node.
    properties_only: bool,
}

impl RenderedKey {
    fn new(text: String, node: YamlOwned) -> Self {
        Self {
            text,
            node,
            properties_only: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ValidationMode {
    Text,
    Data,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CollectionRenderContext {
    BlockAllowed,
    FlowRequired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RenderedLayout {
    Inline,
    Block,
    Flow,
}

struct RenderedYamlValue {
    text: String,
    layout: RenderedLayout,
    empty_collection: bool,
    /// The text is only the tag or anchor of an empty node.
    properties_only: bool,
}

impl RenderedYamlValue {
    fn inline(text: String) -> Self {
        Self {
            text,
            layout: RenderedLayout::Inline,
            empty_collection: false,
            properties_only: false,
        }
    }

    fn block(text: String) -> Self {
        Self {
            text,
            layout: RenderedLayout::Block,
            empty_collection: false,
            properties_only: false,
        }
    }

    fn flow(text: String, empty_collection: bool) -> Self {
        Self {
            text,
            layout: RenderedLayout::Flow,
            empty_collection,
            properties_only: false,
        }
    }
}

pub fn render_document_text(
    py: Python<'_>,
    template: &BoundTemplate,
    profile: YamlProfile,
    node: &YamlStreamNode,
) -> BackendResult<String> {
    let mut prepared = YamlPreparedDocument::new(template);
    let (text, _) = render_and_validate_stream(py, &mut prepared, profile, node)?;
    Ok(text)
}

pub fn render_document_data(
    py: Python<'_>,
    template: &BoundTemplate,
    profile: YamlProfile,
    node: &YamlStreamNode,
) -> BackendResult<Vec<YamlOwned>> {
    let mut prepared = YamlPreparedDocument::new(template);
    let plans = validate_stream(py, &mut prepared, profile, node, ValidationMode::Data)?;
    let mut documents = Vec::with_capacity(node.documents.len());
    for (document, plan) in node.documents.iter().zip(plans.iter()) {
        let materialized_value =
            materialize_document_value(py, &mut prepared, profile, &document.value, plan)?;
        documents.push(materialized_value);
    }
    Ok(documents)
}

pub fn render_document(
    py: Python<'_>,
    template: &BoundTemplate,
    profile: YamlProfile,
    node: &YamlStreamNode,
) -> BackendResult<YamlRenderOutput> {
    let mut prepared = YamlPreparedDocument::new(template);
    let (text, plans) = render_and_validate_stream(py, &mut prepared, profile, node)?;
    let mut documents = Vec::with_capacity(node.documents.len());
    for (document, plan) in node.documents.iter().zip(plans.iter()) {
        let materialized_value =
            materialize_document_value(py, &mut prepared, profile, &document.value, plan)?;
        documents.push(materialized_value);
    }
    Ok(YamlRenderOutput { text, documents })
}

fn validate_stream(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    profile: YamlProfile,
    node: &YamlStreamNode,
    mode: ValidationMode,
) -> BackendResult<Vec<DocumentContextPlan>> {
    let mut plans = Vec::with_capacity(node.documents.len());
    for document in &node.documents {
        let directives = parse_tag_directives(&document.directives);
        let mut plan = DocumentContextPlan::new(directives);
        let mut validation = ValidationContext::default();
        validate_value(
            py,
            prepared,
            profile,
            &document.value,
            &mut validation,
            &mut plan,
            CollectionRenderContext::BlockAllowed,
            mode,
        )?;
        plans.push(plan);
    }
    Ok(plans)
}

fn render_and_validate_stream(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    profile: YamlProfile,
    node: &YamlStreamNode,
) -> BackendResult<(String, Vec<DocumentContextPlan>)> {
    let mut parts = Vec::new();
    let mut plans = Vec::with_capacity(node.documents.len());
    for document in &node.documents {
        let directives = parse_tag_directives(&document.directives);
        let mut plan = DocumentContextPlan::new(directives.clone());
        let mut validation = ValidationContext::default();
        let mut lines = Vec::new();
        lines.extend(document.directives.iter().cloned());
        if document.explicit_start || !document.directives.is_empty() || node.documents.len() > 1 {
            lines.push("---".to_owned());
        }
        lines.push(
            render_value(
                py,
                prepared,
                profile,
                &document.value,
                0,
                &mut validation,
                &mut plan,
                CollectionRenderContext::BlockAllowed,
                ValidationMode::Text,
            )?
            .text,
        );
        if document.explicit_end {
            lines.push("...".to_owned());
        }
        parts.push(lines.join("\n"));
        plans.push(plan);
    }
    Ok((parts.join("\n"), plans))
}

fn materialize_document_value(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    profile: YamlProfile,
    node: &YamlValueNode,
    plan: &DocumentContextPlan,
) -> BackendResult<YamlOwned> {
    YamlMaterializer::new(&plan.directives).value(
        &mut PyYamlInterpolations::new(py, prepared, profile, YamlOutput::Data),
        node,
    )
}

/// A Python value used as a whole mapping key: the text that text rendering
/// writes for it, and the node that text stands for. An object of a type
/// YAML has no node for becomes the string `str()` gives, read once.
fn python_key(
    value: &Bound<'_, PyAny>,
    span: Option<tstring_syntax::SourceSpan>,
) -> BackendResult<(String, YamlOwned)> {
    if let Some(node) = python_node(value, span.clone())? {
        return Ok((render_python_value(value, span)?, node));
    }
    let key_error = |err: PyErr| {
        BackendError::unrepresentable_at("yaml.unrepresentable.key", err.to_string(), span.clone())
    };
    let text = value
        .str()
        .map_err(key_error)?
        .extract::<String>()
        .map_err(key_error)?;
    Ok((
        serde_json::to_string(&text).unwrap(),
        YamlOwned::Value(ScalarOwned::String(text)),
    ))
}

fn materialize_python_value(
    value: &Bound<'_, PyAny>,
    span: Option<tstring_syntax::SourceSpan>,
) -> BackendResult<YamlOwned> {
    python_node(value, span.clone())?.ok_or_else(|| {
        BackendError::unrepresentable_at(
            "yaml.unrepresentable.value",
            format!(
                "Interpolation could not be rendered as YAML from {}.",
                type_name(value)
            ),
            span,
        )
    })
}

/// The node of a Python value of a type that YAML represents, or `None` for
/// any other object.
fn python_node(
    value: &Bound<'_, PyAny>,
    span: Option<tstring_syntax::SourceSpan>,
) -> BackendResult<Option<YamlOwned>> {
    if value.is_none() {
        return Ok(Some(YamlOwned::Value(ScalarOwned::Null)));
    }
    if let Ok(value) = value.extract::<bool>() {
        return Ok(Some(YamlOwned::Value(ScalarOwned::Boolean(value))));
    }
    if let Some(value_text) = exact_integer_string(value).map_err(|err| {
        BackendError::unrepresentable_at(
            "yaml.unrepresentable.integer",
            format!("YAML interpolation could not be rendered as an exact integer: {err}"),
            span.clone(),
        )
    })? {
        return Ok(Some(YamlOwned::Value(ScalarOwned::parse_from_cow(
            Cow::Owned(value_text),
        ))));
    }
    if let Ok(value) = value.extract::<f64>() {
        if !value.is_finite() {
            return Err(BackendError::unrepresentable_at(
                "yaml.unrepresentable.float",
                "YAML interpolation resolved to a non-finite float, which this backend does not represent.",
                span,
            ));
        }
        return Ok(Some(YamlOwned::Value(ScalarOwned::parse_from_cow(
            Cow::Owned(finite_float_string(value)),
        ))));
    }
    if let Ok(value) = value.extract::<String>() {
        return Ok(Some(YamlOwned::Value(ScalarOwned::String(value))));
    }
    if let Ok(value) = value.downcast::<PyDateTime>() {
        let rendered = value
            .call_method0("isoformat")
            .and_then(|value| value.extract::<String>())
            .map_err(|err| {
                BackendError::unrepresentable_at(
                    "yaml.unrepresentable.datetime",
                    err.to_string(),
                    span,
                )
            })?;
        return Ok(Some(plain_scalar_node(rendered)));
    }
    if let Ok(value) = value.downcast::<PyDate>() {
        let rendered = value
            .call_method0("isoformat")
            .and_then(|value| value.extract::<String>())
            .map_err(|err| {
                BackendError::unrepresentable_at("yaml.unrepresentable.date", err.to_string(), span)
            })?;
        return Ok(Some(plain_scalar_node(rendered)));
    }
    if let Ok(value) = value.downcast::<PyTime>() {
        let rendered = value
            .call_method0("isoformat")
            .and_then(|value| value.extract::<String>())
            .map_err(|err| {
                BackendError::unrepresentable_at("yaml.unrepresentable.time", err.to_string(), span)
            })?;
        return Ok(Some(plain_scalar_node(rendered)));
    }
    if let Ok(list) = value.downcast::<PyList>() {
        let items = list
            .iter()
            .map(|item| materialize_python_value(&item, span.clone()))
            .collect::<BackendResult<Vec<_>>>()?;
        return Ok(Some(YamlOwned::Sequence(items)));
    }
    if let Ok(dict) = value.downcast::<PyDict>() {
        // Keys that differ in Python can be one YAML key, so the mapping is
        // checked like the mappings of a template.
        let mut keys = YamlMappingKeys::default();
        let mut mapping = MappingOwned::new();
        for (key, item) in dict.iter() {
            let key_value = if key.is_none()
                || key.extract::<String>().is_ok()
                || exact_integer_string(&key)
                    .map(|value| value.is_some())
                    .unwrap_or(false)
                || key.extract::<f64>().is_ok()
                || key.extract::<bool>().is_ok()
            {
                materialize_python_value(&key, span.clone())?
            } else {
                return Err(BackendError::unrepresentable_at(
                    "yaml.unrepresentable.key",
                    format!(
                        "YAML key interpolation resolved to unsupported key type {}.",
                        type_name(&key)
                    ),
                    span,
                ));
            };
            keys.insert(key_value.clone(), span.as_ref())?;
            mapping.insert(key_value, materialize_python_value(&item, span.clone())?);
        }
        return Ok(Some(YamlOwned::Mapping(mapping)));
    }
    if let Ok(tuple) = value.downcast::<PyTuple>() {
        let items = tuple
            .iter()
            .map(|item| materialize_python_value(&item, span.clone()))
            .collect::<BackendResult<Vec<_>>>()?;
        return Ok(Some(YamlOwned::Sequence(items)));
    }
    Ok(None)
}

/// The node of the plain scalar `text`.
fn plain_scalar_node(text: String) -> YamlOwned {
    YamlOwned::Value(
        ScalarOwned::parse_from_cow_and_metadata(Cow::Owned(text), ScalarStyle::Plain, None)
            .unwrap_or_else(|| ScalarOwned::String(String::new())),
    )
}

fn formatted_yaml_document_structure_message(expression: &str) -> String {
    format!(
        "Interpolation {:?} produced unsupported YAML document-level structure.",
        expression
    )
}

fn plain_scalar_fragment_needs_quotes(text: &str) -> bool {
    if text.is_empty() || text != text.trim() {
        return true;
    }
    if text.contains('\n') || text.contains(": ") || text.ends_with(':') || text.contains(" #") {
        return true;
    }
    let Some(first) = text.bytes().next() else {
        return true;
    };
    if matches!(
        first,
        b'-' | b'?'
            | b':'
            | b','
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'#'
            | b'&'
            | b'*'
            | b'!'
            | b'|'
            | b'>'
            | b'\''
            | b'"'
            | b'%'
            | b'@'
            | b'`'
    ) {
        return true;
    }
    !matches!(
        ScalarOwned::parse_from_cow_and_metadata(Cow::Borrowed(text), ScalarStyle::Plain, None),
        Some(ScalarOwned::String(_))
    )
}

struct PreparedDecoratedValue<'a> {
    inner: &'a YamlValueNode,
    anchor_name: Option<String>,
    prefix: String,
    tagged: bool,
}

fn prepare_decorated_value<'a>(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    node: &'a YamlValueNode,
    directives: &HashMap<String, String>,
    include_prefix: bool,
) -> BackendResult<PreparedDecoratedValue<'a>> {
    let mut prefix = String::new();
    let mut anchor_name = None;
    let mut tagged = false;

    let inner = if let YamlValueNode::Decorated(node) = node {
        tagged = node.tag.is_some();
        if let Some(tag) = &node.tag {
            let _ = tstring_yaml::materialize_tag(
                &mut PyYamlFragments { py, prepared },
                tag,
                directives,
            )?;
            let rendered_tag = assemble_chunks(py, prepared, &tag.chunks, true)?;
            if include_prefix {
                prefix.push('!');
                prefix.push_str(&rendered_tag);
            }
        }
        if let Some(anchor) = &node.anchor {
            let rendered_anchor = assemble_chunks(py, prepared, &anchor.chunks, true)?;
            if include_prefix {
                if !prefix.is_empty() {
                    prefix.push(' ');
                }
                prefix.push('&');
                prefix.push_str(&rendered_anchor);
            }
            anchor_name = Some(rendered_anchor);
        }
        node.value.as_ref()
    } else {
        node
    };

    Ok(PreparedDecoratedValue {
        inner,
        anchor_name,
        prefix,
        tagged,
    })
}

fn validate_alias_name(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    validation: &ValidationContext<'_>,
    node: &YamlAliasNode,
) -> BackendResult<String> {
    let name = assemble_chunks(py, prepared, &node.chunks, true)?;
    if !validation.anchors.contains_key(&name) {
        return Err(BackendError::semantic(format!(
            "Rendered YAML contains unknown anchor {name:?} during text validation."
        )));
    }
    Ok(name)
}

fn validate_value_interpolation(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    profile: YamlProfile,
    validation: &mut ValidationContext<'_>,
    plan: &mut DocumentContextPlan,
    node: &YamlInterpolationNode,
    indent: usize,
    context: CollectionRenderContext,
    mode: ValidationMode,
) -> BackendResult<RenderedYamlValue> {
    let expression = prepared.template.expression_label(node.interpolation_index);
    if let Some(formatted) =
        prepared.formatted_text(py, node.interpolation_index, node.span.clone())?
    {
        if let Some(payload) = prepared.standalone_payload(
            py,
            profile,
            node.interpolation_index,
            &expression,
            &node.span,
        )? {
            plan.validated_payload_sites.push(node.interpolation_index);
            let rendered_payload = payload_layout(&payload);
            if mode == ValidationMode::Text {
                ensure_layout_allowed(
                    &expression,
                    &node.span,
                    CollectionRenderContext::FlowRequired,
                    rendered_payload.layout,
                )?;
            }
            validate_value(
                py, prepared, profile, &payload, validation, plan, context, mode,
            )
            .map_err(|error| payload_error(error, &node.span))?;
            return Ok(RenderedYamlValue {
                text: formatted,
                layout: rendered_payload.layout,
                empty_collection: rendered_payload.empty_collection,
                properties_only: false,
            });
        }
        return Ok(RenderedYamlValue::inline(formatted));
    }

    let value = prepared.template.bind_value(py, node.interpolation_index)?;
    if value.downcast::<PyList>().is_ok()
        || value.downcast::<PyDict>().is_ok()
        || value.downcast::<PyTuple>().is_ok()
    {
        let owned = materialize_python_value(&value, Some(node.span.clone()))?;
        return render_owned_value(&owned, indent, context);
    }
    render_python_value(&value, Some(node.span.clone())).map(RenderedYamlValue::inline)
}

fn payload_layout(node: &YamlValueNode) -> RenderedYamlValue {
    match node {
        YamlValueNode::Mapping(node) => {
            if node.flow || node.entries.is_empty() {
                RenderedYamlValue::flow(String::new(), node.entries.is_empty())
            } else {
                RenderedYamlValue::block(String::new())
            }
        }
        YamlValueNode::Sequence(node) => {
            if node.flow || node.items.is_empty() {
                RenderedYamlValue::flow(String::new(), node.items.is_empty())
            } else {
                RenderedYamlValue::block(String::new())
            }
        }
        YamlValueNode::Decorated(node) => payload_layout(node.value.as_ref()),
        _ => RenderedYamlValue::inline(String::new()),
    }
}

fn ensure_layout_allowed(
    expression: &str,
    span: &tstring_syntax::SourceSpan,
    context: CollectionRenderContext,
    layout: RenderedLayout,
) -> BackendResult<()> {
    if context == CollectionRenderContext::FlowRequired && layout == RenderedLayout::Block {
        return Err(BackendError::parse_at(
            "yaml.parse",
            format!(
                "Interpolation {:?} produced a block YAML payload where flow-safe formatted text is required.",
                expression
            ),
            Some(span.clone()),
        ));
    }
    Ok(())
}

/// Validates `node` for data, or, for text, a node of formatted text that
/// text rendering writes as it is.
fn validate_value(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    profile: YamlProfile,
    node: &YamlValueNode,
    validation: &mut ValidationContext<'_>,
    plan: &mut DocumentContextPlan,
    context: CollectionRenderContext,
    mode: ValidationMode,
) -> BackendResult<()> {
    let visible = validation.definitions.len();
    let prepared_value = prepare_decorated_value(py, prepared, node, &plan.directives, false)?;
    let inner = prepared_value.inner;

    match inner {
        YamlValueNode::Mapping(node) => {
            let child_context = if node.flow {
                CollectionRenderContext::FlowRequired
            } else {
                CollectionRenderContext::BlockAllowed
            };
            // Data checks its keys as it builds them; text checks here the
            // keys it writes.
            let mut keys = (mode == ValidationMode::Text).then(YamlMappingKeys::default);
            for entry in &node.entries {
                let visible = validation.definitions.len();
                validate_key(py, prepared, profile, &entry.key, validation, plan, mode)?;
                if let Some(keys) = &mut keys {
                    let key = YamlMaterializer::with_definitions(
                        &plan.directives,
                        &mut validation.definitions[..visible],
                    )
                    .key(
                        &mut PyYamlInterpolations::new(py, prepared, profile, YamlOutput::Text),
                        &entry.key,
                    )?;
                    keys.insert(key, Some(&entry.key.span))?;
                }
                validate_value(
                    py,
                    prepared,
                    profile,
                    &entry.value,
                    validation,
                    plan,
                    child_context,
                    mode,
                )?;
            }
        }
        YamlValueNode::Sequence(node) => {
            let child_context = if node.flow {
                CollectionRenderContext::FlowRequired
            } else {
                CollectionRenderContext::BlockAllowed
            };
            for item in &node.items {
                validate_value(
                    py,
                    prepared,
                    profile,
                    item,
                    validation,
                    plan,
                    child_context,
                    mode,
                )?;
            }
        }
        YamlValueNode::Interpolation(node) => {
            let _ = validate_value_interpolation(
                py, prepared, profile, validation, plan, node, 0, context, mode,
            )?;
        }
        YamlValueNode::Scalar(YamlScalarNode::Alias(node)) => {
            let _ = validate_alias_name(py, prepared, validation, node)?;
        }
        YamlValueNode::Scalar(YamlScalarNode::Block(node)) => {
            let _ = assemble_chunks(py, prepared, &node.chunks, false)?;
        }
        YamlValueNode::Scalar(YamlScalarNode::DoubleQuoted(node)) => {
            let _ = assemble_chunks(py, prepared, &node.chunks, false)?;
        }
        YamlValueNode::Scalar(YamlScalarNode::SingleQuoted(node)) => {
            let _ = assemble_chunks(py, prepared, &node.chunks, false)?;
        }
        YamlValueNode::Scalar(YamlScalarNode::Plain(node)) => {
            let _ = assemble_chunks(py, prepared, &node.chunks, false)?;
        }
        YamlValueNode::Decorated(_) => {
            unreachable!("decorated values are unwrapped before validation")
        }
    }

    if let Some(name) = prepared_value.anchor_name {
        if mode == ValidationMode::Text {
            validation.define(
                name,
                YamlAnchoredNode::Owned(Box::new(node.clone())),
                visible,
            );
        } else {
            validation.anchors.insert(name, ());
        }
    }

    Ok(())
}

fn validate_key(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    profile: YamlProfile,
    node: &YamlKeyNode,
    validation: &mut ValidationContext<'_>,
    plan: &mut DocumentContextPlan,
    mode: ValidationMode,
) -> BackendResult<()> {
    match &node.value {
        YamlKeyValue::Interpolation(value) => {
            if prepared
                .formatted_text(py, value.interpolation_index, value.span.clone())?
                .is_none()
            {
                let _ = prepared.python_key(py, value)?;
            }
        }
        YamlKeyValue::Scalar(YamlScalarNode::Alias(node)) => {
            let name = assemble_chunks(py, prepared, &node.chunks, true)?;
            if !validation.anchors.contains_key(&name) {
                return Err(BackendError::semantic(format!(
                    "Rendered YAML contains unknown anchor {name:?} during text validation."
                )));
            }
        }
        YamlKeyValue::Scalar(YamlScalarNode::Block(node)) => {
            let _ = assemble_chunks(py, prepared, &node.chunks, false)?;
        }
        YamlKeyValue::Scalar(YamlScalarNode::DoubleQuoted(node)) => {
            let _ = assemble_chunks(py, prepared, &node.chunks, false)?;
        }
        YamlKeyValue::Scalar(YamlScalarNode::SingleQuoted(node)) => {
            let _ = assemble_chunks(py, prepared, &node.chunks, false)?;
        }
        YamlKeyValue::Scalar(YamlScalarNode::Plain(node)) => {
            let _ = assemble_chunks(py, prepared, &node.chunks, false)?;
        }
        YamlKeyValue::Complex(value) => {
            validate_value(
                py,
                prepared,
                profile,
                value,
                validation,
                plan,
                CollectionRenderContext::FlowRequired,
                mode,
            )?;
        }
    }
    Ok(())
}

fn render_value<'t>(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    profile: YamlProfile,
    node: &'t YamlValueNode,
    indent: usize,
    validation: &mut ValidationContext<'t>,
    plan: &mut DocumentContextPlan,
    context: CollectionRenderContext,
    mode: ValidationMode,
) -> BackendResult<RenderedYamlValue> {
    let visible = validation.definitions.len();
    let prepared_value = prepare_decorated_value(py, prepared, node, &plan.directives, true)?;
    let inner = prepared_value.inner;

    let rendered = match inner {
        YamlValueNode::Mapping(node) => {
            render_mapping(py, prepared, profile, node, indent, validation, plan)?
        }
        YamlValueNode::Sequence(node) => {
            render_sequence(py, prepared, profile, node, indent, validation, plan)?
        }
        YamlValueNode::Interpolation(node) => validate_value_interpolation(
            py, prepared, profile, validation, plan, node, indent, context, mode,
        )?,
        YamlValueNode::Scalar(YamlScalarNode::Alias(node)) => {
            let name = validate_alias_name(py, prepared, validation, node)?;
            RenderedYamlValue::inline(format!("*{name}"))
        }
        YamlValueNode::Scalar(YamlScalarNode::Block(node)) => RenderedYamlValue::inline(
            tstring_yaml::render_block_scalar(&mut PyYamlFragments { py, prepared }, node, indent)?,
        ),
        YamlValueNode::Scalar(YamlScalarNode::DoubleQuoted(node)) => RenderedYamlValue::inline(
            serde_json::to_string(&assemble_chunks(py, prepared, &node.chunks, false)?).unwrap(),
        ),
        YamlValueNode::Scalar(YamlScalarNode::SingleQuoted(node)) => {
            RenderedYamlValue::inline(format!(
                "'{}'",
                assemble_chunks(py, prepared, &node.chunks, false)?.replace('\'', "''")
            ))
        }
        YamlValueNode::Scalar(YamlScalarNode::Plain(node)) => RenderedYamlValue::inline(
            render_plain_scalar(py, prepared, node)?.into_text(prepared_value.tagged),
        ),
        YamlValueNode::Decorated(_) => {
            unreachable!("decorated values are unwrapped before rendering")
        }
    };
    if let Some(name) = prepared_value.anchor_name {
        validation.define(name, YamlAnchoredNode::Borrowed(node), visible);
    }
    if prepared_value.prefix.is_empty() {
        return Ok(rendered);
    }
    Ok(apply_rendered_prefix(prepared_value.prefix, rendered))
}

fn apply_rendered_prefix(prefix: String, rendered: RenderedYamlValue) -> RenderedYamlValue {
    if rendered.text.is_empty() {
        return RenderedYamlValue {
            properties_only: true,
            ..RenderedYamlValue::inline(prefix)
        };
    }
    if rendered.layout == RenderedLayout::Block {
        return RenderedYamlValue {
            text: format!("{prefix}\n{}", rendered.text),
            layout: RenderedLayout::Block,
            empty_collection: rendered.empty_collection,
            properties_only: false,
        };
    }
    RenderedYamlValue {
        text: format!("{prefix} {}", rendered.text),
        layout: rendered.layout,
        empty_collection: rendered.empty_collection,
        properties_only: false,
    }
}

fn render_mapping<'t>(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    profile: YamlProfile,
    node: &'t YamlMappingNode,
    indent: usize,
    validation: &mut ValidationContext<'t>,
    plan: &mut DocumentContextPlan,
) -> BackendResult<RenderedYamlValue> {
    // The keys are checked as they are written, from the node each written
    // key stands for.
    let mut keys = YamlMappingKeys::default();
    if node.flow {
        let mut entries = Vec::new();
        for entry in &node.entries {
            let key = render_key(py, prepared, profile, &entry.key, indent, validation, plan)?;
            keys.insert(key.node, Some(&entry.key.span))?;
            let rendered_value = render_value(
                py,
                prepared,
                profile,
                &entry.value,
                indent,
                validation,
                plan,
                CollectionRenderContext::FlowRequired,
                ValidationMode::Text,
            )?;
            entries.push(format!(
                "{}{} {}",
                key.text,
                flow_key_separator(key.properties_only),
                rendered_value.text
            ));
        }
        return Ok(RenderedYamlValue::flow(
            format!("{{ {} }}", entries.join(", ")),
            node.entries.is_empty(),
        ));
    }

    let mut rendered = String::new();
    for entry in &node.entries {
        let key = render_key(
            py,
            prepared,
            profile,
            &entry.key,
            indent + 2,
            validation,
            plan,
        )?;
        keys.insert(key.node, Some(&entry.key.span))?;
        let rendered_value = render_value(
            py,
            prepared,
            profile,
            &entry.value,
            indent + 2,
            validation,
            plan,
            CollectionRenderContext::BlockAllowed,
            ValidationMode::Text,
        )?;
        if matches!(entry.key.value, YamlKeyValue::Complex(_)) {
            push_yaml_section(
                &mut rendered,
                format!("{}? {}", " ".repeat(indent), key.text),
            );
            push_rendered_value_with_prefix(
                &mut rendered,
                format!("{}:", " ".repeat(indent)),
                rendered_value,
            );
            continue;
        }
        push_rendered_value_with_prefix(
            &mut rendered,
            format!("{}{}:", " ".repeat(indent), key.text),
            rendered_value,
        );
    }
    Ok(RenderedYamlValue::block(rendered))
}

fn render_sequence<'t>(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    profile: YamlProfile,
    node: &'t tstring_yaml::YamlSequenceNode,
    indent: usize,
    validation: &mut ValidationContext<'t>,
    plan: &mut DocumentContextPlan,
) -> BackendResult<RenderedYamlValue> {
    if node.flow {
        let items = node
            .items
            .iter()
            .map(|item| {
                render_value(
                    py,
                    prepared,
                    profile,
                    item,
                    indent,
                    validation,
                    plan,
                    CollectionRenderContext::FlowRequired,
                    ValidationMode::Text,
                )
                .map(|item| item.text)
            })
            .collect::<BackendResult<Vec<_>>>()?;
        return Ok(RenderedYamlValue::flow(
            format!("[ {} ]", items.join(", ")),
            node.items.is_empty(),
        ));
    }

    let mut rendered = String::new();
    for item in &node.items {
        let rendered_item = render_value(
            py,
            prepared,
            profile,
            item,
            indent + 2,
            validation,
            plan,
            CollectionRenderContext::BlockAllowed,
            ValidationMode::Text,
        )?;
        push_rendered_value_with_prefix(
            &mut rendered,
            format!("{}-", " ".repeat(indent)),
            rendered_item,
        );
    }
    Ok(RenderedYamlValue::block(rendered))
}

fn push_rendered_value_with_prefix(
    output: &mut String,
    prefix: String,
    rendered: RenderedYamlValue,
) {
    if rendered.layout == RenderedLayout::Block && !rendered.empty_collection {
        if let Some((first, rest)) = rendered.text.split_once('\n')
            && !first.starts_with(' ')
        {
            push_yaml_section(output, format!("{prefix} {first}"));
            if !rest.is_empty() {
                push_yaml_section(output, rest.to_owned());
            }
            return;
        }
        push_yaml_section(output, prefix);
        push_yaml_section(output, rendered.text);
        return;
    }

    push_yaml_section(output, format!("{prefix} {}", rendered.text));
}

/// Writes a mapping key, with the node that the written key stands for; a
/// complex key is indented by `indent`.
fn render_key<'t>(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    profile: YamlProfile,
    node: &'t YamlKeyNode,
    indent: usize,
    validation: &mut ValidationContext<'t>,
    plan: &mut DocumentContextPlan,
) -> BackendResult<RenderedKey> {
    match &node.value {
        YamlKeyValue::Interpolation(value) => {
            if let Some(formatted) =
                prepared.formatted_text(py, value.interpolation_index, value.span.clone())?
            {
                Ok(RenderedKey::new(
                    serde_json::to_string(&formatted).unwrap(),
                    YamlOwned::Value(ScalarOwned::String(formatted)),
                ))
            } else {
                let (text, node) = prepared.python_key(py, value)?;
                Ok(RenderedKey::new(text, node))
            }
        }
        YamlKeyValue::Scalar(YamlScalarNode::DoubleQuoted(value)) => {
            let text = assemble_chunks(py, prepared, &value.chunks, false)?;
            Ok(RenderedKey::new(
                serde_json::to_string(&text).unwrap(),
                scalar_node(
                    text,
                    ScalarStyle::DoubleQuoted,
                    yaml_chunks_have_interpolation(&value.chunks),
                ),
            ))
        }
        YamlKeyValue::Scalar(YamlScalarNode::SingleQuoted(value)) => {
            let text = assemble_chunks(py, prepared, &value.chunks, false)?;
            Ok(RenderedKey::new(
                format!("'{}'", text.replace('\'', "''")),
                scalar_node(
                    text,
                    ScalarStyle::SingleQuoted,
                    yaml_chunks_have_interpolation(&value.chunks),
                ),
            ))
        }
        YamlKeyValue::Scalar(YamlScalarNode::Plain(value)) => {
            let rendered = render_plain_scalar(py, prepared, value)?;
            let text = rendered.text(false);
            let node = if rendered.quoted {
                YamlOwned::Value(ScalarOwned::String(rendered.content))
            } else {
                // Unquoted text with an interpolation is written so that it
                // reads as a string (see `plain_scalar_fragment_needs_quotes`).
                scalar_node(
                    rendered.content,
                    ScalarStyle::Plain,
                    rendered.has_interpolation,
                )
            };
            Ok(RenderedKey::new(text, node))
        }
        YamlKeyValue::Scalar(YamlScalarNode::Alias(alias)) => {
            let name = validate_alias_name(py, prepared, validation, alias)?;
            let node = resolve_anchor_definition(
                &mut validation.definitions,
                &mut PyYamlInterpolations::new(py, prepared, profile, YamlOutput::Text),
                &plan.directives,
                &name,
            )?
            .ok_or_else(|| {
                BackendError::semantic(format!(
                    "Rendered YAML contains unknown anchor {name:?} during text validation."
                ))
            })?;
            Ok(RenderedKey::new(format!("*{name}"), node))
        }
        YamlKeyValue::Complex(value) => {
            let visible = validation.definitions.len();
            let rendered = render_value(
                py,
                prepared,
                profile,
                value,
                indent,
                validation,
                plan,
                CollectionRenderContext::FlowRequired,
                ValidationMode::Text,
            )?;
            let node = YamlMaterializer::with_definitions(
                &plan.directives,
                &mut validation.definitions[..visible],
            )
            .value(
                &mut PyYamlInterpolations::new(py, prepared, profile, YamlOutput::Text),
                value,
            )?;
            Ok(RenderedKey {
                properties_only: rendered.properties_only,
                ..RenderedKey::new(rendered.text, node)
            })
        }
        _ => Err(BackendError::semantic(
            "YAML keys must resolve to scalar values.",
        )),
    }
}

fn render_owned_value(
    value: &YamlOwned,
    indent: usize,
    context: CollectionRenderContext,
) -> BackendResult<RenderedYamlValue> {
    match value {
        YamlOwned::Value(value) => Ok(RenderedYamlValue::inline(render_owned_scalar(value))),
        YamlOwned::Representation(value, style, tag) => {
            render_owned_representation(value, *style, tag.as_ref())
        }
        YamlOwned::Sequence(values) => render_owned_sequence(values, indent, context),
        YamlOwned::Mapping(values) => render_owned_mapping(values, indent, context),
        YamlOwned::Tagged(_, _) => Err(BackendError::semantic(
            "Python interpolation produced an unexpected tagged YAML value during text rendering.",
        )),
        YamlOwned::Alias(_) => Err(BackendError::semantic(
            "Python interpolation produced an unexpected YAML alias during text rendering.",
        )),
        YamlOwned::BadValue => Ok(RenderedYamlValue::inline("null".to_owned())),
    }
}

fn render_owned_representation(
    value: &str,
    style: ScalarStyle,
    tag: Option<&Tag>,
) -> BackendResult<RenderedYamlValue> {
    if tag.is_some() {
        return Err(BackendError::semantic(
            "Python interpolation produced an unexpected tagged scalar representation during text rendering.",
        ));
    }
    let rendered = match style {
        ScalarStyle::Plain => value.to_owned(),
        ScalarStyle::DoubleQuoted => serde_json::to_string(value).unwrap(),
        ScalarStyle::SingleQuoted => format!("'{}'", value.replace('\'', "''")),
        ScalarStyle::Literal | ScalarStyle::Folded => {
            return Err(BackendError::semantic(
                "Python interpolation produced an unexpected block scalar representation during text rendering.",
            ));
        }
    };
    Ok(RenderedYamlValue::inline(rendered))
}

fn render_owned_sequence(
    values: &[YamlOwned],
    indent: usize,
    context: CollectionRenderContext,
) -> BackendResult<RenderedYamlValue> {
    if values.is_empty() {
        return Ok(RenderedYamlValue::flow("[]".to_owned(), true));
    }
    if context == CollectionRenderContext::FlowRequired {
        let items = values
            .iter()
            .map(|item| {
                render_owned_value(item, indent, CollectionRenderContext::FlowRequired)
                    .map(|item| item.text)
            })
            .collect::<BackendResult<Vec<_>>>()?;
        return Ok(RenderedYamlValue::flow(
            format!("[ {} ]", items.join(", ")),
            false,
        ));
    }

    let mut rendered = String::new();
    for item in values {
        let rendered_item =
            render_owned_value(item, indent + 2, CollectionRenderContext::BlockAllowed)?;
        push_rendered_value_with_prefix(
            &mut rendered,
            format!("{}-", " ".repeat(indent)),
            rendered_item,
        );
    }
    Ok(RenderedYamlValue::block(rendered))
}

fn render_owned_mapping(
    values: &MappingOwned,
    indent: usize,
    context: CollectionRenderContext,
) -> BackendResult<RenderedYamlValue> {
    if values.is_empty() {
        return Ok(RenderedYamlValue::flow("{}".to_owned(), true));
    }
    if context == CollectionRenderContext::FlowRequired {
        let mut entries = Vec::new();
        for (key, value) in values {
            let rendered_key = render_owned_key(key)?;
            let rendered_value =
                render_owned_value(value, indent, CollectionRenderContext::FlowRequired)?;
            entries.push(format!("{rendered_key}: {}", rendered_value.text));
        }
        return Ok(RenderedYamlValue::flow(
            format!("{{ {} }}", entries.join(", ")),
            false,
        ));
    }

    let mut rendered = String::new();
    for (key, value) in values {
        let rendered_key = render_owned_key(key)?;
        let rendered_value =
            render_owned_value(value, indent + 2, CollectionRenderContext::BlockAllowed)?;
        push_rendered_value_with_prefix(
            &mut rendered,
            format!("{}{}:", " ".repeat(indent), rendered_key),
            rendered_value,
        );
    }
    Ok(RenderedYamlValue::block(rendered))
}

fn render_owned_key(value: &YamlOwned) -> BackendResult<String> {
    match value {
        YamlOwned::Value(value) => Ok(render_owned_scalar(value)),
        YamlOwned::Representation(value, style, tag) => {
            render_owned_representation(value, *style, tag.as_ref()).map(|value| value.text)
        }
        YamlOwned::BadValue => Ok("null".to_owned()),
        other => Err(BackendError::semantic(format!(
            "Python interpolation produced an unsupported YAML key shape during text rendering: {other:?}"
        ))),
    }
}

fn render_owned_scalar(value: &ScalarOwned) -> String {
    match value {
        ScalarOwned::Null => "null".to_owned(),
        ScalarOwned::Boolean(value) => {
            if *value {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        ScalarOwned::Integer(value) => value.to_string(),
        // The text that whole-value floats get, so a float stays a float.
        ScalarOwned::FloatingPoint(value) => finite_float_string(value.into_inner()),
        ScalarOwned::String(value) => serde_json::to_string(value).unwrap(),
    }
}

/// A plain scalar as text rendering writes it.
struct RenderedPlainScalar {
    /// The text of the scalar, before any quoting.
    content: String,
    quoted: bool,
    has_interpolation: bool,
}

impl RenderedPlainScalar {
    /// The text of the scalar, of a node with a tag if `tagged`.
    fn text(&self, tagged: bool) -> String {
        if self.content.is_empty() {
            empty_plain_scalar_text(tagged).to_owned()
        } else if self.quoted {
            serde_json::to_string(&self.content).unwrap()
        } else {
            self.content.clone()
        }
    }

    fn into_text(self, tagged: bool) -> String {
        if self.content.is_empty() || self.quoted {
            self.text(tagged)
        } else {
            self.content
        }
    }
}

fn render_plain_scalar(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    node: &YamlPlainScalarNode,
) -> BackendResult<RenderedPlainScalar> {
    let has_interpolation = yaml_chunks_have_interpolation(&node.chunks);
    let content = assemble_chunks(py, prepared, &node.chunks, false)?
        .trim()
        .to_owned();
    let quoted = !content.is_empty()
        && (content.contains('\n')
            || (has_interpolation && plain_scalar_fragment_needs_quotes(&content)));
    Ok(RenderedPlainScalar {
        content,
        quoted,
        has_interpolation,
    })
}

fn push_yaml_section(output: &mut String, section: String) {
    if output.is_empty() {
        output.push_str(&section);
        return;
    }
    if !output.ends_with('\n') {
        output.push('\n');
    }
    output.push_str(&section);
}

fn assemble_chunks(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    chunks: &[YamlChunk],
    metadata: bool,
) -> BackendResult<String> {
    tstring_yaml::assemble_chunks(&mut PyYamlFragments { py, prepared }, chunks, metadata)
}

fn interpolation_fragment(
    py: Python<'_>,
    prepared: &mut YamlPreparedDocument<'_>,
    chunk: &YamlInterpolationNode,
    metadata: bool,
) -> BackendResult<String> {
    let fragment =
        match prepared.formatted_text(py, chunk.interpolation_index, chunk.span.clone())? {
            Some(formatted) => formatted,
            None => prepared.fragment_text(py, chunk)?,
        };
    if metadata && (fragment.is_empty() || fragment.chars().any(char::is_whitespace)) {
        return Err(BackendError::unrepresentable_at(
            "yaml.unrepresentable.metadata",
            format!(
                "Interpolation {:?} could not be rendered as YAML metadata because it produced whitespace or an empty value.",
                expression(prepared.template, chunk)
            ),
            Some(chunk.span.clone()),
        ));
    }
    Ok(fragment)
}

fn render_python_value(
    value: &Bound<'_, PyAny>,
    span: Option<tstring_syntax::SourceSpan>,
) -> BackendResult<String> {
    if value.is_none() {
        return Ok("null".to_owned());
    }
    if let Ok(value) = value.extract::<bool>() {
        return Ok(if value { "true" } else { "false" }.to_owned());
    }
    if let Some(value_text) = exact_integer_string(value).map_err(|err| {
        BackendError::unrepresentable_at(
            "yaml.unrepresentable.integer",
            format!("YAML interpolation could not be rendered as an exact integer: {err}"),
            span.clone(),
        )
    })? {
        return Ok(value_text);
    }
    if let Ok(value) = value.extract::<f64>() {
        if !value.is_finite() {
            return Err(BackendError::unrepresentable_at(
                "yaml.unrepresentable.float",
                "YAML interpolation resolved to a non-finite float, which this backend does not represent.",
                span,
            ));
        }
        return Ok(finite_float_string(value));
    }
    if let Ok(value) = value.extract::<String>() {
        return Ok(serde_json::to_string(&value).unwrap());
    }
    if let Ok(value) = value.downcast::<PyDateTime>() {
        return value
            .call_method0("isoformat")
            .and_then(|value| value.extract::<String>())
            .map_err(|err| {
                BackendError::unrepresentable_at(
                    "yaml.unrepresentable.datetime",
                    err.to_string(),
                    span,
                )
            });
    }
    if let Ok(value) = value.downcast::<PyDate>() {
        return value
            .call_method0("isoformat")
            .and_then(|value| value.extract::<String>())
            .map_err(|err| {
                BackendError::unrepresentable_at("yaml.unrepresentable.date", err.to_string(), span)
            });
    }
    if let Ok(value) = value.downcast::<PyTime>() {
        return value
            .call_method0("isoformat")
            .and_then(|value| value.extract::<String>())
            .map_err(|err| {
                BackendError::unrepresentable_at("yaml.unrepresentable.time", err.to_string(), span)
            });
    }
    if let Ok(list) = value.downcast::<PyList>() {
        let items = list
            .iter()
            .map(|item| render_python_value(&item, span.clone()))
            .collect::<BackendResult<Vec<_>>>()?;
        return Ok(format!("[ {} ]", items.join(", ")));
    }
    if let Ok(dict) = value.downcast::<PyDict>() {
        let mut entries = Vec::new();
        for (key, item) in dict.iter() {
            let key_rendered = if key.is_none()
                || key.extract::<String>().is_ok()
                || exact_integer_string(&key)
                    .map(|value| value.is_some())
                    .unwrap_or(false)
                || key.extract::<f64>().is_ok()
                || key.extract::<bool>().is_ok()
            {
                render_python_value(&key, span.clone())?
            } else {
                return Err(BackendError::unrepresentable_at(
                    "yaml.unrepresentable.key",
                    format!(
                        "YAML key interpolation resolved to unsupported key type {}.",
                        type_name(&key)
                    ),
                    span,
                ));
            };
            entries.push(format!(
                "{key_rendered}: {}",
                render_python_value(&item, span.clone())?
            ));
        }
        return Ok(format!("{{ {} }}", entries.join(", ")));
    }
    if let Ok(tuple) = value.downcast::<PyTuple>() {
        let items = tuple
            .iter()
            .map(|item| render_python_value(&item, span.clone()))
            .collect::<BackendResult<Vec<_>>>()?;
        return Ok(format!("[ {} ]", items.join(", ")));
    }
    Err(BackendError::unrepresentable_at(
        "yaml.unrepresentable.value",
        format!(
            "Interpolation could not be rendered as YAML from {}.",
            type_name(value)
        ),
        span,
    ))
}

fn type_name(value: &Bound<'_, PyAny>) -> String {
    value
        .get_type()
        .name()
        .ok()
        .and_then(|name| name.extract::<String>().ok())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn expression(template: &BoundTemplate, node: &YamlInterpolationNode) -> String {
    template.expression_label(node.interpolation_index)
}
