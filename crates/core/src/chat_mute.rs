use crate::chat_thread::config_root;
use crate::inbox_alert::AlertConfig;
use crate::schedule::{parse_after, parse_at};
use chrono::{DateTime, Duration as ChronoDuration, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MUTE_USAGE: &str =
    "Usage: /mute [sound] [<duration> | until HH:MM], /mute status, /unmute";

pub const UNMUTE: &str = "/unmute";

pub const MUTE_FILE: &str = "mute.json";

const STATUS: &str = "status";
const SOUND: &str = "sound";
const UNTIL: &str = "until";
const CLOCK: &str = "%H:%M";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MuteScope {
    All,
    Sound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MuteEnd {
    Never,
    At(DateTime<Utc>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mute {
    pub scope: MuteScope,
    pub end: MuteEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MuteSpan {
    Open,
    For(Duration),
    Until(NaiveTime),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MuteCommand {
    Start { scope: MuteScope, span: MuteSpan },
    Stop,
    Status,
    Refused(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub mute: Option<Mute>,
    pub reply: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MuteMarker {
    pub scope: MuteScope,
    pub until: Option<NaiveTime>,
}

#[derive(Serialize, Deserialize)]
struct MuteRecord {
    scope: MuteScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restored {
    Live(Mute),
    Lapsed,
    Unreadable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Persist {
    Keep,
    Write(Mute),
    Remove,
}

impl MuteMarker {
    pub fn variants(self) -> Vec<String> {
        let short = match self.scope {
            MuteScope::All => "muted",
            MuteScope::Sound => "sound off",
        };
        self.until
            .map(|until| format!("{short} until {}", until.format(CLOCK)))
            .into_iter()
            .chain(std::iter::once(short.to_string()))
            .collect()
    }
}

fn refused(reason: &str) -> MuteCommand {
    MuteCommand::Refused(format!("{reason}\n{MUTE_USAGE}"))
}

pub fn parse_mute_args(args: &str) -> MuteCommand {
    let words: Vec<&str> = args.split_whitespace().collect();
    if let [STATUS, rest @ ..] = words.as_slice() {
        return match rest {
            [] => MuteCommand::Status,
            _ => refused("/mute status takes no more words."),
        };
    }
    let (scope, rest) = match words.as_slice() {
        [SOUND, rest @ ..] => (MuteScope::Sound, rest),
        rest => (MuteScope::All, rest),
    };
    match parse_span(rest) {
        Ok(span) => MuteCommand::Start { scope, span },
        Err(reason) => refused(&reason),
    }
}

fn parse_span(words: &[&str]) -> Result<MuteSpan, String> {
    match words {
        [] => Ok(MuteSpan::Open),
        [UNTIL, clock] => NaiveTime::parse_from_str(clock, CLOCK)
            .map(MuteSpan::Until)
            .map_err(|_| format!("'{clock}' is not a time like 14:30.")),
        [UNTIL] => Err("until needs a time like 14:30.".to_string()),
        [length] => parse_after(length)
            .map(MuteSpan::For)
            .map_err(|_| format!("'{length}' is not a duration like 30m, 2h or 1h30m.")),
        _ => Err(format!("'{}' is not a mute.", words.join(" "))),
    }
}

pub fn parse_unmute_args(args: &str) -> MuteCommand {
    match args.trim() {
        "" => MuteCommand::Stop,
        _ => refused("/unmute takes no arguments."),
    }
}

pub fn begin<Tz: TimeZone>(
    scope: MuteScope,
    span: MuteSpan,
    now: DateTime<Utc>,
    zone: &Tz,
) -> Result<Mute, String> {
    let end = match span {
        MuteSpan::Open => MuteEnd::Never,
        MuteSpan::For(length) => ChronoDuration::from_std(length)
            .ok()
            .and_then(|length| now.checked_add_signed(length))
            .map(MuteEnd::At)
            .ok_or_else(|| "That mute is too long.".to_string())?,
        MuteSpan::Until(clock) => {
            let clock = clock.format(CLOCK).to_string();
            parse_at(&clock, now, zone).map(MuteEnd::At).map_err(|_| {
                format!("{clock} does not exist in the local time zone today or tomorrow.")
            })?
        }
    };
    Ok(Mute { scope, end })
}

pub fn live(mute: Option<Mute>, now: DateTime<Utc>) -> Option<Mute> {
    mute.filter(|mute| match mute.end {
        MuteEnd::Never => true,
        MuteEnd::At(end) => now < end,
    })
}

pub fn lapsed(mute: Option<Mute>, now: DateTime<Utc>) -> bool {
    mute.is_some() && live(mute, now).is_none()
}

pub fn effective(config: &AlertConfig, mute: Option<Mute>, now: DateTime<Utc>) -> AlertConfig {
    let scope = live(mute, now).map(|mute| mute.scope);
    AlertConfig {
        sound: config.sound && scope.is_none(),
        notification: config.notification && scope != Some(MuteScope::All),
        ..*config
    }
}

pub fn apply<Tz: TimeZone>(
    command: MuteCommand,
    config: &AlertConfig,
    mute: Option<Mute>,
    now: DateTime<Utc>,
    zone: &Tz,
) -> Applied {
    let mute = live(mute, now);
    match command {
        MuteCommand::Start { scope, span } => match begin(scope, span, now, zone) {
            Ok(started) => Applied {
                mute: Some(started),
                reply: describe(started, now, zone),
            },
            Err(reason) => Applied {
                mute,
                reply: format!("{reason}\n{MUTE_USAGE}"),
            },
        },
        MuteCommand::Stop => Applied {
            mute: None,
            reply: match mute {
                Some(_) => "Unmuted.",
                None => "Not muted.",
            }
            .to_string(),
        },
        MuteCommand::Status => Applied {
            mute,
            reply: status_text(config, mute, now, zone),
        },
        MuteCommand::Refused(reply) => Applied { mute, reply },
    }
}

fn describe<Tz: TimeZone>(mute: Mute, now: DateTime<Utc>, zone: &Tz) -> String {
    let what = match mute.scope {
        MuteScope::All => "Muted",
        MuteScope::Sound => "Sound muted",
    };
    match mute.end {
        MuteEnd::Never => format!("{what}; /unmute to end it."),
        MuteEnd::At(end) => format!("{what} until {}.", local_end(end, now, zone)),
    }
}

fn local_end<Tz: TimeZone>(end: DateTime<Utc>, now: DateTime<Utc>, zone: &Tz) -> String {
    let end = end.with_timezone(zone).naive_local();
    let today = now.with_timezone(zone).naive_local().date();
    let clock = end.format(CLOCK);
    match (end.date() - today).num_days() {
        0 => clock.to_string(),
        1 => format!("{clock} tomorrow"),
        _ => end.format("%Y-%m-%d %H:%M").to_string(),
    }
}

pub fn status_text<Tz: TimeZone>(
    config: &AlertConfig,
    mute: Option<Mute>,
    now: DateTime<Utc>,
    zone: &Tz,
) -> String {
    let mute = live(mute, now);
    let head = mute.map_or_else(
        || "Not muted.".to_string(),
        |mute| describe(mute, now, zone),
    );
    let after = effective(config, mute, now);
    let part = |configured: bool, kept: bool| match (configured, kept) {
        (false, _) => "off (config or flag)",
        (true, true) => "on",
        (true, false) => "muted",
    };
    format!(
        "{head} Sound: {}. Notification: {}.",
        part(config.sound, after.sound),
        part(config.notification, after.notification)
    )
}

pub fn marker<Tz: TimeZone>(
    mute: Option<Mute>,
    now: DateTime<Utc>,
    zone: &Tz,
) -> Option<MuteMarker> {
    live(mute, now).map(|mute| MuteMarker {
        scope: mute.scope,
        until: match mute.end {
            MuteEnd::Never => None,
            MuteEnd::At(end) => Some(end.with_timezone(zone).time()),
        },
    })
}

pub fn mute_path(store: &Path) -> PathBuf {
    config_root(store).join(MUTE_FILE)
}

pub fn encode(mute: Mute) -> String {
    let record = MuteRecord {
        scope: mute.scope,
        until: match mute.end {
            MuteEnd::Never => None,
            MuteEnd::At(end) => Some(end),
        },
    };
    let text = serde_json::to_string(&record).unwrap_or_default();
    format!("{text}\n")
}

pub fn restore(text: &str, now: DateTime<Utc>) -> Restored {
    match serde_json::from_str::<MuteRecord>(text) {
        Err(error) => Restored::Unreadable(error.to_string()),
        Ok(record) => {
            let mute = Mute {
                scope: record.scope,
                end: record.until.map_or(MuteEnd::Never, MuteEnd::At),
            };
            live(Some(mute), now).map_or(Restored::Lapsed, Restored::Live)
        }
    }
}

pub fn persist(before: Option<Mute>, after: Option<Mute>) -> Persist {
    match (before, after) {
        (None, None) => Persist::Keep,
        (Some(_), None) => Persist::Remove,
        (before, Some(after)) if before == Some(after) => Persist::Keep,
        (_, Some(after)) => Persist::Write(after),
    }
}

pub fn mute_summary<Tz: TimeZone>(
    config: &AlertConfig,
    mute: Option<Mute>,
    now: DateTime<Utc>,
    zone: &Tz,
) -> String {
    let mute = live(mute, now);
    let after = effective(config, mute, now);
    let runtime = match mute.map(|mute| mute.end) {
        Some(MuteEnd::At(end)) => format!("runtime until {}", local_end(end, now, zone)),
        _ => "runtime".to_string(),
    };
    let part = |name: &str, configured: bool, kept: bool| match (configured, kept) {
        (false, _) => format!("{name} off [config]"),
        (true, true) => format!("{name} on [config]"),
        (true, false) => format!("{name} muted [{runtime}]"),
    };
    match (after.sound, after.notification) {
        (true, true) => "mute: none".to_string(),
        _ => format!(
            "mute: {}, {}",
            part("sound", config.sound, after.sound),
            part("notification", config.notification, after.notification)
        ),
    }
}

#[cfg(test)]
mod tests;
