use super::*;
use ralph_core::tour::{check, BriefNotice, Evidence, SourceFile};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Barrier};

type Test = Result<(), Box<dyn std::error::Error>>;

fn sample() -> Result<CheckedBundle, Box<dyn std::error::Error>> {
    let card = |title| {
        serde_json::json!({
            "title":title, "passage":"Description", "path":"test.rs", "hunk":1,
            "before":null, "after":{"first":1,"last":1}
        })
    };
    let story = serde_json::json!({
        "setup":card("Setup"), "middle":[card("One"),card("Two"),card("Three")],
        "conclusion":{"card":card("End"),"tests":"unknown","now":"Here","gap":"There","risk":"Maybe"}
    });
    Ok(check(
        &story.to_string(),
        &Evidence {
            before: "1".repeat(40),
            after: "2".repeat(40),
            files: vec![SourceFile {
                path: "test.rs".into(),
                before: None,
                after: Some("fn main() {}\n".into()),
            }],
            logs: vec![],
            brief: BriefNotice::Missing,
        },
    )?)
}

fn recording(config: &Path) -> Result<Recording, Box<dyn std::error::Error>> {
    Ok(Recording::prepare(
        Store::new(config),
        &WorkerId::parse("w1")?,
        ChatOrigin::Unavailable,
    )?)
}

fn dirs(config: &Path) -> io::Result<Vec<PathBuf>> {
    fs::read_dir(config.join("tours"))?
        .filter_map(|entry| {
            let path = entry.map(|e| e.path());
            match &path {
                Ok(p) if !p.is_dir() => None,
                _ => Some(path),
            }
        })
        .collect()
}

#[test]
fn publication_finishes_before_player_launch() -> Test {
    let checked = sample()?;
    for origin in [
        ChatOrigin::local(Path::new("/"), None),
        ChatOrigin::Unavailable,
    ] {
        let config = tempfile::tempdir()?;
        let request =
            Recording::prepare(Store::new(config.path()), &WorkerId::parse("w")?, origin)?;
        let mut launched = false;
        let result = request.finish(
            &checked,
            &[],
            |_| {},
            |status| {
                launched = true;
                let Publication::Saved(id) = status else {
                    panic!("save failed")
                };
                let dir = config.path().join("tours").join(id.to_string());
                assert_eq!(
                    fs::read_to_string(dir.join("bundle.json")).ok(),
                    Some(checked.encode())
                );
                Err("launch failed".into())
            },
        );
        assert!(launched);
        assert!(result.is_err());
        let records = dirs(config.path())?;
        assert_eq!(records.len(), 1);
        assert_eq!(
            fs::metadata(&records[0])?.permissions().mode() & 0o777,
            0o700
        );
        for name in ["meta.json", "bundle.json", "notices.json"] {
            assert_eq!(
                fs::metadata(records[0].join(name))?.permissions().mode() & 0o777,
                0o600
            );
        }
    }
    Ok(())
}

#[test]
fn unsafe_paths_never_receive_code() -> Test {
    let config = tempfile::tempdir()?;
    let target = tempfile::tempdir()?;
    let root = config.path().join("tours");
    symlink(target.path(), &root)?;
    assert!(recording(config.path()).is_err());
    fs::remove_file(&root)?;
    fs::create_dir(&root)?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755))?;
    assert!(recording(config.path()).is_err());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    symlink(target.path().join("secret"), root.join(".lock"))?;
    assert!(recording(config.path()).is_err());
    assert_eq!(fs::read_dir(target.path())?.count(), 0);
    Ok(())
}

#[test]
fn success_waits_for_directory_sync() -> Test {
    for fail in [true, false] {
        let config = tempfile::tempdir()?;
        let mut request = recording(config.path())?;
        let barrier = Arc::new(Barrier::new(2));
        let wait = barrier.clone();
        let (events, received) = mpsc::channel();
        let progress = events.clone();
        request.store.checkpoint = Box::new(move |step| {
            if step == "root-sync" {
                progress.send("sync".to_owned()).map_err(io::Error::other)?;
                wait.wait();
                if fail {
                    return Err(io::Error::other("injected failure"));
                }
            }
            Ok(())
        });
        let checked = sample()?;
        let task = std::thread::spawn(move || {
            request.finish(
                &checked,
                &[],
                |status| {
                    assert!(events.send(status.message()).is_ok());
                },
                |status| {
                    assert_eq!(matches!(status, Publication::Saved(_)), !fail);
                    Ok(())
                },
            )
        });
        assert_eq!(
            received.recv_timeout(std::time::Duration::from_secs(5))?,
            "sync"
        );
        assert!(received.try_recv().is_err());
        barrier.wait();
        task.join().map_err(|_| "save panicked")??;
        let line = received.recv()?;
        assert_eq!(line.starts_with("Saved locally"), !fail);
        assert_eq!(line.starts_with("Save uncertain"), fail);
    }
    Ok(())
}

