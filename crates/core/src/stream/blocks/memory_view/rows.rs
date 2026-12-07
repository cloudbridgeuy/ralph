use super::call::{one_line, MemoryCall, MemoryTool};

const ROLES: [&str; 3] = ["user", "assistant", "worker"];

pub(super) struct Row {
    pub(super) id: String,
    pub(super) role: String,
    pub(super) date: String,
    pub(super) body: String,
}

pub(super) struct Found {
    pub(super) rows: Vec<Row>,
    pub(super) total: usize,
    pub(super) open_ended: bool,
}

pub(super) fn parse(call: &MemoryCall, content: &str) -> Found {
    let rows = match call.tool {
        MemoryTool::Recall | MemoryTool::Search => content.lines().filter_map(dotted_row).collect(),
        MemoryTool::Zoom => zoom_rows(call, content),
        MemoryTool::Read => read_rows(content),
    };
    let unlisted: usize = match call.tool {
        MemoryTool::Recall => content
            .lines()
            .find_map(|line| line.strip_suffix(" more, narrow the pattern")?.parse().ok())
            .unwrap_or(0),
        _ => 0,
    };
    Found {
        total: rows.len() + unlisted,
        rows,
        open_ended: matches!(call.tool, MemoryTool::Search | MemoryTool::Read)
            && content
                .lines()
                .rev()
                .take(3)
                .any(|line| line.starts_with("next cursor: ")),
    }
}

fn dotted_row(line: &str) -> Option<Row> {
    let mut parts = line.splitn(4, " · ");
    let (id, role, at) = (parts.next()?, parts.next()?, parts.next()?);
    let role = role.split(' ').next().filter(|word| ROLES.contains(word))?;
    is_ref(id).then(|| Row {
        id: id.to_string(),
        role: role.to_string(),
        date: month_day(at),
        body: one_line(parts.next().unwrap_or_default()),
    })
}

fn read_rows(content: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for line in content.lines() {
        if let Some(row) = dotted_row(line).filter(|row| is_size(&row.body)) {
            rows.push(Row {
                body: String::new(),
                ..row
            });
        } else if let Some(row) = rows.last_mut().filter(|row| row.body.is_empty()) {
            if !line.starts_with("next cursor: ") && line != "(end of range)" {
                row.body = one_line(line);
            }
        }
    }
    rows
}

fn is_size(text: &str) -> bool {
    let size = text.split(" · ").next().unwrap_or_default();
    size.strip_suffix(" chars").is_some_and(is_number)
}

fn zoom_rows(call: &MemoryCall, content: &str) -> Vec<Row> {
    let most = if call.zooms_on_one_message() { 1 } else { 2 };
    content.lines().filter_map(zoom_row).take(most).collect()
}

fn zoom_row(line: &str) -> Option<Row> {
    let (id, rest) = line.split_once(' ')?;
    if !is_ref(id) {
        return None;
    }
    if is_range(id) {
        return Some(Row {
            id: id.to_string(),
            role: String::new(),
            date: String::new(),
            body: one_line(rest),
        });
    }
    let (role, rest) = rest.split_once(' ')?;
    if !ROLES.contains(&role) {
        return None;
    }
    let rest = match rest.strip_prefix('[') {
        Some(marked) => marked.split_once("] ")?.1,
        None => rest,
    };
    let (at, body) = rest.split_once(' ').unwrap_or((rest, ""));
    Some(Row {
        id: id.to_string(),
        role: role.to_string(),
        date: month_day(at),
        body: one_line(body),
    })
}

fn month_day(at: &str) -> String {
    at.get(5..10).unwrap_or_default().to_string()
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn numbers(id: &str) -> &str {
    let id = id.split(' ').next().unwrap_or_default();
    id.rsplit(['#', ':']).next().unwrap_or_default()
}

fn is_ref(id: &str) -> bool {
    id.starts_with('#') && numbers(id).splitn(2, '-').all(is_number)
}

pub(super) fn is_range(id: &str) -> bool {
    numbers(id).contains('-')
}
