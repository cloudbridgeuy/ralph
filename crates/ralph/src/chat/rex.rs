use ralph_core::chat_view::{parse_rex_location, view_float_argv, ViewSite, REX_WHOAMI_ARGV};
use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

pub(super) fn run<S: AsRef<OsStr>>(action: &str, argv: &[S]) -> Result<String, String> {
    match Command::new("rex")
        .args(argv.iter().map(AsRef::as_ref))
        .output()
    {
        Ok(out) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(out) => Err(format!(
            "rex {action} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(e) => Err(format!("could not run rex: {e}")),
    }
}

pub(super) fn split(argv: &[String]) -> Result<(), String> {
    run("split", argv).map(drop)
}

pub(super) fn float_view(site: &ViewSite, file: &Path) -> Result<(), String> {
    let location = parse_rex_location(&run("whoami", &REX_WHOAMI_ARGV)?)?;
    run("session.new_layer", &view_float_argv(site, &location, file)).map(drop)
}

pub(super) fn location() -> Result<ralph_core::chat_view::RexLocation, String> {
    parse_rex_location(&run("whoami", &REX_WHOAMI_ARGV)?)
}

pub(super) fn open(argv: &[String]) -> Result<(), String> {
    run("session.new_layer", argv).map(drop)
}
