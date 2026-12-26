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
    let mut blocks = Vec::new();
    let mut markup: Option<ByteRange> = None;
    for block in inventory.blocks() {
        match block {
            CarrierBlock::Section { role, syntax, .. } => {
                blocks.extend(markup.take().and_then(|run| markup_block(source, run)));
                blocks.push(section(inventory, source, session.svelte, role, syntax));
            }
            CarrierBlock::MarkupRoot { node, .. } => {
                let node = &inventory.markup().nodes()[node.0 as usize];
                let node = range(node.kind.full_span());
                let start = markup.map_or(node.start, |run| run.start);
                markup = Some(ByteRange::new(start, node.end));
            }
        }
    }
    blocks.extend(markup.and_then(|run| markup_block(source, run)));
    blocks
}

/// The opening tag of the block the engine calls `token`.
pub(crate) fn opening_tag(session: &Session, token: &str) -> Option<ByteRange> {
    let structure = session
        .host
        .registered_file_structure(&session.paths.file)?;
    let mut blocks = structure.inventory().blocks().iter();
    blocks.find_map(|block| {
        let CarrierBlock::Section { syntax, .. } = block else {
            return None;
        };
        let named = structure.public_block_token(&structure.block_ref(block.id())?)?;
        (named.to_string() == token).then(|| {
            ByteRange::new(
                range(syntax.full_span).start,
                range(syntax.content_span).start,
            )
        })
    })
}

/// The stretch of markup at `run`, unless it is only space.
fn markup_block(source: &str, run: ByteRange) -> Option<ParsedBlock> {
    let text = run.slice(source);
    let kept = text.trim();
    if kept.is_empty() {
        return None;
    }
    let start = run.start + (text.len() - text.trim_start().len());
    let range = ByteRange::new(start, start + kept.len());
    Some(ParsedBlock {
        block: Block {
            kind: BlockKind::Markup,
            name: String::new(),
            attributes: Vec::new(),
            range,
            content_range: range,
        },
        external: false,
    })
}

fn section(
    inventory: &CarrierBlockInventory,
    source: &str,
    svelte: bool,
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
            SectionRole::Script {
                role: ScriptRole::Module,
                ..
            } if svelte => BlockKind::ScriptModule,
            // In Vue the module script is the one without `setup`.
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
        // A block's own tag takes no directives, spreads or attachments.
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
