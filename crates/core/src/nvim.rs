use similar::{DiffTag, TextDiff};

pub fn number_hunks(before: &str, after: &str) -> String {
    let diff = TextDiff::from_lines(before, after);
    let old: Vec<_> = before.split_inclusive('\n').collect();
    let new: Vec<_> = after.split_inclusive('\n').collect();
    diff.ops()
        .iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .enumerate()
        .map(|(index, op)| {
            let left = op.old_range();
            let right = op.new_range();
            let mut text = format!(
                "Change {}: before {}..{}, after {}..{}\n",
                index + 1,
                left.start + 1,
                left.end,
                right.start + 1,
                right.end
            );
            for (side, lines, range) in [("before", &old, left), ("after", &new, right)] {
                for (index, line) in lines
                    .iter()
                    .enumerate()
                    .take(range.end + 3)
                    .skip(range.start.saturating_sub(3))
                {
                    let role = if range.contains(&index) {
                        "quote"
                    } else {
                        "context"
                    };
                    let quoted = serde_json::Value::String((*line).to_owned());
                    text.push_str(&format!("{side} {} {role}: {quoted}\n", index + 1));
                }
            }
            text
        })
        .collect()
}
