use ralph_core::table_fit::{table_layout, Layout};
use termimad::minimad::{Alignment, Compound};
use termimad::{CompositeKind, FmtComposite, FmtLine, FmtTableRow, MadSkin, Spacing};

use super::wrap::{break_lines, columns, slice_compounds, wrap_composite};

pub(super) fn fit_table<'s>(
    run: Vec<FmtLine<'s>>,
    width: usize,
    skin: &MadSkin,
) -> Vec<FmtLine<'s>> {
    let has_body = rows(&run).nth(1).is_some();
    match table_layout(&natural_widths(&run), width) {
        Layout::Grid(widths) => grid(run, &widths, skin),
        Layout::Records if has_body => records(run, width, skin),
        Layout::Records => run,
    }
}

fn rows<'a, 's>(run: &'a [FmtLine<'s>]) -> impl Iterator<Item = &'a [FmtComposite<'s>]> {
    run.iter().filter_map(|line| match line {
        FmtLine::TableRow(row) => Some(row.cells.as_slice()),
        _ => None,
    })
}

fn cell_width(cell: &FmtComposite<'_>) -> usize {
    cell.compounds
        .iter()
        .map(|compound| columns(compound.src))
        .sum()
}

fn natural_widths(run: &[FmtLine<'_>]) -> Vec<usize> {
    rows(run).fold(Vec::new(), |mut widths, cells| {
        widths.resize(widths.len().max(cells.len()), 0);
        for (width, cell) in widths.iter_mut().zip(cells) {
            *width = (*width).max(cell_width(cell));
        }
        widths
    })
}

fn grid<'s>(run: Vec<FmtLine<'s>>, widths: &[usize], skin: &MadSkin) -> Vec<FmtLine<'s>> {
    run.into_iter()
        .flat_map(|line| match line {
            FmtLine::TableRow(row) => grid_rows(row.cells, widths, skin),
            FmtLine::TableRule(mut rule) => {
                rule.widths = widths.to_vec();
                vec![FmtLine::TableRule(rule)]
            }
            other => vec![other],
        })
        .collect()
}

fn grid_rows<'s>(
    cells: Vec<FmtComposite<'s>>,
    widths: &[usize],
    skin: &MadSkin,
) -> Vec<FmtLine<'s>> {
    let mut cut: Vec<_> = cells
        .into_iter()
        .zip(widths)
        .map(|(cell, &width)| {
            let align = cell
                .spacing
                .map_or(Alignment::Left, |spacing| spacing.align);
            let spacing = Some(Spacing { width, align });
            (spacing, cut_cell(cell, spacing, skin).into_iter())
        })
        .collect();
    let height = cut
        .iter()
        .map(|(_, pieces)| pieces.len())
        .max()
        .unwrap_or(0);
    (0..height)
        .map(|_| {
            let cells = cut
                .iter_mut()
                .map(|(spacing, pieces)| {
                    pieces.next().unwrap_or_else(|| FmtComposite {
                        spacing: *spacing,
                        ..FmtComposite::new()
                    })
                })
                .collect();
            FmtLine::TableRow(FmtTableRow { cells })
        })
        .collect()
}

fn cut_cell<'s>(
    cell: FmtComposite<'s>,
    spacing: Option<Spacing>,
    skin: &MadSkin,
) -> Vec<FmtComposite<'s>> {
    let width = spacing.map_or(0, |spacing| spacing.width);
    if cell_width(&cell) <= width {
        return vec![FmtComposite { spacing, ..cell }];
    }
    let text: String = cell.compounds.iter().map(|compound| compound.src).collect();
    break_lines(&text, width, width)
        .iter()
        .map(|range| {
            let mut piece = FmtComposite {
                kind: cell.kind,
                compounds: slice_compounds(&cell.compounds, range),
                visible_length: 0,
                spacing,
            };
            piece.recompute_width(skin);
            piece
        })
        .collect()
}

fn records<'s>(run: Vec<FmtLine<'s>>, width: usize, skin: &MadSkin) -> Vec<FmtLine<'s>> {
    let mut headers: Option<Vec<FmtComposite<'s>>> = None;
    let mut out = Vec::new();
    for line in run {
        match line {
            FmtLine::TableRow(row) if headers.is_none() => headers = Some(row.cells),
            FmtLine::TableRow(row) => {
                if !out.is_empty() {
                    out.push(FmtLine::Normal(FmtComposite::new()));
                }
                let labels = headers.as_deref().unwrap_or_default();
                out.extend(
                    record(labels, row.cells, skin)
                        .into_iter()
                        .flat_map(|item| wrap_composite(item, width, skin))
                        .map(FmtLine::Normal),
                );
            }
            FmtLine::TableRule(_) => {}
            other => out.push(other),
        }
    }
    out
}

fn record<'s>(
    headers: &[FmtComposite<'s>],
    cells: Vec<FmtComposite<'s>>,
    skin: &MadSkin,
) -> Vec<FmtComposite<'s>> {
    let items: Vec<_> = cells
        .into_iter()
        .enumerate()
        .filter(|(_, cell)| cell_width(cell) > 0)
        .map(|(index, cell)| item(field(headers.get(index), cell), skin))
        .collect();
    if items.is_empty() {
        vec![item(Vec::new(), skin)]
    } else {
        items
    }
}

fn field<'s>(header: Option<&FmtComposite<'s>>, cell: FmtComposite<'s>) -> Vec<Compound<'s>> {
    let label = header
        .filter(|header| cell_width(header) > 0)
        .map(|header| {
            header
                .compounds
                .iter()
                .cloned()
                .map(|mut compound| {
                    compound.bold = true;
                    compound
                })
                .chain([Compound::raw_str(": ")])
                .collect::<Vec<_>>()
        });
    label.into_iter().flatten().chain(cell.compounds).collect()
}

fn item<'s>(compounds: Vec<Compound<'s>>, skin: &MadSkin) -> FmtComposite<'s> {
    let mut composite = FmtComposite {
        kind: CompositeKind::ListItem(0),
        compounds,
        visible_length: 0,
        spacing: None,
    };
    composite.recompute_width(skin);
    composite
}
