use crate::render::escape;

fn all_digits(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii_digit())
}

fn grouped_integer(text: &str) -> bool {
    let mut groups = text.split(',');
    let first = groups.next().unwrap_or("");
    if first.len() > 1 && first.starts_with('0') {
        return false;
    }
    let rest: Vec<&str> = groups.collect();
    if rest.is_empty() {
        return all_digits(first);
    }
    if first == "0" {
        return false;
    }
    (1..=3).contains(&first.len())
        && all_digits(first)
        && rest
            .iter()
            .all(|group| group.len() == 3 && all_digits(group))
}

fn is_number(text: &str) -> bool {
    let signed = text.strip_prefix(['+', '-']);
    let body = signed.unwrap_or(text);
    let body = body.strip_prefix('$').unwrap_or(body);
    let body = match signed {
        Some(_) => body,
        None => body.strip_prefix(['+', '-']).unwrap_or(body),
    };
    let body = body.strip_suffix('%').unwrap_or(body);
    let (whole, fraction) = match body.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (body, None),
    };
    let fraction_ok = fraction.is_none_or(|digits| !digits.is_empty() && all_digits(digits));
    let whole_ok =
        whole.is_empty() && fraction.is_some() || !whole.is_empty() && grouped_integer(whole);
    fraction_ok && whole_ok
}

fn numeric_columns(headers: &[&str], rows: &[Vec<&str>]) -> Vec<bool> {
    let width = rows.iter().map(Vec::len).fold(headers.len(), usize::max);
    (0..width)
        .map(|column| {
            let mut cells = rows
                .iter()
                .filter_map(|row| row.get(column))
                .filter(|cell| !cell.is_empty())
                .peekable();
            cells.peek().is_some() && cells.all(|cell| is_number(cell))
        })
        .collect()
}

fn cell(tag: &str, text: &str, numeric: bool) -> String {
    let class = if numeric { " class=\"num\"" } else { "" };
    let scope = if tag == "th" { " scope=\"col\"" } else { "" };
    format!("<{tag}{scope}{class}>{}</{tag}>", escape(text))
}

fn shell(headers: &[&str], numeric: &[bool], body: &str) -> String {
    let head: String = headers
        .iter()
        .enumerate()
        .map(|(column, text)| cell("th", text, numeric.get(column).copied().unwrap_or(false)))
        .collect();
    format!("<r-table><table><thead><tr>{head}</tr></thead><tbody>{body}</tbody></table></r-table>")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RowMark {
    pub selected: bool,
    pub open: bool,
}

fn row_mark(marks: &[(usize, RowMark)], index: usize) -> RowMark {
    marks
        .iter()
        .filter(|(at, _)| *at == index)
        .fold(RowMark::default(), |merged, (_, mark)| RowMark {
            selected: merged.selected || mark.selected,
            open: merged.open || mark.open,
        })
}

fn row_attributes(mark: RowMark) -> String {
    let open = if mark.open { " class=\"open\"" } else { "" };
    let selected = if mark.selected {
        " aria-selected=\"true\""
    } else {
        ""
    };
    format!("{open}{selected}")
}

pub fn table(headers: &[&str], rows: &[Vec<&str>]) -> String {
    table_marked(headers, rows, &[])
}

pub fn table_marked(headers: &[&str], rows: &[Vec<&str>], marks: &[(usize, RowMark)]) -> String {
    let numeric = numeric_columns(headers, rows);
    let body: String = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let padding = headers.len().saturating_sub(row.len());
            let cells: String = row
                .iter()
                .copied()
                .chain(std::iter::repeat_n("", padding))
                .enumerate()
                .map(|(column, text)| cell("td", text, numeric[column]))
                .collect();
            let mark = row_attributes(row_mark(marks, index));
            format!("<tr{mark}>{cells}</tr>")
        })
        .collect();
    shell(headers, &numeric, &body)
}

pub fn table_state(headers: &[&str], inner_html: &str) -> String {
    let columns = headers.len().max(1);
    let row = format!(
        "<tr class=\"state\"><td class=\"state\" colspan=\"{columns}\">{inner_html}</td></tr>"
    );
    shell(headers, &[], &row)
}

#[cfg(test)]
mod tests {
    use super::{is_number, numeric_columns, table, table_marked, table_state, RowMark};

