const STATUS_ROWS: u16 = 1;
const FOOTER_ROWS: u16 = 1;
const MIN_DRAFT_ROWS: u16 = 1;

pub fn log_rows(height: u16, wanted: usize) -> u16 {
    let room = height.saturating_sub(STATUS_ROWS + MIN_DRAFT_ROWS + FOOTER_ROWS);
    u16::try_from(wanted).unwrap_or(u16::MAX).min(room)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_notices_take_no_rows() {
        assert_eq!(log_rows(24, 0), 0);
    }

    #[test]
    fn the_log_gets_what_the_status_line_one_draft_row_and_footer_leave() {
        assert_eq!(log_rows(24, 100), 21);
        assert_eq!(log_rows(5, 9), 2);
        assert_eq!(log_rows(6, 9), 3);
    }

    #[test]
    fn a_pane_with_no_room_past_one_draft_row_draws_no_notices() {
        for height in 0..=3 {
            assert_eq!(log_rows(height, 9), 0);
        }
    }
}
