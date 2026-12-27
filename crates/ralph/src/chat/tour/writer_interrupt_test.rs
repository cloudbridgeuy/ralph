use super::Writer;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn ctrl_c_stops_writer_and_child_and_warns_of_charge() {
    if std::path::Path::new("tour-interrupt-marker").exists() {
        crate::signal::init().unwrap();
        let (config, _) = ralph_server::config::AppConfig::parse_reporting_unknown(
            "[tour]\nharness = 'claude'\nmodel = 'test-model'",
            "test",
        )
        .unwrap();
        let worker = ralph_core::worker::WorkerId::parse("test-worker").unwrap();
        let writer = Writer::from_config(&config, &worker).unwrap();
        let cancel = ralph_core::cancel::CancelToken::default();
        let _armed = crate::signal::arm(&cancel);
        let sent = writer.write_until(
            "test prompt",
            &cancel,
            crate::memory_pass::text::invoke_tour_text,
        );
        let (reply, _) = crate::chat::tour::local_reply(&cancel, sent);
        std::fs::write("result", reply.unwrap_err().to_string()).unwrap();
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    let hold = dir.path().join("hold");
    let result = dir.path().join("result");
    assert!(Command::new("/usr/bin/mkfifo")
        .arg(&ready)
        .arg(&hold)
        .status()
        .unwrap()
        .success());
    std::fs::create_dir(dir.path().join("home")).unwrap();
    std::fs::create_dir(dir.path().join("config")).unwrap();
    std::fs::write(dir.path().join("tour-interrupt-marker"), "").unwrap();
    let stub = dir.path().join("claude");
    let quote =
        |path: &std::path::Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    let script = format!(
        "#!/bin/sh\n/bin/cat < {} &\nprintf '%s %s\\n' \"$$\" \"$!\" > {}\nwait\n",
        quote(&hold),
        quote(&ready)
    );
    std::fs::write(&stub, script).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        std::fs::File::open(ready)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        ready_tx.send(text).unwrap();
    });
    let name = std::thread::current().name().unwrap().to_owned();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name, "--nocapture"])
        .env_clear()
        .env("PATH", dir.path())
        .env("HOME", dir.path().join("home"))
        .env("RALPH_CONFIG_DIR", dir.path().join("config"))
        .current_dir(dir.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let text = ready_rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|error| {
            let _ = child.kill();
            panic!("writer did not start: {error}");
        });
    let pids: Vec<i32> = text
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    unsafe {
        libc::kill(i32::try_from(child.id()).unwrap(), libc::SIGINT);
    }
    let (done_tx, done_rx) = mpsc::channel();
    let pid = i32::try_from(child.id()).unwrap();
    std::thread::spawn(move || {
        let _ = done_tx.send(child.wait());
    });
    let done = done_rx.recv_timeout(Duration::from_secs(5));
    if done.is_err() {
        unsafe {
            libc::kill(-pids[0], libc::SIGKILL);
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let status = done
        .expect("writer did not cancel within 5 seconds after SIGINT")
        .unwrap();
    assert!(status.success());
    let message = std::fs::read_to_string(result).unwrap();
    assert_eq!(message, "Tour cancelled. A charge may apply.");
    assert_eq!(
        unsafe { libc::kill(pids[1], 0) },
        -1,
        "writer child remains alive"
    );
}
