use ralph_core::chat_memory::{root_view, Entry, Node, Tree};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeStats {
    pub depth: usize,
    pub children: usize,
    pub blocks: usize,
    pub summarised: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeStats {
    pub entries: usize,
    pub blocks: usize,
    pub summarised: usize,
    pub last_at: Option<String>,
}

pub(crate) fn node_stats(node: &Node, tree: &Tree) -> NodeStats {
    let size = node.size();
    let blocks = size.saturating_sub(1);
    let summarised = tree
        .keys()
        .filter(|key| key.size() >= 2 && key.lo >= node.lo && key.hi <= node.hi)
        .count();
    NodeStats {
        depth: size.checked_ilog2().unwrap_or(0) as usize,
        children: if size >= 2 { 2 } else { 0 },
        blocks,
        summarised,
    }
}

pub(crate) fn is_folded(stats: &NodeStats) -> bool {
    stats.blocks >= 1 && stats.summarised == 0
}

pub(crate) fn tree_stats(entries: &[Entry], tree: &Tree) -> TreeStats {
    let roots = root_view(entries.len(), tree);
    let (blocks, summarised) = roots
        .iter()
        .map(|view| node_stats(&view.node, tree))
        .fold((0, 0), |(blocks, summarised), stats| {
            (blocks + stats.blocks, summarised + stats.summarised)
        });
    TreeStats {
        entries: entries.len(),
        blocks,
        summarised,
        last_at: entries.last().map(|entry| entry.at.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(lo: usize, hi: usize) -> Node {
        Node::new(lo, hi).unwrap()
    }

    fn tree(nodes: &[Node]) -> Tree {
        nodes.iter().map(|n| (*n, "s".to_string())).collect()
    }

    #[test]
    fn node_stats_count_the_blocks_and_summaries_below() {
        let summarised = tree(&[node(0, 8), node(0, 4), node(8, 12)]);
        for (name, at, tree, [depth, children, blocks, summarised]) in [
            ("two summaries", node(0, 8), summarised, [3, 2, 7, 2]),
            ("no summary", node(0, 4), Tree::new(), [2, 2, 3, 0]),
            ("one entry", node(5, 6), Tree::new(), [0, 0, 0, 0]),
        ] {
            let expected = NodeStats {
                depth,
                children,
                blocks,
                summarised,
            };
            assert_eq!(node_stats(&at, &tree), expected, "{name}");
        }
    }

    #[test]
    fn only_a_block_without_any_summary_is_folded() {
        for (name, at, summaries, folded) in [
            ("no summary", node(0, 4), &[][..], true),
            ("one below", node(0, 8), &[node(2, 4)], false),
            ("only its own", node(0, 4), &[node(0, 4)], false),
            ("one entry", node(5, 6), &[], false),
        ] {
            let stats = node_stats(&at, &tree(summaries));
            assert_eq!(is_folded(&stats), folded, "{name}");
        }
    }
}
