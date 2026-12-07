use crate::chat::memory::{read_optional, Store};
use crate::private_file::check_path;
use ralph_core::chat_cut_off::{
    cut_off_rows, encode_cut_turn, parse_leftover, CutTurn, Leftover, CUT_TURN_FILE,
};
use ralph_core::worker::PENDING_TURN_FILE;
use std::fs;
use std::io;
use std::path::Path;

pub(super) fn begin(store: &Store, cut: &CutTurn) -> io::Result<()> {
    fs::create_dir_all(store.dir())?;
    let path = store.dir().join(CUT_TURN_FILE);
    check_path(&path)?;
    fs::write(path, encode_cut_turn(cut).map_err(io::Error::other)?)?;
    store.set_pending_turn(cut.trigger)
}

pub(super) fn record(store: &Store, left: &Leftover) -> io::Result<()> {
    if *left == Leftover::None {
        return Ok(());
    }
    let (log, _) = store.load_log_quiet()?;
    cut_off_rows(left, &log)
        .iter()
        .try_for_each(|(role, text)| store.append(*role, text))
}

pub(super) fn settle(dir: &Path) -> io::Result<()> {
    let store = Store::new(dir.to_path_buf());
    let marker = read_optional(&dir.join(PENDING_TURN_FILE))?;
    let stored = read_optional(&dir.join(CUT_TURN_FILE))?;
    let left = parse_leftover(&String::from_utf8_lossy(&marker), &stored);
    record(&store, &left)?;
    store.clear_pending_turn();
    Ok(())
}