    const SELECTED: RowMark = RowMark {
        selected: true,
        open: false,
    };
    const OPEN: RowMark = RowMark {
        selected: false,
        open: true,
    };
    use crate::render::empty;
    use crate::render::golden::{assert_golden, hostile_text};

    #[test]
    fn short_rows_are_padded_and_long_rows_keep_every_cell() {
        assert_golden(
            "table_ragged",
            &table(&["a", "b", "c"], &[vec!["x"], vec!["x", "y", "z", "w"]]),
        );
    }

    #[test]
    fn hostile_cells_are_escaped() {
        assert_golden(
            "table_hostile",
            &table(&[hostile_text()], &[vec![hostile_text()]]),
        );
    }

    #[test]
    fn numbers_have_one_shape_and_everything_else_is_text() {
        for (name, texts) in [
            (
                "plain",
                &["0", "10", "12", "100", "1.20", "0.5", "0.05", ".5", "0.50"][..],
            ),
            ("signed", &["-3", "+3", "-0.5"]),
            ("percent", &["45%"]),
            (
                "comma groups",
                &["1,000", "1,234", "12,345.6", "1,234,567", "$1,200.50"],
            ),
            (
                "currency and sign in either order",
                &[
                    "$0.50",
                    "$1,000",
                    "$1,000.50",
                    "$-1,000",
                    "-$1,000",
                    "$+3",
                    "+$3",
                ],
            ),
        ] {
            for text in texts {
                assert!(is_number(text), "{name}: {text:?}");
            }
        }
        for (name, texts) in [
            ("words", &["", " ", "d1", "12 ms", "-", "$", "."][..]),
            ("float words", &["1e5", "NaN", "inf"]),
            (
                "comma groups",
                &["1,2,3", ",,1", ",1", "1,", "1,23", "1,2345", "1,234,56"],
            ),
            ("dots", &["1.", "1,234.", "1.2.3", "1.2.3x", "1,.5"]),
            ("leading zero", &["007", "00", "-007", "$01.5"]),
            ("zero group", &["0,123", "0,000", "$0,123.50"]),
            ("two signs", &["$-$1", "-$-1"]),
        ] {
            for text in texts {
                assert!(!is_number(text), "{name}: {text:?}");
            }
        }
    }

    #[test]
    fn a_column_is_numeric_when_every_non_empty_cell_is_a_number() {
        let rows = vec![vec!["a", "1", ""], vec!["b", "2.5", "3"]];
        assert_eq!(
            numeric_columns(&["k", "n", "m"], &rows),
            vec![false, true, true]
        );
    }

    #[test]
    fn an_all_empty_column_is_not_numeric() {
        let rows = vec![vec![""], vec![""]];
        assert_eq!(numeric_columns(&["x"], &rows), vec![false]);
        assert_eq!(numeric_columns(&["x"], &[]), vec![false]);
    }

    #[test]
    fn numeric_columns_align_right_in_head_and_body() {
        assert_golden(
            "table_numeric",
            &table(
                &["name", "cost"],
                &[vec!["opus", "1.20"], vec!["7", "$3"], vec!["sonnet", ""]],
            ),
        );
    }

    #[test]
    fn an_empty_state_row_spans_every_column() {
        assert_golden(
            "table_state_empty",
            &table_state(&["day", "turns", "cost"], &empty("No rows yet")),
        );
    }

    #[test]
    fn a_state_table_with_no_headers_still_spans_one_column() {
        let html = table_state(&[], "x");
        assert!(html.contains("colspan=\"1\""), "{html}");
        assert!(html.contains("<tbody><tr class=\"state\">"), "{html}");
    }

    #[test]
    fn a_marked_row_is_selected_or_open_and_the_others_are_plain() {
        assert_golden(
            "table_marked",
            &table_marked(
                &["name"],
                &[vec!["a"], vec!["b"], vec!["c"]],
                &[(1, SELECTED), (2, OPEN)],
            ),
        );
    }

    #[test]
    fn two_marks_on_one_row_are_merged() {
        let rows = [vec!["a"]];
        let both = table_marked(&["n"], &rows, &[(0, SELECTED), (0, OPEN)]);
        assert!(
            both.contains("<tr class=\"open\" aria-selected=\"true\">"),
            "{both}"
        );
        let same = table_marked(&["n"], &rows, &[(0, OPEN), (0, OPEN)]);
        assert_eq!(same, table_marked(&["n"], &rows, &[(0, OPEN)]));
    }
}
