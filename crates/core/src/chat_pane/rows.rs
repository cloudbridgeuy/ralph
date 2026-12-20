const STATUS_ROWS: u16 = 1;
const FOOTER_ROWS: u16 = 1;
const MIN_DRAFT_ROWS: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    pub toasts: usize,
    pub log: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rows {
    pub log: u16,
    pub toasts: u16,
}

fn fit(wanted: usize, left: u16) -> u16 {
    u16::try_from(wanted).unwrap_or(u16::MAX).min(left)
}

pub fn split_rows(height: u16, wanted: Wanted) -> Rows {
    let room = height.saturating_sub(STATUS_ROWS + MIN_DRAFT_ROWS + FOOTER_ROWS);
    let toasts = fit(wanted.toasts, room);
    let log = fit(wanted.log, room - toasts);
    Rows { log, toasts }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(toasts: usize, log: usize) -> Wanted {
        Wanted { toasts, log }
    }

    #[test]
    fn no_notices_take_no_rows() {
        assert_eq!(split_rows(24, wanted(0, 0)), Rows { log: 0, toasts: 0 });
    }

    #[test]
    fn the_log_gets_what_the_status_line_one_draft_row_the_footer_and_the_toasts_leave() {
        assert_eq!(split_rows(24, wanted(2, 100)), Rows { log: 19, toasts: 2 });
    }

    #[test]
    fn toasts_take_the_short_rows_before_the_log() {
        assert_eq!(split_rows(5, wanted(3, 9)), Rows { log: 0, toasts: 2 });
        assert_eq!(split_rows(6, wanted(2, 9)), Rows { log: 1, toasts: 2 });
    }

    #[test]
    fn a_pane_with_no_room_past_one_draft_row_draws_no_notices() {
        for height in 0..=3 {
            assert_eq!(
                split_rows(height, wanted(5, 9)),
                Rows { log: 0, toasts: 0 },
                "{height}"
            );
        }
    }
}
