use super::{group, text};
use crate::render::{error_with, tree, Cells, ErrorParts, Extent, Summary, TreeNode};

const HOSTILE: &str = "</r-tree><script>alert(\"x\")</script> 'quote' & \"double\"";

fn spanned(mut node: TreeNode<'_>, lo: usize, hi: usize, total: usize) -> TreeNode<'_> {
    if let TreeNode::Branch { cells, .. } | TreeNode::Leaf { cells, .. } = &mut node {
        cells.extent = Some(Extent { lo, hi, total });
    }
    node
}

fn cells(summary: Option<&str>) -> Cells<'_> {
    Cells {
        summary: summary.map_or(Summary::Empty, Summary::Text),
        ..Cells::default()
    }
}

fn branch<'a>(
    label: &'a str,
    count: usize,
    expanded: bool,
    children: Vec<TreeNode<'a>>,
) -> TreeNode<'a> {
    TreeNode::Branch {
        label,
        cells: Cells {
            count: Some(count),
            ..Cells::default()
        },
        expanded,
        children,
    }
}

fn leaf<'a>(label: &'a str, summary: Option<&'a str>) -> TreeNode<'a> {
    TreeNode::Leaf {
        label,
        cells: cells(summary),
    }
}

fn earlier(expanded: bool) -> Vec<TreeNode<'static>> {
    vec![branch(
        "Earlier work",
        48,
        expanded,
        vec![leaf("Ported the nap pass", None)],
    )]
}

fn sparse() -> Vec<TreeNode<'static>> {
    vec![
        branch(
            "Session summary",
            12,
            true,
            vec![leaf("Chose SQLite for the store", Some("decision"))],
        ),
        branch(
            "Earlier work",
            48,
            false,
            vec![leaf("Ported the nap pass", None)],
        ),
        leaf("Open question on token limits", None),
    ]
}

fn dense() -> Vec<TreeNode<'static>> {
    vec![branch(
        "Memory root",
        212,
        true,
        vec![
            spanned(
                branch(
                    "Week 1",
                    90,
                    true,
                    vec![
                        branch(
                            "Monday",
                            30,
                            true,
                            vec![
                                leaf("Set up the workspace", None),
                                leaf("Wrote the clap router", Some("done")),
                                leaf("Fixed the flaky timer test", None),
                            ],
                        ),
                        branch(
                            "Tuesday",
                            60,
                            false,
                            vec![leaf("Reworked the stream collector", None)],
                        ),
                    ],
                ),
                0,
                90,
                212,
            ),
            spanned(
                branch(
                    "Week 2",
                    122,
                    true,
                    vec![
                        branch(
                            "Thursday",
                            40,
                            true,
                            vec![leaf("Added the wire proxy", Some("merged"))],
                        ),
                        leaf("Reviewed the release notes", None),
                    ],
                ),
                90,
                212,
                212,
            ),
            leaf("Parked the thread merge idea", None),
        ],
    )]
}

fn pending() -> Vec<TreeNode<'static>> {
    let waiting = |label| TreeNode::Branch {
        label,
        cells: Cells {
            count: Some(8),
            summary: Summary::Pending,
            ..Cells::default()
        },
        expanded: true,
        children: vec![],
    };
    vec![
        waiting("0-7"),
        TreeNode::Leaf {
            label: "#8 user",
            cells: Cells {
                summary: Summary::Text("a one-entry block shows its text"),
                ..Cells::default()
            },
        },
    ]
}

pub(super) fn trees(very_long_summary: &str) -> String {
    let unbroken = "memory-summary-".repeat(34);
    let failed = vec![
        branch(
            "Session summary",
            12,
            true,
            vec![TreeNode::Row(error_with(&ErrorParts {
                what: "Could not load the children",
                next: Some("Retry"),
                compact: true,
                ..ErrorParts::default()
            }))],
        ),
        leaf("Open question on token limits", None),
    ];
    let long = vec![
        branch(&unbroken, 1, true, vec![leaf(&unbroken, None)]),
        TreeNode::Branch {
            label: very_long_summary,
            cells: Cells {
                count: Some(1200),
                summary: Summary::Text(very_long_summary),
                ..Cells::default()
            },
            expanded: true,
            children: vec![],
        },
    ];
    let hostile = vec![TreeNode::Branch {
        label: HOSTILE,
        cells: Cells {
            count: Some(1),
            summary: Summary::Text(HOSTILE),
            ..Cells::default()
        },
        expanded: true,
        children: vec![leaf(HOSTILE, None)],
    }];
    group(
        "r-tree",
        &[
            ("empty", tree(&[])),
            ("sparse", tree(&sparse())),
            ("dense", tree(&dense())),
            ("error", tree(&failed)),
            ("very-long", tree(&long)),
            ("collapsed", tree(&earlier(false))),
            ("expanded", tree(&earlier(true))),
            ("hostile", tree(&hostile)),
            ("pending", tree(&pending())),
            (
                "focus",
                format!(
                    "{}{}",
                    text("Press Tab to reach a row. The focused row shows an outline."),
                    tree(&earlier(false))
                ),
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use crate::assets::APP_CSS;

    #[test]
    fn app_css_styles_the_tree() {
        for needle in [
            "r-tree ",
            "[aria-expanded=\"false\"]",
            ":focus-visible",
            "overflow-wrap: anywhere",
        ] {
            assert!(APP_CSS.contains(needle), "{needle}");
        }
        assert!(APP_CSS.contains("r-tree button:focus-visible"));
    }
}
