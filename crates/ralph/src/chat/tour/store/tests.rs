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

fn pause_at(store: &mut Store, point: &'static str) -> (mpsc::Receiver<()>, Arc<Barrier>) {
    let (tx, rx) = mpsc::channel();
    let barrier = Arc::new(Barrier::new(2));
    let wait = barrier.clone();
    store.checkpoint = Box::new(move |step| {
        if step == point {
            tx.send(()).map_err(io::Error::other)?;
            wait.wait();
        }
        Ok(())
    });
    (rx, barrier)
}

#[test]
fn open_and_delete_observe_one_order() -> Test {
    for open_first in [true, false] {
        let config = tempfile::tempdir()?;
        let id = saved(config.path())?;
        let mut reader = Store::new(config.path());
        let mut remover = Store::new(config.path());
        let (rx, barrier) = if open_first {
            pause_at(&mut reader, "open")
        } else {
            pause_at(&mut remover, "delete")
        };
        let (go, start) = mpsc::channel();
        let read = std::thread::spawn(move || {
            if !open_first {
                start.recv().map_err(io::Error::other)?;
            }
            reader.open(id)
        });
        let (send, wait) = mpsc::channel();
        let delete = std::thread::spawn(move || {
            if open_first {
                wait.recv().map_err(io::Error::other)?;
            }
            remover.delete(id)
        });
        rx.recv_timeout(std::time::Duration::from_secs(5))?;
        if open_first {
            send.send(())?
        } else {
            go.send(())?
        }
        barrier.wait();
        delete.join().map_err(|_| "delete panicked")??;
        let opened = read.join().map_err(|_| "open panicked")?;
        if open_first {
            assert_eq!(opened?.0.encode(), sample()?.encode());
        } else {
            assert!(opened.is_err_and(|e| e.kind() == io::ErrorKind::NotFound));
        }
        assert!(dirs(config.path())?.is_empty());
    }
    Ok(())
}

#[test]
fn delete_cannot_remove_staging_or_resurrect_a_tour() -> Test {
    for publish_first in [true, false] {
        let config = tempfile::tempdir()?;
        let mut request = recording(config.path())?;
        let id = TourId([42; 16]);
        request.store.candidate = Some(id);
        let mut remover = Store::new(config.path());
        let (rx, barrier) = if publish_first {
            pause_at(&mut request.store, "publish")
        } else {
            pause_at(&mut remover, "delete")
        };
        let checked = sample()?;
        let (go, start) = mpsc::channel();
        let (send, wait) = mpsc::channel();
        let publish = std::thread::spawn(move || {
            if !publish_first {
                start.recv().map_err(|_| "channel closed")?;
            }
            request.finish(
                &checked,
                &[],
                |status| assert!(matches!(status,Publication::Saved(key) if *key==id)),
                |_| Ok(()),
            )
        });
        let delete = std::thread::spawn(move || {
            if publish_first {
                wait.recv().map_err(io::Error::other)?;
            }
            remover.delete(id)
        });
        rx.recv_timeout(std::time::Duration::from_secs(5))?;
        if publish_first {
            send.send(())?
        } else {
            go.send(())?
        }
        barrier.wait();
        publish.join().map_err(|_| "publish panicked")??;
        let deleted = delete.join().map_err(|_| "delete panicked")?;
        if publish_first {
            deleted?
        } else {
            assert!(deleted.is_err_and(|e| e.kind() == io::ErrorKind::NotFound))
        }
        assert_eq!(Store::new(config.path()).open(id).is_ok(), !publish_first);
    }
    Ok(())
}

#[test]
fn damaged_and_future_files_do_not_hide_good_saves() -> Test {
    let config = tempfile::tempdir()?;
    let store = Store::new(config.path());
    let good = saved(config.path())?;
    let damaged = saved(config.path())?;
    let future = saved(config.path())?;
    let unsafe_id = saved(config.path())?;
    let path = |id: TourId, name: &str| store.root.join(id.to_string()).join(name);
    fs::write(path(damaged, "notices.json"), "invalid")?;
    let meta = path(future, "meta.json");
    let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&meta)?)?;
    raw["version"] = serde_json::json!(2);
    fs::write(&meta, serde_json::to_vec(&raw)?)?;
    let target = path(good, "bundle.json");
    let link = path(unsafe_id, "bundle.json");
    fs::remove_file(&link)?;
    symlink(&target, &link)?;
    let list = store.list(80)?;
    for id in [good, damaged, future, unsafe_id] {
        assert!(list.contains(&id.to_string()), "{list}")
    }
    assert!(list.to_lowercase().contains("upgrade"));
    for id in [damaged, future, unsafe_id] {
        assert!(store.open(id).is_err())
    }
    for id in [future, unsafe_id] {
        assert!(store.delete(id).is_err())
    }
    store.delete(damaged)?;
    assert_eq!(store.open(good)?.0.encode(), sample()?.encode());
    Ok(())
}

