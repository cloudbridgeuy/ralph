use ralph_core::chat_view::{focused_float_argv, RexLocation};
use std::io::{IsTerminal, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(super) struct Player {
    pub(super) version: String,
    executable: String,
    location: RexLocation,
}

pub(super) fn probe() -> Result<Player, String> {
    let dir = tempfile::Builder::new()
        .prefix("rt-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .map_err(|e| e.to_string())?;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(
            "Open ralph chat in Rex to play a tour. You can still use `/diff worker <id>` here."
                .into(),
        );
    }
    let mut child = Command::new("nvim")
        .current_dir(dir.path())
        .args(["--clean", "-n", "-i", "NONE", "--headless", "+lua print(vim.json.encode({path=vim.v.progpath,version=vim.version()}))", "+qa"])
        .stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound {
            "/tour needs Neovim 0.12 or newer. Install Neovim and put nvim on PATH, then try again.".to_owned()
        } else { format!("Neovim probe failed: {e}") })?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Neovim probe timed out; repair your Neovim installation".into());
        };
        std::thread::park_timeout(remaining.min(Duration::from_millis(10)));
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("Neovim probe failed; repair your Neovim installation".into());
    }
    let probe: serde_json::Value =
        serde_json::from_slice(&output.stderr).map_err(|e| format!("Neovim probe failed: {e}"))?;
    let executable = probe["path"]
        .as_str()
        .filter(|p| Path::new(p).is_absolute())
        .ok_or("Neovim probe did not return an absolute path")?
        .to_owned();
    let v = &probe["version"];
    let major = v["major"]
        .as_u64()
        .ok_or("Neovim probe returned no version")?;
    let minor = v["minor"]
        .as_u64()
        .ok_or("Neovim probe returned no version")?;
    let patch = v["patch"]
        .as_u64()
        .ok_or("Neovim probe returned no version")?;
    let version = format!("{major}.{minor}.{patch}");
    let location = super::super::rex::location().map_err(|_| {
        "Open ralph chat in Rex to play a tour. You can still use `/diff worker <id>` here."
            .to_owned()
    })?;
    Ok(Player {
        version,
        executable,
        location,
    })
}

pub(super) struct Transfer<'a> {
    dir: PathBuf,
    bytes: Option<&'a [u8]>,
    deadline: Instant,
}

impl<'a> Transfer<'a> {
    pub(super) fn new(dir: &Path, bytes: &'a [u8], deadline: Instant) -> Result<Self, String> {
        Ok(Self {
            dir: dir.to_owned(),
            bytes: Some(bytes),
            deadline,
        })
    }
    pub(super) fn deliver(&mut self, stream: &mut UnixStream, now: Instant) -> Result<(), String> {
        let bytes = self.bytes.take().ok_or("transfer already claimed")?;
        if now >= self.deadline {
            return Err("transfer expired".into());
        }
        let mut remaining = bytes;
        while !remaining.is_empty() {
            let timeout = self
                .deadline
                .checked_duration_since(Instant::now())
                .ok_or("transfer expired")?;
            stream
                .set_write_timeout(Some(timeout))
                .map_err(|e| e.to_string())?;
            let count = stream.write(remaining).map_err(|e| e.to_string())?;
            if count == 0 {
                return Err("transfer disconnected".into());
            }
            remaining = &remaining[count..];
        }
        Ok(())
    }
    pub(super) fn cancel(&mut self) -> Result<(), String> {
        std::fs::remove_dir_all(&self.dir).map_err(|e| e.to_string())
    }
}

