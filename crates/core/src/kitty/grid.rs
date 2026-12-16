use super::ASSUMED_CELL_PX;
use std::num::NonZeroU16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metrics {
    pub x: NonZeroU16,
    pub y: NonZeroU16,
    pub columns: NonZeroU16,
    pub rows: NonZeroU16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Width,
    Height,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    pub cols: u32,
    pub rows: u32,
    pub axis: Axis,
}

pub fn cell_grid(png: (u32, u32), metrics: Option<Metrics>, wrap_cols: u32, max_rows: u32) -> Grid {
    let (w, h) = (u128::from(png.0), u128::from(png.1));
    let (aw, ah) = ASSUMED_CELL_PX;
    let [x, y, c, r] = metrics.map_or([u128::from(aw), u128::from(ah), 1, 1], |m| {
        [m.x, m.y, m.columns, m.rows].map(|n| u128::from(n.get()))
    });
    let cols = (w * c).div_ceil(x).min(u128::from(wrap_cols)).max(1);
    let rows = (cols * x * r * h).div_ceil(w * y * c);
    let cap = u128::from(max_rows.max(1));
    let (cols, rows, axis) = if rows > cap {
        (
            (cap * y * c * w / (h * x * r)).clamp(1, cols),
            cap,
            Axis::Height,
        )
    } else {
        (cols, rows, Axis::Width)
    };
    Grid {
        cols: u32::try_from(cols).unwrap_or(u32::MAX),
        rows: u32::try_from(rows).unwrap_or(u32::MAX),
        axis: if metrics.is_some() { axis } else { Axis::Both },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(x: u16, y: u16) -> Option<Metrics> {
        Some(Metrics {
            x: NonZeroU16::new(x)?,
            y: NonZeroU16::new(y)?,
            columns: NonZeroU16::new(1)?,
            rows: NonZeroU16::new(1)?,
        })
    }

    fn dimensions(grid: Grid) -> (u32, u32) {
        (grid.cols, grid.rows)
    }

    #[test]
    fn grid_uses_cell_size_and_caps_at_wrap() {
        assert_eq!(
            dimensions(cell_grid((160, 160), metrics(8, 16), 80, 50)),
            (20, 10)
        );
        assert_eq!(
            dimensions(cell_grid((1600, 800), metrics(10, 20), 40, 50)),
            (40, 10)
        );
        assert_eq!(
            dimensions(cell_grid((1, 1), metrics(10, 20), 40, 50)),
            (1, 1)
        );
        assert_eq!(dimensions(cell_grid((160, 160), None, 80, 50)), (20, 10));
        assert_eq!(
            dimensions(cell_grid((160, 160), metrics(0, 0), 80, 50)),
            (20, 10)
        );
        assert_eq!(dimensions(cell_grid((160, 160), None, 0, 50)), (1, 1));
    }

    #[test]
    fn grid_clamps_rows_to_max_and_keeps_aspect() {
        assert_eq!(
            dimensions(cell_grid((1600, 3200), metrics(8, 16), 200, 40)),
            (40, 40)
        );
        assert_eq!(
            dimensions(cell_grid((160, 160), metrics(8, 16), 80, 10)),
            (20, 10)
        );
        assert_eq!(
            dimensions(cell_grid((160, 160), metrics(8, 16), 80, 5)),
            (10, 5)
        );
        assert_eq!(dimensions(cell_grid((1, 1_000_000), None, 80, 50)), (1, 50));
        assert_eq!(
            dimensions(cell_grid((160, 160), metrics(8, 16), 80, 0)),
            (2, 1)
        );
    }

    #[test]
    fn an_image_exactly_at_the_row_cap_keeps_the_width_axis() {
        let grid = cell_grid((160, 160), metrics(8, 16), 80, 10);
        assert_eq!(grid.axis, Axis::Width);
    }

    #[test]
    fn a_grid_divides_the_pane_pixels_by_its_columns_and_rows() {
        let pane = Metrics {
            x: NonZeroU16::new(20).unwrap(),
            y: NonZeroU16::new(60).unwrap(),
            columns: NonZeroU16::new(2).unwrap(),
            rows: NonZeroU16::new(3).unwrap(),
        };
        let grid = |max_rows| dimensions(cell_grid((200, 200), Some(pane), 80, max_rows));
        assert_eq!(grid(50), (20, 10));
        assert_eq!(grid(5), (10, 5));
    }
}
