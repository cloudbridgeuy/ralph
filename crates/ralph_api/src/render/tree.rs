use crate::render::{empty_compact, escape, pill, PillShape, Tone};

/// A half-open range of entries `lo..hi` inside a thread of `total` entries.
pub struct Extent {
    pub lo: usize,
    pub hi: usize,
    pub total: usize,
}

#[derive(Default)]
pub enum Summary<'a> {
    #[default]
    Empty,
    Text(&'a str),
    Pending,
}

#[derive(Default)]
pub struct Cells<'a> {
    pub count: Option<usize>,
    pub extent: Option<Extent>,
    pub summary: Summary<'a>,
}

pub enum TreeNode<'a> {
    Branch {
        label: &'a str,
        cells: Cells<'a>,
        expanded: bool,
        children: Vec<TreeNode<'a>>,
    },
    Leaf {
        label: &'a str,
        cells: Cells<'a>,
    },
    Row(String),
}

const CHEVRON: &str = "<svg class=\"chev\" viewBox=\"0 0 8 8\" aria-hidden=\"true\"><path d=\"M2.5 1l3.5 3-3.5 3\"/></svg>";

fn guides(level: usize) -> String {
    "<span class=\"g\"></span>".repeat(level.saturating_sub(1))
}

/// The bar is 100 units wide whatever the cell width, and a span is never thinner than this.
const MIN_SPAN: f64 = 1.0;

/// Returns the start and width of the span, in percent of the track.
fn extent_geometry(extent: &Extent) -> Option<(f64, f64)> {
    if extent.total == 0 || extent.lo >= extent.hi || extent.lo >= extent.total {
        return None;
    }
    let percent = |entries: usize| entries as f64 * 100.0 / extent.total as f64;
    let width = percent(extent.hi.min(extent.total) - extent.lo).max(MIN_SPAN);
    let start = percent(extent.lo).min(100.0 - width);
    Some((start, width))
}

fn number(value: f64) -> String {
    // Half up, as Math.round. Extent values are never negative, so this equals half away from zero.
    ((value * 100.0).round() / 100.0).to_string()
}