#[test]
#[ignore = "child process driven through stdin by the crash boundary tests"]
fn interrupted_operation() -> Test {
    let mut lines = io::stdin().lock().lines();
    let root = PathBuf::from(lines.next().ok_or("no root")??);
    let point = lines.next().ok_or("no boundary")??;
    let mut request = recording(&root)?;
    request.store.checkpoint = Box::new(move |step| {
        if step == point {
            println!("boundary");
            io::stdout().flush()?;
            loop {
                std::thread::park();
            }
        }
        Ok(())
    });
    request.finish(&sample()?, &[], |_| {}, |_| Ok(()))?;
    Err("boundary not reached".into())
}

fn interrupt(config: &Path, step: &str) -> Test {
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "--ignored",
            "--exact",
            "chat::tour::store::tests::interrupted_operation",
            "--nocapture",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    writeln!(
        child.stdin.take().ok_or("no stdin")?,
        "{}\n{step}",
        config.display()
    )?;
    let reader = BufReader::new(child.stdout.take().ok_or("no stdout")?);
    let reached = reader
        .lines()
        .map_while(Result::ok)
        .any(|line| line.contains("boundary"));
    if reached {
        child.kill()?;
    }
    let status = child.wait()?;
    assert!(reached && !status.success(), "{step}: {status}");
    Ok(())
}

#[test]
fn a_kill_leaves_a_whole_tour_or_no_tour() -> Test {
    for point in [
        "bundle.json",
        "notices.json",
        "meta.json",
        "stage-sync",
        "publish",
        "root-sync",
        "published",
    ] {
        let config = tempfile::tempdir()?;
        recording(config.path())?;
        let sibling = config.path().join("tours/.unrelated");
        fs::write(&sibling, "keep")?;
        interrupt(config.path(), point)?;
        recording(config.path())?;
        assert_eq!(fs::read_to_string(sibling)?, "keep");
        let records = dirs(config.path())?;
        assert_eq!(
            records.len(),
            usize::from(matches!(point, "root-sync" | "published")),
            "{point}"
        );
        for dir in records {
            assert_eq!(
                fs::read_to_string(dir.join("bundle.json"))?,
                sample()?.encode()
            );
            assert_eq!(fs::read_to_string(dir.join("notices.json"))?, "[]");
            assert!(dir.join("meta.json").is_file());
        }
    }
    Ok(())
}

fn saved(config: &Path) -> Result<TourId, Box<dyn std::error::Error>> {
    let mut result = None;
    recording(config)?.finish(
        &sample()?,
        &[],
        |status| {
            if let Publication::Saved(id) = status {
                result = Some(*id)
            }
        },
        |_| Ok(()),
    )?;
    result.ok_or_else(|| "not saved".into())
}

fn beside_leftovers(check: impl Fn(&Path, TourId, TourId) -> Test) -> Test {
    for prefix in [".stage-", ".delete-"] {
        for link in [false, true] {
            let config = tempfile::tempdir()?;
            let root = config.path().join("tours");
            let good = saved(config.path())?;
            let stray = TourId([13; 16]);
            let bad = root.join(format!("{prefix}{stray}"));
            let ordinary = root.join(format!("{prefix}{}", TourId([14; 16])));
            for folder in [&bad, &ordinary] {
                fs::DirBuilder::new().mode(0o700).create(folder)?;
                let path = folder.join("notices.json");
                fs::write(&path, "[]")?;
                fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            }
            let target = config.path().join("outside");
            fs::write(&target, "keep target")?;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o600))?;
            let extra = bad.join("unknown");
            let pointer = bad.join("bundle.json");
            if link {
                symlink(&target, &pointer)?;
            } else {
                fs::write(&extra, "keep unknown")?;
                fs::set_permissions(&extra, fs::Permissions::from_mode(0o600))?;
            }
            check(config.path(), good, stray)?;
            assert!(!ordinary.try_exists()?);
            assert_eq!(fs::read_dir(&bad)?.count(), 2);
            assert_eq!(fs::read_to_string(bad.join("notices.json"))?, "[]");
            assert_eq!(fs::read_to_string(&target)?, "keep target");
            if link {
                assert_eq!(fs::read_link(pointer)?, target);
            } else {
                assert_eq!(fs::read_to_string(extra)?, "keep unknown");
            }
        }
    }
    Ok(())
}

#[test]
fn unsafe_leftovers_do_not_prevent_a_new_save() -> Test {
    beside_leftovers(|config, good, _| {
        let another = saved(config);
        assert!(another.is_ok(), "{another:?}");
        let another = another?;
        assert_ne!(another, good);
        for id in [good, another] {
            let bundle = config
                .join("tours")
                .join(id.to_string())
                .join("bundle.json");
            assert_eq!(fs::read_to_string(bundle)?, sample()?.encode());
        }
        Ok(())
    })
}
