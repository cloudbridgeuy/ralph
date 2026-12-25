#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Plain,
    Ok,
    Warn,
    Bad,
}

impl Tone {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Tone::Plain => "plain",
            Tone::Ok => "ok",
            Tone::Warn => "warn",
            Tone::Bad => "bad",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cell {
    pub(crate) ch: char,
    pub(crate) tone: Tone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lane {
    Head,
    Open,
    Parked,
    Merged,
    Dropped,
}

const fn cell(ch: char, tone: Tone) -> Cell {
    Cell { ch, tone }
}

const fn trunk_cell(last: bool) -> Cell {
    cell(if last { '╰' } else { '├' }, Tone::Plain)
}

pub(crate) const fn lane_cells(lane: Lane, last: bool) -> [Cell; 3] {
    let trunk = trunk_cell(last);
    match lane {
        Lane::Head => [
            cell('●', Tone::Plain),
            cell(' ', Tone::Plain),
            cell(' ', Tone::Plain),
        ],
        Lane::Open => [trunk, cell('─', Tone::Plain), cell('○', Tone::Plain)],
        Lane::Parked => [trunk, cell('─', Tone::Warn), cell('○', Tone::Warn)],
        Lane::Merged => [trunk, cell('◄', Tone::Ok), cell('●', Tone::Ok)],
        Lane::Dropped => [trunk, cell('─', Tone::Bad), cell('✕', Tone::Bad)],
    }
}
