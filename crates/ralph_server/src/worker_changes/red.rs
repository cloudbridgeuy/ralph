use super::*;
use ralph_core::changes::red::{compare, test_path, Review};

impl WorkerChanges {
    fn side_output(&self, args: &[&str]) -> io::Result<Vec<u8>> {
        let mut command = tool_command("git");
        command.args(args).stdin(Stdio::null());
        self.snapshotter.side_env(&mut command);
        let output = command.output()?;
        if !output.status.success() {
            return Err(io::Error::other("git comparison failed"));
        }
        Ok(output.stdout)
    }

    fn blob(&self, mode: &str, oid: &str, absent: bool) -> io::Result<String> {
        if absent {
            if mode == "000000" && oid.bytes().all(|b| b == b'0') {
                return Ok(String::new());
            }
        } else if matches!(mode, "100644" | "100755")
            && matches!(oid.len(), 40 | 64)
            && oid.bytes().all(|b| b.is_ascii_hexdigit())
            && !oid.bytes().all(|b| b == b'0')
        {
            let bytes = self.side_output(&["cat-file", "blob", oid])?;
            if !bytes.contains(&0) {
                return String::from_utf8(bytes).map_err(io::Error::other);
            }
        }
        Err(io::Error::other("invalid test blob"))
    }

    fn compare_range(&self, from: &str, to: &str, label: &str) -> io::Result<Vec<String>> {
        let raw = self.side_output(&[
            "diff",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            from,
            to,
            "--",
        ])?;
        let mut parts = raw.split(|b| *b == 0);
        let mut findings = Vec::new();
        while let Some(header) = parts.next() {
            if header.is_empty() {
                if parts.next().is_some() {
                    return Err(io::Error::other("invalid raw diff"));
                }
                break;
            }
            let path = std::str::from_utf8(
                parts
                    .next()
                    .ok_or_else(|| io::Error::other("missing path"))?,
            )
            .map_err(io::Error::other)?;
            let header = std::str::from_utf8(header).map_err(io::Error::other)?;
            let fields: Vec<_> = header
                .strip_prefix(':')
                .ok_or_else(|| io::Error::other("invalid diff header"))?
                .split_whitespace()
                .collect();
            if fields.len() != 5 || !matches!(fields[4], "A" | "D" | "M" | "T") {
                return Err(io::Error::other("invalid diff fields"));
            }
            if !test_path(path) {
                continue;
            }
            let old = self.blob(fields[0], fields[2], fields[4] == "A")?;
            let new = self.blob(fields[1], fields[3], fields[4] == "D")?;
            let lines = compare(path, &old, &new);
            if !lines.is_empty() {
                findings.push(format!("{label} · {path}"));
                findings.extend(lines);
            }
        }
        Ok(findings)
    }

    pub(super) fn review(&self, tree: &str) -> Vec<Review> {
        self.review_intervals(tree)
            .unwrap_or_else(|_| vec![Review::Unavailable])
    }

    fn review_intervals(&self, tree: &str) -> io::Result<Vec<Review>> {
        let reds = self.reds()?;
        if reds.is_empty() {
            let lines = self.compare_range(&self.merge_base()?, tree, "")?;
            return Ok(vec![if lines.is_empty() {
                Review::Unchanged
            } else {
                Review::NoRedKnown
            }]);
        }
        let mut findings = Vec::new();
        let mut unavailable = false;
        for (index, red) in reds.iter().enumerate() {
            let from = red_ref(&self.id, *red);
            let next = reds.get(index + 1).map(|n| red_ref(&self.id, *n));
            let label = reds.get(index + 1).map_or_else(
                || format!("red {} → done", red.0),
                |n| format!("red {} → red {}", red.0, n.0),
            );
            let base = next
                .as_deref()
                .and_then(|r| self.snapshotter.snapshot_base(r))
                .or_else(|| {
                    if next.is_none() {
                        self.snapshotter.current_base()
                    } else {
                        None
                    }
                });
            let range = SnapshotRange {
                from,
                to: Some(next.unwrap_or_else(|| tree.to_string())),
            };
            let (range, note) = self.snapshotter.adjust_range(&range, base);
            match self.compare_range(&range.from, range.to.as_deref().unwrap_or(tree), &label) {
                Ok(lines) if !lines.is_empty() => {
                    findings.extend(lines);
                    if let Some(note) = note {
                        findings.push(note.into());
                    }
                }
                Ok(_) => {}
                Err(_) => unavailable = true,
            }
        }
        let mut reviews = vec![if findings.is_empty() {
            Review::Unchanged
        } else {
            Review::Diff(findings)
        }];
        if unavailable {
            reviews.push(Review::Unavailable);
        }
        Ok(reviews)
    }
}