#[test]
fn changed_quotes_block_reopen() -> Test {
    let config = tempfile::tempdir()?;
    let store = Store::new(config.path());
    let id = saved(config.path())?;
    let dir = store.root.join(id.to_string());
    let bundle = dir.join("bundle.json");
    let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&bundle)?)?;
    raw["story"]["setup"]["after"]["lines"][0] = serde_json::json!("forged\n");
    let bytes = serde_json::to_vec(&raw)?;
    fs::write(bundle, &bytes)?;
    let path = dir.join("meta.json");
    let mut meta: Metadata = serde_json::from_slice(&fs::read(&path)?)?;
    meta.digest = digest(&bytes, b"[]");
    fs::write(path, serde_json::to_vec(&meta)?)?;
    assert!(store.open(id).is_err());
    Ok(())
}

#[test]
#[ignore = "child process killed by the delete boundary test"]
fn interrupted_delete() -> Test {
    let mut input = io::stdin().lock().lines();
    let mut store = Store::new(Path::new(&input.next().ok_or("root")??));
    let id = TourId::parse(&input.next().ok_or("id")??)?;
    let point = input.next().ok_or("step")??;
    store.checkpoint = Box::new(move |step| {
        if step == point {
            println!("paused");
            io::stdout().flush()?;
            loop {
                std::thread::park()
            }
        }
        Ok(())
    });
    store.delete(id)?;
    Err("no interruption".into())
}

#[test]
fn a_kill_during_delete_leaves_a_whole_tour_or_no_tour() -> Test {
    for point in [
        "delete",
        "renamed",
        "delete-sync",
        "unlinked",
        "removed",
        "clean",
    ] {
        let config = tempfile::tempdir()?;
        let sibling = saved(config.path())?;
        let id = saved(config.path())?;
        let mut child = Command::new(std::env::current_exe()?)
            .args([
                "--ignored",
                "--exact",
                "chat::tour::store::tests::interrupted_delete",
                "--nocapture",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        writeln!(
            child.stdin.take().ok_or("stdin")?,
            "{}\n{id}\n{point}",
            config.path().display()
        )?;
        let reached = BufReader::new(child.stdout.take().ok_or("stdout")?)
            .lines()
            .map_while(Result::ok)
            .any(|line| line.contains("paused"));
        if reached {
            child.kill()?
        }
        assert!(!child.wait()?.success() && reached, "{point}");
        let store = Store::new(config.path());
        assert_eq!(store.open(sibling)?.0.encode(), sample()?.encode());
        assert_eq!(store.open(id).is_ok(), point == "delete");
        assert_eq!(
            dirs(config.path())?.len(),
            1 + usize::from(point == "delete")
        );
    }
    Ok(())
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

#[test]
fn unsafe_leftovers_do_not_prevent_list_open_or_delete() -> Test {
    beside_leftovers(|config, good, stray| {
        let store = Store::new(config);
        let listed = store.list(80);
        assert!(listed.is_ok(), "{listed:?}");
        let listed = listed?;
        assert!(listed.contains(&good.to_string()));
        assert!(!listed.contains(&stray.to_string()));
        assert_eq!(store.ids()?, [good]);
        assert!(store
            .open(stray)
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound));
        assert_eq!(store.open(good)?.0.encode(), sample()?.encode());
        store.delete(good)?;
        assert!(store.ids()?.is_empty());
        Ok(())
    })
}

#[test]
fn remote_addresses_list_as_host_and_port() -> Test {
    use ralph_core::{chat_socket::StoreKey, serve_access::ConnectTarget};
    for address in ["192.0.2.1", "chat.example.test"] {
        let config = tempfile::tempdir()?;
        let target =
            ConnectTarget::parse(&format!("ralph://{address}:7001/?token={}", "a".repeat(64)))
                .map_err(|e| e.to_string())?;
        let origin = ChatOrigin::connected(&target, StoreKey::of(config.path()), None);
        let store = Store::new(config.path());
        Recording::prepare(Store::new(config.path()), &WorkerId::parse("w1")?, origin)?.finish(
            &sample()?,
            &[],
            |status| assert!(matches!(status, Publication::Saved(_))),
            |_| Ok(()),
        )?;
        let list = store.list(120)?;
        assert!(list.contains(&format!("{address}:7001")), "{list}");
        assert!(!list.contains("token"));
    }
    Ok(())
}
