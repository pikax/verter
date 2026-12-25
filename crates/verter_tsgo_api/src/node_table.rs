//! The binary syntax tree the engine answers `getSourceFile` with, read in
//! place (`dist/api/node/protocol.js`).
//!
//! The tree is a table of fixed-size records in depth-first order, so a node's
//! children follow it and each names its next sibling. A list of nodes (the
//! statements of a block, the arguments of a call) is a record of its own
//! between the parent and the elements.

use crate::error::{TsgoApiError, TsgoApiResult};

const PROTOCOL_VERSION: u32 = 9;
const NODES_OFFSET: usize = 40;
const HEADER_SIZE: usize = 64;
const NODE_SIZE: usize = 28;
const LIST: u32 = u32::MAX;
const DATA_TYPE: u32 = 0xc000_0000;
const DATA_TYPE_CHILDREN: u32 = 0;

/// The syntax tree of one file.
#[derive(Debug)]
pub struct NodeTable {
    bytes: Vec<u8>,
    nodes: usize,
}

/// A node of the [`NodeTable`] it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(u32);

impl NodeId {
    /// The source file itself.
    pub const ROOT: Self = Self(1);
}

impl NodeTable {
    /// Take the bytes of an answer, refusing those of another protocol version.
    pub fn new(bytes: Vec<u8>) -> TsgoApiResult<Self> {
        let refused = |reason: String| TsgoApiError::Codec(format!("syntax tree: {reason}"));
        if bytes.len() < HEADER_SIZE {
            return Err(refused(format!("{} bytes are no header", bytes.len())));
        }
        let version = word(&bytes, 0) >> 24;
        if version != PROTOCOL_VERSION {
            return Err(refused(format!(
                "protocol version {version} is not {PROTOCOL_VERSION}"
            )));
        }
        let nodes = word(&bytes, NODES_OFFSET) as usize;
        // The null record and the source file.
        if bytes.len() < nodes.saturating_add(2 * NODE_SIZE) {
            return Err(refused(format!("no source file at offset {nodes}")));
        }
        Ok(Self { bytes, nodes })
    }

    /// The node at `index` of the table, as the engine's handles name it.
    pub fn node(&self, index: u32) -> Option<NodeId> {
        let end = (index as usize)
            .checked_add(1)?
            .checked_mul(NODE_SIZE)?
            .checked_add(self.nodes)?;
        (index != 0 && end <= self.bytes.len()).then_some(NodeId(index))
    }

    /// The handle requests name `node` of the file at `path` by.
    pub fn handle(&self, node: NodeId, path: &str) -> String {
        format!("{}.{}.{path}", node.0, self.kind(node))
    }

    /// The `SyntaxKind` of `node`.
    pub fn kind(&self, node: NodeId) -> u32 {
        self.field(node, 0)
    }

    /// Whether `node` only holds the elements of a list.
    pub fn is_list(&self, node: NodeId) -> bool {
        self.kind(node) == LIST
    }

    /// The UTF-16 offset `node` starts at, white space and comments before it
    /// included.
    pub fn full_start(&self, node: NodeId) -> u32 {
        self.field(node, 4)
    }

    /// The UTF-16 offset `node` ends at.
    pub fn end(&self, node: NodeId) -> u32 {
        self.field(node, 8)
    }

    /// The `NodeFlags` of `node`.
    pub fn flags(&self, node: NodeId) -> u32 {
        self.field(node, 24)
    }

    /// The node `node` is a part of, never a list.
    pub fn parent(&self, node: NodeId) -> Option<NodeId> {
        let mut parent = self.node(self.field(node, 16))?;
        while self.is_list(parent) {
            parent = self.node(self.field(parent, 16))?;
        }
        Some(parent)
    }

    /// The parts of `node` in order, the lists among them as they are.
    pub fn children(&self, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let first = self
            .node(node.0 + 1)
            .filter(|first| self.field(*first, 16) == node.0);
        // Siblings stand in ascending order, so the walk ends.
        std::iter::successors(first, |child| {
            self.node(self.field(*child, 12))
                .filter(|next| next.0 > child.0)
        })
    }

    /// The part of `node` at `position` among the parts its kind can have, for
    /// the kinds that say which of them are there.
    pub fn part(&self, node: NodeId, position: u32) -> Option<NodeId> {
        let data = self.field(node, 20);
        if data & DATA_TYPE != DATA_TYPE_CHILDREN || data & (1 << position) == 0 {
            return None;
        }
        let before = data & ((1 << position) - 1);
        self.children(node).nth(before.count_ones() as usize)
    }

    fn field(&self, node: NodeId, offset: usize) -> u32 {
        word(
            &self.bytes,
            self.nodes + node.0 as usize * NODE_SIZE + offset,
        )
    }
}

fn word(bytes: &[u8], at: usize) -> u32 {
    let mut word = [0; 4];
    word.copy_from_slice(&bytes[at..at + 4]);
    u32::from_le_bytes(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table of `(kind, start, end, next, parent, data)` records after the
    /// null one.
    fn table(version: u32, records: &[[u32; 6]]) -> Vec<u8> {
        let mut words = vec![0; HEADER_SIZE / 4 + NODE_SIZE / 4];
        words[0] = version << 24;
        words[NODES_OFFSET / 4] = HEADER_SIZE as u32;
        for record in records {
            words.extend(record);
            words.push(0);
        }
        words.into_iter().flat_map(u32::to_le_bytes).collect()
    }

    #[test]
    fn a_tree_is_walked_through_its_lists() {
        // `f(a)` as a file of one list holding a call with a callee and a list.
        let tree = NodeTable::new(table(
            PROTOCOL_VERSION,
            &[
                [308, 0, 4, 0, 0, 1],
                [LIST, 0, 4, 0, 1, 1],
                [215, 0, 4, 0, 2, 0b1001],
                [79, 0, 1, 5, 3, 0x4000_0000],
                [LIST, 2, 3, 0, 3, 1],
                [79, 2, 3, 0, 5, 0x4000_0000],
            ],
        ))
        .unwrap();
        let only = |node| {
            let mut children = tree.children(node);
            let child = children.next().unwrap();
            assert_eq!(children.next(), None);
            child
        };
        let statements = only(NodeId::ROOT);
        assert!(tree.is_list(statements));
        let call = only(statements);
        assert_eq!(tree.handle(call, "/a.ts"), "3.215./a.ts");
        assert_eq!(tree.parent(call), Some(NodeId::ROOT));
        assert_eq!(tree.children(call).count(), 2);
        let arguments = tree.part(call, 3).unwrap();
        assert!(tree.is_list(arguments));
        let argument = only(arguments);
        assert_eq!((tree.full_start(argument), tree.end(argument)), (2, 3));
        assert_eq!(tree.parent(argument), Some(call));
        assert_eq!(tree.children(argument).next(), None);
        assert_eq!(tree.part(call, 1), None);
        assert_eq!(tree.part(argument, 0), None);
        assert_eq!(tree.node(0), None);
        assert_eq!(tree.node(7), None);
    }

    #[test]
    fn bytes_of_another_shape_are_refused() {
        let file = [[308, 0, 0, 0, 0, 0]];
        assert!(NodeTable::new(table(PROTOCOL_VERSION, &file)).is_ok());
        assert!(NodeTable::new(table(PROTOCOL_VERSION + 1, &file)).is_err());
        assert!(NodeTable::new(table(PROTOCOL_VERSION, &[])).is_err());
        assert!(NodeTable::new(Vec::new()).is_err());
    }
}
