use crate::threads::cells::Cell;

const CELL_W: f64 = 8.0;
const ROW_H: f64 = 24.0;
const MID: f64 = ROW_H / 2.0;
const OVERSHOOT: f64 = 1.0;
const RADIUS: f64 = 3.25;
const CORNER: f64 = 4.0;
const MARK: f64 = 3.0;
const ARROW_HALF_H: f64 = 3.5;
const ARROW_TIP: f64 = 0.5;
const ARROW_BASE: f64 = 6.5;

fn line(tone: &str, horizontal: bool, d: &str) -> String {
    let h = if horizontal { " h" } else { "" };
    format!("<path class=\"ln {tone}{h}\" d=\"{d}\"/>")
}

fn node(tone: &str, full: bool, cx: f64) -> String {
    let full = if full { " full" } else { "" };
    format!("<circle class=\"nd {tone}{full}\" cx=\"{cx}\" cy=\"{MID}\" r=\"{RADIUS}\"/>")
}

fn trunk(cx: f64) -> String {
    format!("M{cx} {}V{}", -OVERSHOOT, ROW_H + OVERSHOOT)
}

fn shapes(column: usize, cell: &Cell) -> String {
    let tone = cell.tone.name();
    let x = column as f64 * CELL_W;
    let cx = x + CELL_W / 2.0;
    let right = x + CELL_W;
    match cell.ch {
        '●' if column == 0 => {
            line(tone, false, &format!("M{cx} {MID}V{}", ROW_H + OVERSHOOT)) + &node(tone, true, cx)
        }
        '●' => node(tone, true, cx),
        '○' => node(tone, false, cx),
        '├' => line(tone, false, &trunk(cx)) + &line(tone, true, &format!("M{cx} {MID}H{right}")),
        '╰' => line(
            tone,
            false,
            &format!(
                "M{cx} {}V{}Q{cx} {MID} {} {MID}",
                -OVERSHOOT,
                MID - CORNER,
                cx + CORNER
            ),
        ),
        '─' => line(tone, true, &format!("M{x} {MID}H{right}")),
        '◄' => {
            line(tone, true, &format!("M{cx} {MID}H{right}"))
                + &format!(
                    "<path class=\"arrow {tone}\" d=\"M{} {MID}L{} {}V{}Z\"/>",
                    x + ARROW_TIP,
                    x + ARROW_BASE,
                    MID - ARROW_HALF_H,
                    MID + ARROW_HALF_H
                )
        }
        '✕' => line(
            tone,
            false,
            &format!(
                "M{} {}L{} {}M{} {}L{} {}",
                cx - MARK,
                MID - MARK,
                cx + MARK,
                MID + MARK,
                cx + MARK,
                MID - MARK,
                cx - MARK,
                MID + MARK
            ),
        ),
        _ => String::new(),
    }
}

pub fn graph_svg(cells: &[Cell]) -> String {
    let width = cells.len() as f64 * CELL_W;
    let body: String = cells
        .iter()
        .enumerate()
        .map(|(column, cell)| shapes(column, cell))
        .collect();
    format!(
        "<r-graph><svg width=\"{width}\" height=\"{ROW_H}\" viewBox=\"0 0 {width} {ROW_H}\" aria-hidden=\"true\">{body}</svg></r-graph>"
    )
}

#[cfg(test)]
mod tests {
    use super::graph_svg;
    use crate::render::golden::assert_golden;
    use crate::threads::cells::{lane_cells, Cell, Lane, Tone};

    const ALL: [Lane; 5] = [
        Lane::Head,
        Lane::Open,
        Lane::Parked,
        Lane::Merged,
        Lane::Dropped,
    ];

    fn svg(lane: Lane, last: bool) -> String {
        graph_svg(&lane_cells(lane, last))
    }

    #[test]
    fn graph_svg_golden() {
        let rows: String = ALL
            .iter()
            .enumerate()
            .map(|(index, lane)| svg(*lane, index + 1 == ALL.len()))
            .collect();
        assert_golden("graph", &rows);
    }

    #[test]
    fn blank_and_unknown_glyphs_draw_nothing() {
        let cells = [
            Cell {
                ch: ' ',
                tone: Tone::Plain,
            },
            Cell {
                ch: '?',
                tone: Tone::Bad,
            },
        ];
        assert_eq!(
            graph_svg(&cells),
            "<r-graph><svg width=\"16\" height=\"24\" viewBox=\"0 0 16 24\" aria-hidden=\"true\"></svg></r-graph>"
        );
    }
}