fn extent_html(extent: Option<&Extent>) -> String {
    match extent.and_then(extent_geometry) {
        Some((x, width)) => format!(
            "<svg class=\"extent\" viewBox=\"0 0 100 6\" preserveAspectRatio=\"none\" aria-hidden=\"true\"><rect class=\"track\" y=\"2\" width=\"100\" height=\"2\"/><rect class=\"span\" x=\"{}\" width=\"{}\" height=\"6\"/></svg>",
            number(x),
            number(width)
        ),
        None => "<span class=\"extent\"></span>".to_string(),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn summary_html(summary: &Summary) -> String {
    match summary {
        Summary::Empty => String::new(),
        Summary::Text(text) => escape(&one_line(text)),
        Summary::Pending => pill(Tone::Neutral, PillShape::Square, None, "pending"),
    }
}

fn cells_html(cells: &Cells) -> String {
    let count = cells.count.map(|n| n.to_string()).unwrap_or_default();
    let summary = summary_html(&cells.summary);
    format!(
        "<span class=\"n\">{count}</span>{}<span class=\"sum\">{summary}</span>",
        extent_html(cells.extent.as_ref())
    )
}

fn item(node: &TreeNode, level: usize) -> String {
    match node {
        TreeNode::Branch {
            label,
            cells,
            expanded,
            children,
        } => {
            let group = if children.is_empty() {
                String::new()
            } else {
                format!("<ul role=\"group\">{}</ul>", items(children, level + 1))
            };
            format!(
                "<li role=\"treeitem\" aria-expanded=\"{expanded}\" aria-level=\"{level}\"><button type=\"button\">{}{CHEVRON}<span class=\"id\" translate=\"no\">{}</span></button>{}{group}</li>",
                guides(level),
                escape(label),
                cells_html(cells)
            )
        }
        TreeNode::Leaf { label, cells } => format!(
            "<li role=\"treeitem\" aria-level=\"{level}\"><span class=\"label\">{}<span class=\"chev\"></span><span class=\"id\" translate=\"no\">{}</span></span>{}</li>",
            guides(level),
            escape(label),
            cells_html(cells)
        ),
        TreeNode::Row(html) => format!("<li role=\"none\">{html}</li>"),
    }
}

fn items(nodes: &[TreeNode], level: usize) -> String {
    nodes.iter().map(|node| item(node, level)).collect()
}

pub fn tree(nodes: &[TreeNode]) -> String {
    if nodes.is_empty() {
        return format!("<r-tree>{}</r-tree>", empty_compact("Nothing to show"));
    }
    format!(
        "<r-tree><ul role=\"tree\">{}</ul></r-tree>",
        items(nodes, 1)
    )
}

#[cfg(test)]
mod tests {
    use super::{extent_geometry, tree, Cells, Extent, Summary, TreeNode};
    use crate::render::golden::{assert_golden, hostile_text};

    fn leaf<'a>(label: &'a str) -> TreeNode<'a> {
        TreeNode::Leaf {
            label,
            cells: Cells::default(),
        }
    }

    fn branch<'a>(label: &'a str, expanded: bool, children: Vec<TreeNode<'a>>) -> TreeNode<'a> {
        TreeNode::Branch {
            label,
            cells: Cells::default(),
            expanded,
            children,
        }
    }

    #[test]
    fn no_nodes_shows_the_empty_state() {
        assert_golden("tree_empty", &tree(&[]));
    }

    #[test]
    fn collapsed_branch_keeps_its_children_and_says_so() {
        let nodes = [branch("Old", false, vec![leaf("hidden")])];
        let html = tree(&nodes);
        assert!(html.contains("aria-expanded=\"false\""));
        assert!(html.contains("hidden"));
        assert_golden("tree_collapsed", &html);
    }

    #[test]
    fn levels_count_from_one_and_each_level_below_adds_a_guide() {
        let nodes = [branch("a", true, vec![branch("b", true, vec![leaf("c")])])];
        let html = tree(&nodes);
        for level in 1..=3 {
            assert!(html.contains(&format!("aria-level=\"{level}\"")), "{level}");
        }
        assert!(!html.contains("aria-level=\"4\""));
        assert_eq!(html.matches("<span class=\"g\"></span>").count(), 3);
    }

    #[test]
    fn a_branch_without_children_has_no_group() {
        let nodes = [branch("a", true, vec![])];
        assert!(!tree(&nodes).contains("role=\"group\""));
    }

    #[test]
    fn a_row_node_is_not_a_treeitem() {
        let nodes = [TreeNode::Row("<r-error role=\"alert\">x</r-error>".into())];
        let html = tree(&nodes);
        assert!(html.contains("<li role=\"none\"><r-error"));
        assert!(!html.contains("treeitem"));
    }

    #[test]
    fn hostile_text_is_escaped() {
        let nodes = [TreeNode::Branch {
            label: hostile_text(),
            cells: Cells {
                count: Some(1),
                summary: Summary::Text(hostile_text()),
                ..Cells::default()
            },
            expanded: true,
            children: vec![leaf(hostile_text())],
        }];
        let html = tree(&nodes);
        assert!(!html.contains("<script"));
        assert_golden("tree_hostile", &html);
    }

    fn extent(lo: usize, hi: usize, total: usize) -> Extent {
        Extent { lo, hi, total }
    }

    fn row_with(extent: Option<Extent>) -> String {
        tree(&[TreeNode::Leaf {
            label: "x",
            cells: Cells {
                extent,
                ..Cells::default()
            },
        }])
    }

    #[test]
    fn the_extent_is_a_percent_of_the_thread() {
        for (name, span, expected) in [
            ("first half", extent(0, 50, 100), (0.0, 50.0)),
            ("middle", extent(25, 75, 100), (25.0, 50.0)),
            ("past the total", extent(90, 500, 100), (90.0, 10.0)),
        ] {
            assert_eq!(extent_geometry(&span), Some(expected), "{name}");
        }
    }

    #[test]
    fn a_one_entry_node_in_a_huge_thread_keeps_a_visible_span() {
        for lo in [0, 2_500, 4_999] {
            let (x, width) = extent_geometry(&extent(lo, lo + 1, 5_000)).unwrap();
            assert!(width >= 1.0, "{lo}: {width}");
            assert!(x >= 0.0 && x + width <= 100.0, "{lo}: {x} {width}");
        }
        let (_, width) = extent_geometry(&extent(0, 1, 1_000_000)).unwrap();
        assert!(width >= 1.0);
    }

    #[test]
    fn a_degenerate_extent_draws_no_bar() {
        for bad in [
            extent(0, 1, 0),
            extent(5, 5, 10),
            extent(7, 3, 10),
            extent(10, 12, 10),
        ] {
            assert_eq!(extent_geometry(&bad), None);
        }
        assert!(row_with(Some(extent(5, 5, 10))).contains("<span class=\"extent\"></span>"));
    }

    #[test]
    fn a_tie_rounds_half_up_like_the_script() {
        let html = row_with(Some(extent(1, 2, 800)));
        assert!(html.contains("x=\"0.13\""), "{html}");
        assert_eq!(super::number(2.5), "2.5");
        assert_eq!(super::number(0.005), "0.01");
    }

    #[test]
    fn rows_with_an_extent_bar() {
        let nodes = [TreeNode::Branch {
            label: "0-31",
            cells: Cells {
                count: Some(32),
                summary: Summary::Text("Early work"),
                extent: Some(extent(0, 32, 45)),
            },
            expanded: true,
            children: vec![TreeNode::Leaf {
                label: "#40 user",
                cells: Cells::default(),
            }],
        }];
        assert_golden("tree_extent", &tree(&nodes));
    }

    #[test]
    fn a_multi_line_summary_renders_on_one_line() {
        let html = tree(&[TreeNode::Leaf {
            label: "x",
            cells: Cells {
                summary: Summary::Text("a\n\n  b\t c "),
                ..Cells::default()
            },
        }]);
        assert!(html.contains("<span class=\"sum\">a b c</span>"));
    }

    #[test]
    fn rows_with_text_pending_and_no_summary() {
        let nodes = [TreeNode::Branch {
            label: "0-7",
            cells: Cells {
                count: Some(8),
                summary: Summary::Pending,
                ..Cells::default()
            },
            expanded: true,
            children: vec![
                TreeNode::Leaf {
                    label: "#0 user",
                    cells: Cells {
                        summary: Summary::Text("hello"),
                        ..Cells::default()
                    },
                },
                leaf("#1 assistant"),
            ],
        }];
        assert_golden("tree_pending", &tree(&nodes));
    }
}
