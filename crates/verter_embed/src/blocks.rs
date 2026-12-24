//! The component's top-level blocks, from the parser's inventory.

use verter_language::{
    AttributeName, AttributeValue, CarrierAttribute, CarrierBlock, CarrierBlockInventory,
    ScriptRole, SectionRole, SourceSpan, TaggedSyntax,
};

use crate::model::{Attribute, Block, BlockKind, ByteRange};
use crate::session::Session;

/// One block, with the parser facts later steps read.
pub(crate) struct ParsedBlock {
    pub(crate) block: Block,
    /// Whether the block's content comes from another file.
    pub(crate) external: bool,
}

pub(crate) fn blocks(session: &Session) -> Vec<ParsedBlock> {
    let Some(structure) = session.host.registered_file_structure(&session.paths.file) else {
        return Vec::new();
    };
    let inventory = structure.inventory();
    let source = &*session.source;
    inventory
        .blocks()
        .iter()
        .filter_map(|block| match block {
            CarrierBlock::Section { role, syntax, .. } => {
                Some(section(inventory, source, role, syntax))
            }
            CarrierBlock::MarkupRoot { .. } => None,
        })
        .collect()
}

fn section(
    inventory: &CarrierBlockInventory,
    source: &str,
    role: &SectionRole,
    syntax: &TaggedSyntax,
) -> ParsedBlock {
    let block = Block {
        kind: match role {
            SectionRole::TemplateHost => BlockKind::Template,
            SectionRole::Script {
                role: ScriptRole::Setup,
                ..
            } => BlockKind::ScriptSetup,
            SectionRole::Script { .. } => BlockKind::Script,
            SectionRole::Style { .. } => BlockKind::Style,
            SectionRole::Custom { .. } => BlockKind::Custom,
        },
        name: range(syntax.authored_name.span).slice(source).to_owned(),
        attributes: syntax
            .attributes
            .iter()
            .filter_map(|authored| attribute(inventory, source, authored))
            .collect(),
        range: range(syntax.full_span),
        content_range: range(syntax.content_span),
    };
    ParsedBlock {
        external: block.kind != BlockKind::Custom && block.attribute("src").is_some(),
        block,
    }
}

fn attribute(
    inventory: &CarrierBlockInventory,
    source: &str,
    authored: &CarrierAttribute,
) -> Option<Attribute> {
    let CarrierAttribute::Named {
        name: AttributeName { name_span, .. },
        value,
        full_span,
        ..
    } = authored
    else {
        // Vue has no directives, spreads or attachments on a block's own tag.
        return None;
    };
    let name_range = range(*name_span);
    Some(Attribute {
        name: name_range.slice(source).to_owned(),
        value: inventory
            .decode_attribute_value(authored)
            .ok()
            .flatten()
            .map(|value| value.into_owned()),
        range: range(*full_span),
        name_range,
        value_range: match value {
            AttributeValue::Static { inner_span, .. } => Some(range(*inner_span)),
            _ => None,
        },
    })
}

pub(crate) fn range(span: SourceSpan) -> ByteRange {
    ByteRange::new(span.start as usize, span.end as usize)
}
