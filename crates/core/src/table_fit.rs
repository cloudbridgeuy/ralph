pub const MIN_COLUMN: usize = 3;

/// "what doesn't work is a column that is less than three normal words in width,
/// making the table too tall and unreadable" (GUZ-2002)
pub const READABLE_COLUMN: usize = 18;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    Grid(Vec<usize>),
    Records,
}

pub fn grid_width(columns: &[usize]) -> usize {
    columns.iter().map(|w| (*w).max(MIN_COLUMN)).sum::<usize>() + columns.len() + 1
}

pub fn table_layout(natural: &[usize], width: usize) -> Layout {
    let natural: Vec<usize> = natural.iter().map(|w| (*w).max(MIN_COLUMN)).collect();
    if width == 0 || grid_width(&natural) <= width {
        return Layout::Grid(natural);
    }
    let floors: Vec<usize> = natural.iter().map(|w| (*w).min(READABLE_COLUMN)).collect();
    let Some(spare) = width.checked_sub(grid_width(&floors)) else {
        return Layout::Records;
    };
    Layout::Grid(share(&floors, &natural, spare))
}

fn share(floors: &[usize], natural: &[usize], spare: usize) -> Vec<usize> {
    let wants: Vec<usize> = natural.iter().zip(floors).map(|(n, f)| n - f).collect();
    let wanted: usize = wants.iter().sum();
    let mut widths: Vec<usize> = floors
        .iter()
        .zip(&wants)
        .map(|(floor, want)| floor + want * spare / wanted)
        .collect();
    let mut left = spare - (widths.iter().sum::<usize>() - floors.iter().sum::<usize>());
    for (width, cap) in widths.iter_mut().zip(natural) {
        if left > 0 && *width < *cap {
            *width += 1;
            left -= 1;
        }
    }
    widths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_width_counts_borders_and_a_three_column_floor() {
        assert_eq!(grid_width(&[1, 10]), 3 + 10 + 3);
        assert_eq!(grid_width(&[]), 1);
    }

    #[test]
    fn short_columns_that_fit_naturally_stay_a_grid() {
        assert_eq!(table_layout(&[5, 8, 1], 40), Layout::Grid(vec![5, 8, 3]));
        assert_eq!(table_layout(&[5, 8, 3], 20), Layout::Grid(vec![5, 8, 3]));
    }

    #[test]
    fn a_long_prose_column_with_room_for_eighteen_stays_a_grid() {
        assert_eq!(table_layout(&[4, 8, 200], 80), Layout::Grid(vec![4, 8, 64]));
    }

    #[test]
    fn a_grid_gives_each_column_its_floor_before_sharing_the_spare() {
        let Layout::Grid(widths) = table_layout(&[10, 60, 120], 80) else {
            panic!("expected a grid");
        };
        assert_eq!(grid_width(&widths), 80);
        assert_eq!(widths[0], 10);
        assert!(widths[1] >= READABLE_COLUMN && widths[2] >= READABLE_COLUMN);
        assert!(widths[2] > widths[1], "{widths:?}");
    }

    #[test]
    fn floors_wider_than_the_width_flip_to_records() {
        assert_eq!(table_layout(&[30; 6], 80), Layout::Records);
        assert_eq!(table_layout(&[1, 30, 40, 30, 28, 4], 80), Layout::Records);
        assert_eq!(table_layout(&[50], 10), Layout::Records);
    }

    #[test]
    fn no_columns_or_zero_width_stay_a_grid() {
        assert_eq!(table_layout(&[], 40), Layout::Grid(vec![]));
        assert_eq!(table_layout(&[30, 1], 0), Layout::Grid(vec![30, 3]));
    }
}
