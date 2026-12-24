use super::{view_command, view_label, ViewSite};
use serde::Deserialize;
use serde_json::json;
use std::path::Path;

const FLOAT_BOUNDS: [f64; 4] = [0.05, 0.05, 0.9, 0.9];
const TERMINAL_FLAVOR: &str = "com.superlogical.terminal.shell";
pub const REX_WHOAMI_ARGV: [&str; 2] = ["whoami", "--json"];

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RexLocation {
    session_id: String,
    window_id: String,
}

pub fn parse_rex_location(whoami: &str) -> Result<RexLocation, String> {
    serde_json::from_str(whoami)
        .map_err(|error| format!("rex whoami gave no session and window: {error}"))
}

pub fn view_float_argv(site: &ViewSite, location: &RexLocation, file: &Path) -> Vec<String> {
    focused_float_argv(
        location,
        &view_label(file),
        &view_command(site, file),
        &site.cwd,
    )
}

pub fn focused_float_argv(
    location: &RexLocation,
    label: &str,
    argv: &[String],
    cwd: &str,
) -> Vec<String> {
    let request = json!({
        "session_id": location.session_id,
        "window_id": location.window_id,
        "bounds": FLOAT_BOUNDS,
        "focus": true,
        "layout": {
            "block": {
                "flavor": TERMINAL_FLAVOR,
                "label": label,
                "options": {
                    "command": argv,
                    "cwd": cwd,
                    "interactive": true,
                },
            },
        },
    });
    ["api", "call", "session.new_layer", &request.to_string()]
        .map(str::to_string)
        .to_vec()
}