impl Player {
    pub(super) fn play(
        self,
        bundle: &ralph_core::tour::CheckedBundle,
        notices: &[String],
        status: &super::store::Publication,
    ) -> Result<(), String> {
        if super::super::rex::location()? != self.location {
            return Err("Rex location changed".into());
        }
        let dir = tempfile::Builder::new()
            .prefix("rt-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .map_err(|e| e.to_string())?;
        let path = std::fs::canonicalize(dir.path()).map_err(|e| e.to_string())?;
        let socket = path.join("s");
        let listener = UnixListener::bind(&socket).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let cwd = path.to_str().ok_or("invalid runtime path")?;
        let expected = serde_json::to_string(cwd).map_err(|e| e.to_string())?;
        let bootstrap = format!("local expected = {}\n", expected)
            + r#"local uv = vim.uv
local runtime = uv.fs_realpath(vim.fn.getcwd())
local source = debug.getinfo(1, 'S').source:sub(2)
if runtime ~= expected or uv.fs_realpath(source) ~= expected .. '/player.lua' then vim.cmd('qa!'); return end
local pipe = uv.new_pipe(false)
local chunks = {}
local done = false
pipe:connect('./s', function(err)
  if err then done = true; return end
  pipe:read_start(function(e, data)
    if e then done = true; return end
    if data then table.insert(chunks, data) else
      pipe:read_stop()
      local ok, transport = pcall(vim.json.decode, table.concat(chunks))
      if not ok then done = true; return end
      _G.tour_unsaved = transport.unsaved
      _G.tour_bundle = transport.bundle
      _G.tour_bundle.notices = transport.notices
      pipe:write('OK', function(err) if err then _G.tour_bundle = nil end; pipe:close(); done = true end)
    end
  end)
end)
vim.wait(10000, function() return done end)
if not done or not _G.tour_bundle then if not pipe:is_closing() then pipe:close() end; vim.cmd('qa!'); return end
vim.api.nvim_create_autocmd('VimLeavePre', { once = true, callback = function() uv.fs_unlink(runtime .. '/s'); uv.fs_unlink(runtime .. '/player.lua'); uv.fs_rmdir(runtime) end })
"#;
        std::fs::write(
            path.join("player.lua"),
            format!("{}\n{}", bootstrap, include_str!("player.lua")),
        )
        .map_err(|e| e.to_string())?;
        let argv = [
            self.executable,
            "--clean".into(),
            "-n".into(),
            "-i".into(),
            "NONE".into(),
            "-u".into(),
            "./player.lua".into(),
        ];
        let deadline = Instant::now() + Duration::from_secs(10);
        super::super::rex::open(&focused_float_argv(&self.location, "Tour", &argv, cwd))?;
        let encoded = format!(
            "{{\"bundle\":{},\"notices\":{},\"unsaved\":{}}}",
            bundle.encode(),
            serde_json::to_string(notices).map_err(|e| e.to_string())?,
            !matches!(status, super::store::Publication::Saved(_))
        );
        let mut transfer = Transfer::new(&path, encoded.as_bytes(), deadline)?;
        let result = handoff(&listener, &mut transfer, deadline);
        if let Err(error) = result {
            let _ = transfer.cancel();
            return Err(error);
        }
        for artifact in [socket, path.join("player.lua")] {
            if let Err(error) = std::fs::remove_file(artifact) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(error.to_string());
                }
            }
        }
        let _ = dir.keep();
        Ok(())
    }
}

pub(super) fn handoff(
    listener: &UnixListener,
    transfer: &mut Transfer<'_>,
    deadline: Instant,
) -> Result<(), String> {
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                if let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                    std::thread::park_timeout(remaining.min(Duration::from_millis(10)));
                }
            }
            Err(e) => return Err(format!("player connection failed: {e}")),
        }
    };
    stream.set_nonblocking(false).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(
            deadline
                .checked_duration_since(Instant::now())
                .ok_or("transfer expired")?,
        ))
        .map_err(|e| e.to_string())?;
    transfer.deliver(&mut stream, Instant::now())?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|e| e.to_string())?;
    let mut ack = [0; 2];
    stream.read_exact(&mut ack).map_err(|e| e.to_string())?;
    if &ack != b"OK" {
        return Err("invalid player acknowledgement".into());
    }
    Ok(())
}
