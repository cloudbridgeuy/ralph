use ralph_core::chat_memory::{root_view, Node, Tree};

fn parent(node: &Node) -> Option<Node> {
    let size = node.size().checked_mul(2)?;
    let lo = node.lo - node.lo % size;
    Node::new(lo, lo + size).ok()
}

fn contains(outer: &Node, inner: &Node) -> bool {
    outer.lo <= inner.lo && inner.hi <= outer.hi
}

pub(crate) fn zoom_path(total: usize, node: &Node) -> Vec<String> {
    let Some(root) = root_view(total, &Tree::new())
        .into_iter()
        .map(|view| view.node)
        .find(|root| contains(root, node))
    else {
        return Vec::new();
    };
    let mut path = vec![node.id()];
    let mut current = *node;
    while current != root {
        let Some(up) = parent(&current) else {
            return Vec::new();
        };
        path.push(up.id());
        current = up;
    }
    path.reverse();
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(lo: usize, hi: usize) -> Node {
        Node::new(lo, hi).unwrap()
    }

    #[test]
    fn zoom_path_starts_at_the_root_that_holds_the_node() {
        assert_eq!(zoom_path(45, &node(44, 45)), ["44"]);
        assert_eq!(zoom_path(45, &node(40, 42)), ["40-43", "40-41"]);
        assert!(zoom_path(3, &node(0, 8)).is_empty());
    }
}
