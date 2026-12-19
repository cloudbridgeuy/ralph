const STATUS_ROWS: u16 = 1;
const BORDER_ROWS: u16 = 1;
const MIN_DRAFT_ROWS: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    pub draft: usize,
    pub toasts: usize,
    pub log: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rows {
    pub log: u16,
    pub toasts: u16,
    pub input: u16,
}

fn fit(wanted: usize, left: u16) -> u16 {
    u16::try_from(wanted).unwrap_or(u16::MAX).min(left)
}

pub fn split_rows(height: u16, wanted: Wanted) -> Rows {
    let room = height.saturating_sub(STATUS_ROWS);
    let draft = fit(wanted.draft, (height / 3).max(MIN_DRAFT_ROWS)).max(MIN_DRAFT_ROWS);
    let input = (draft + BORDER_ROWS).min(room);
    let toasts = fit(wanted.toasts, room - input);
    let log = fit(wanted.log, room - input - toasts);
    Rows { log, toasts, input }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(draft: usize, toasts: usize, log: usize) -> Wanted {
        Wanted { draft, toasts, log }
    }

    #[test]
    fn an_empty_draft_takes_one_row_under_its_border() {
        let rows = split_rows(24, wanted(0, 0, 0));
        assert_eq!(
            rows,
            Rows {
                log: 0,
                toasts: 0,
                input: 2
            }
        );
    }

    #[test]
    fn the_draft_grows_to_a_third_of_the_pane() {
        assert_eq!(split_rows(30, wanted(3, 0, 0)).input, 4);
        assert_eq!(split_rows(30, wanted(50, 0, 0)).input, 11);
    }

    #[test]
    fn the_log_gets_what_the_draft_and_toasts_leave() {
        let rows = split_rows(24, wanted(1, 2, 100));
        assert_eq!(
            rows,
            Rows {
                log: 19,
                toasts: 2,
                input: 2
            }
        );
    }

    #[test]
    fn a_pane_too_short_for_the_status_line_draws_no_middle() {
        assert_eq!(
            split_rows(1, wanted(5, 3, 9)),
            Rows {
                log: 0,
                toasts: 0,
                input: 0
            }
        );
        assert_eq!(
            split_rows(2, wanted(5, 3, 9)),
            Rows {
                log: 0,
                toasts: 0,
                input: 1
            }
        );
    }
}
