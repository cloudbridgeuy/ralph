use super::kind::HarnessId;
use super::target::SpawnTarget;
use crate::stream::ModelName;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};

pub const SPAWN_RECORD_DIR: &str = "spawn";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tracker {
    Linear,
    Jira,
}

impl Tracker {
    fn name(self) -> &'static str {
        match self {
            Tracker::Linear => "linear",
            Tracker::Jira => "jira",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    pub key: String,
    pub tracker: Option<Tracker>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketKeys {
    #[serde(default)]
    pub linear: Vec<String>,
    #[serde(default)]
    pub jira: Vec<String>,
}

impl TicketKeys {
    fn tracker_of(&self, key: &str) -> Option<Tracker> {
        let (prefix, number) = key.rsplit_once('-')?;
        let numeric = !number.is_empty() && number.chars().all(|c| c.is_ascii_digit());
        if !numeric {
            None
        } else if self.linear.iter().any(|known| known == prefix) {
            Some(Tracker::Linear)
        } else if self.jira.iter().any(|known| known == prefix) {
            Some(Tracker::Jira)
        } else {
            None
        }
    }
}

pub fn resolve_ticket(id: &str, explicit: Option<&str>, keys: &TicketKeys) -> Option<Ticket> {
    let tracker = keys.tracker_of(explicit.unwrap_or(id));
    match explicit {
        Some(key) => Some(Ticket {
            key: key.to_string(),
            tracker,
        }),
        None => tracker.map(|tracker| Ticket {
            key: id.to_string(),
            tracker: Some(tracker),
        }),
    }
}

pub fn ticket_line(ticket: &Ticket) -> String {
    match ticket.tracker {
        Some(tracker) => format!("{} ({})", ticket.key, tracker.name()),
        None => ticket.key.clone(),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "placement", rename_all = "snake_case")]
pub enum SpawnPlacement {
    #[default]
    Cwd,
    Repo {
        repo: PathBuf,
    },
    Lane {
        repo: PathBuf,
        lane: String,
    },
    InPlace {
        dir: PathBuf,
    },
    CwdLane {
        lane: String,
    },
}

fn read_placement<'de, D: Deserializer<'de>>(d: D) -> Result<SpawnPlacement, D::Error> {
    #[derive(Deserialize)]
    struct Legacy {
        repo: Option<PathBuf>,
        lane: Option<String>,
    }
    use SpawnPlacement::*;
    let raw = serde_json::Value::deserialize(d)?;
    if raw.get("placement").is_some() {
        return serde_json::from_value(raw).map_err(serde::de::Error::custom);
    }
    let Legacy { repo, lane } = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;
    Ok(match (repo, lane) {
        (None, None) => Cwd,
        (Some(repo), None) => Repo { repo },
        (Some(repo), Some(lane)) => Lane { repo, lane },
        (None, Some(lane)) => CwdLane { lane },
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracker: Option<Tracker>,
    #[serde(default)]
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_sha: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient_harness",
        skip_serializing_if = "Option::is_none"
    )]
    pub harness: Option<HarnessId>,
    #[serde(
        default,
        deserialize_with = "lenient_model",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<ModelName>,
    #[serde(flatten, deserialize_with = "read_placement")]
    pub placement: SpawnPlacement,
}

pub fn parse_display_model(raw: &str) -> Option<ModelName> {
    (!raw.trim().is_empty() && !raw.chars().any(char::is_control))
        .then(|| ModelName::parse(raw))
        .flatten()
}

pub fn lenient_model<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ModelName>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value
        .as_ref()
        .and_then(serde_json::Value::as_str)
        .and_then(parse_display_model))
}

fn lenient_harness<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<HarnessId>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

impl SpawnRecord {
    pub fn new(
        ticket: Option<Ticket>,
        base_sha: Option<String>,
        harness: HarnessId,
        at: u64,
    ) -> Self {
        Self {
            tracker: ticket.as_ref().and_then(|ticket| ticket.tracker),
            ticket: ticket.map(|ticket| ticket.key),
            at,
            base_sha,
            harness: Some(harness),
            model: None,
            placement: SpawnPlacement::Cwd,
        }
    }

    pub fn with_target(mut self, target: &SpawnTarget) -> Self {
        self.placement = match target {
            SpawnTarget::Cwd { .. } => SpawnPlacement::Cwd,
            SpawnTarget::InPlace { dir } => SpawnPlacement::InPlace { dir: dir.clone() },
            SpawnTarget::Repo { repo } => SpawnPlacement::Repo { repo: repo.clone() },
            SpawnTarget::Lane { repo, worktree, .. } => SpawnPlacement::Lane {
                repo: repo.clone(),
                lane: worktree.to_string_lossy().into_owned(),
            },
        };
        self
    }

    pub fn lane(&self) -> Option<&str> {
        match &self.placement {
            SpawnPlacement::Lane { lane, .. } | SpawnPlacement::CwdLane { lane } => Some(lane),
            _ => None,
        }
    }

    pub fn ticket(&self) -> Option<Ticket> {
        self.ticket.as_ref().map(|key| Ticket {
            key: key.clone(),
            tracker: self.tracker,
        })
    }
}

pub fn spawn_record_path(store: &Path, id: &str) -> PathBuf {
    store.join(SPAWN_RECORD_DIR).join(id)
}

pub fn encode_spawn_record(record: &SpawnRecord) -> serde_json::Result<String> {
    serde_json::to_string(record)
}

pub fn decode_spawn_record(raw: &str) -> Option<SpawnRecord> {
    serde_json::from_str(raw).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_model_metadata_is_lenient() {
        for value in [
            serde_json::json!(""),
            serde_json::json!("  "),
            serde_json::json!("x\ny"),
            serde_json::json!("x\ty"),
            serde_json::json!("x\u{1b}y"),
            serde_json::json!(7),
            serde_json::json!({}),
        ] {
            let raw = serde_json::json!({"model": value, "ticket": "GUZ-1", "repo": "/repo", "lane": "/lane"}).to_string();
            let record = decode_spawn_record(&raw).unwrap();
            assert_eq!(record.model, None);
            assert_eq!(record.ticket.as_deref(), Some("GUZ-1"));
            assert!(
                matches!(&record.placement, SpawnPlacement::Lane {repo,..} if repo == Path::new("/repo"))
            );
            assert_eq!(record.lane(), Some("/lane"));
        }
        let record = decode_spawn_record(r#"{"model":"openai/gpt-6"}"#).unwrap();
        assert_eq!(
            record.model.as_ref().map(|model| model.as_str()),
            Some("openai/gpt-6")
        );
        assert_eq!(
            decode_spawn_record(&encode_spawn_record(&record).unwrap()),
            Some(record)
        );
        assert_eq!(decode_spawn_record("{}").unwrap().model, None);
    }

    fn keys() -> TicketKeys {
        TicketKeys {
            linear: vec!["GUZ".into()],
            jira: vec!["VP20".into(), "KODA".into()],
        }
    }

    fn ticket(key: &str, tracker: Option<Tracker>) -> Option<Ticket> {
        Some(Ticket {
            key: key.into(),
            tracker,
        })
    }

    #[test]
    fn an_id_with_a_linear_key_resolves_to_linear() {
        assert_eq!(
            resolve_ticket("GUZ-918", None, &keys()),
            ticket("GUZ-918", Some(Tracker::Linear))
        );
    }

    #[test]
    fn an_id_with_a_jira_key_resolves_to_jira() {
        assert_eq!(
            resolve_ticket("VP20-7", None, &keys()),
            ticket("VP20-7", Some(Tracker::Jira))
        );
        assert_eq!(
            resolve_ticket("KODA-1234", None, &keys()),
            ticket("KODA-1234", Some(Tracker::Jira))
        );
    }

    #[test]
    fn an_id_without_a_configured_key_has_no_ticket() {
        assert_eq!(resolve_ticket("FOO-1", None, &keys()), None);
        assert_eq!(resolve_ticket("fix-bug", None, &keys()), None);
        assert_eq!(
            resolve_ticket("GUZ-918", None, &TicketKeys::default()),
            None
        );
    }

    #[test]
    fn the_key_match_is_case_sensitive() {
        assert_eq!(resolve_ticket("guz-918", None, &keys()), None);
    }

    #[test]
    fn the_number_must_be_one_or_more_digits() {
        for id in ["GUZ-12a", "GUZ-", "GUZ", "GUZ-1-2a", "GUZ--1", "GUZ-+1"] {
            assert_eq!(resolve_ticket(id, None, &keys()), None, "{id}");
        }
    }

    #[test]
    fn the_key_must_match_whole() {
        assert_eq!(resolve_ticket("XGUZ-1", None, &keys()), None);
        assert_eq!(resolve_ticket("GU-1", None, &keys()), None);
    }

    #[test]
    fn an_explicit_ticket_wins_over_the_id() {
        assert_eq!(
            resolve_ticket("GUZ-1", Some("KODA-5"), &keys()),
            ticket("KODA-5", Some(Tracker::Jira))
        );
        assert_eq!(
            resolve_ticket("scratch", Some("GUZ-9"), &keys()),
            ticket("GUZ-9", Some(Tracker::Linear))
        );
    }

    #[test]
    fn an_explicit_unknown_ticket_is_kept_without_a_tracker() {
        assert_eq!(
            resolve_ticket("GUZ-1", Some("FOO-1"), &keys()),
            ticket("FOO-1", None)
        );
        assert_eq!(
            resolve_ticket("GUZ-1", Some("GUZ-1x"), &keys()),
            ticket("GUZ-1x", None)
        );
    }

    #[test]
    fn the_line_names_the_tracker_when_known() {
        assert_eq!(
            ticket_line(&Ticket {
                key: "GUZ-918".into(),
                tracker: Some(Tracker::Linear)
            }),
            "GUZ-918 (linear)"
        );
        assert_eq!(
            ticket_line(&Ticket {
                key: "KODA-1".into(),
                tracker: Some(Tracker::Jira)
            }),
            "KODA-1 (jira)"
        );
        assert_eq!(
            ticket_line(&Ticket {
                key: "FOO-1".into(),
                tracker: None
            }),
            "FOO-1"
        );
    }

    #[test]
    fn a_record_round_trips() {
        let record = SpawnRecord::new(
            ticket("GUZ-918", Some(Tracker::Linear)),
            Some("abc123".into()),
            HarnessId::Claude,
            1_767_225_600,
        );
        let encoded = encode_spawn_record(&record).unwrap();
        assert!(encoded.contains(r#""tracker":"linear""#), "{encoded}");
        assert!(encoded.contains(r#""harness":"claude""#), "{encoded}");
        assert!(encoded.contains(r#""base_sha":"abc123""#), "{encoded}");
        assert_eq!(decode_spawn_record(&encoded), Some(record.clone()));
        assert_eq!(record.ticket(), ticket("GUZ-918", Some(Tracker::Linear)));
    }

    #[test]
    fn a_record_without_a_ticket_has_none() {
        let record = SpawnRecord::new(None, None, HarnessId::Claude, 5);
        assert_eq!(
            encode_spawn_record(&record).unwrap(),
            r#"{"at":5,"harness":"claude","placement":"cwd"}"#
        );
        assert_eq!(record.ticket(), None);
    }

    #[test]
    fn a_record_with_missing_fields_decodes() {
        assert_eq!(
            decode_spawn_record("{}"),
            Some(SpawnRecord {
                ticket: None,
                tracker: None,
                at: 0,
                base_sha: None,
                harness: None,
                model: None,
                placement: SpawnPlacement::Cwd
            })
        );
        assert_eq!(
            decode_spawn_record(r#"{"ticket":"FOO-1"}"#)
                .unwrap()
                .ticket(),
            ticket("FOO-1", None)
        );
    }

    #[test]
    fn an_older_record_without_a_base_sha_decodes_with_none() {
        let record = decode_spawn_record(r#"{"at":9}"#).unwrap();
        assert_eq!(record.base_sha, None);
        let record = decode_spawn_record(r#"{"at":9,"base_sha":"abc"}"#).unwrap();
        assert_eq!(record.base_sha.as_deref(), Some("abc"));
    }

    #[test]
    fn an_older_record_without_a_harness_decodes_with_none() {
        let record = decode_spawn_record(r#"{"at":9,"base_sha":"abc"}"#).unwrap();
        assert_eq!(record.harness, None);
    }

    #[test]
    fn an_old_claude_tmux_record_keeps_the_other_fields() {
        let record = decode_spawn_record(
            r#"{"ticket":"GUZ-1","at":9,"base_sha":"abc","harness":"claude-tmux"}"#,
        )
        .unwrap();
        assert_eq!(record.ticket.as_deref(), Some("GUZ-1"));
        assert_eq!(record.at, 9);
        assert_eq!(record.base_sha.as_deref(), Some("abc"));
        assert_eq!(record.harness, None);
    }

    #[test]
    fn an_unknown_harness_keeps_the_other_fields() {
        let record = decode_spawn_record(
            r#"{"ticket":"GUZ-1","at":9,"base_sha":"abc","harness":"future-agent"}"#,
        )
        .unwrap();
        assert_eq!(record.harness, None);
        assert_eq!(record.ticket.as_deref(), Some("GUZ-1"));
        assert_eq!(record.at, 9);
        assert_eq!(record.base_sha.as_deref(), Some("abc"));
        let record = decode_spawn_record(r#"{"at":9,"harness":7}"#).unwrap();
        assert_eq!(record.harness, None);
        assert_eq!(record.at, 9);
    }

    #[test]
    fn unknown_fields_are_ignored_and_garbage_does_not_decode() {
        assert_eq!(
            decode_spawn_record(r#"{"at":9,"extra":"abc"}"#).unwrap().at,
            9
        );
        assert_eq!(decode_spawn_record("not json"), None);
        assert_eq!(decode_spawn_record(""), None);
    }

    #[test]
    fn the_record_sits_in_the_spawn_dir_under_the_worker_id() {
        assert_eq!(
            spawn_record_path(Path::new("/s"), "A"),
            PathBuf::from("/s/spawn/A")
        );
    }

    #[test]
    fn keys_default_to_empty_and_parse_from_toml_shaped_json() {
        assert_eq!(
            serde_json::from_str::<TicketKeys>("{}").unwrap(),
            TicketKeys::default()
        );
        let parsed: TicketKeys = serde_json::from_str(r#"{"jira":["KODA"]}"#).unwrap();
        assert_eq!(parsed.jira, ["KODA"]);
        assert!(parsed.linear.is_empty());
    }

    fn plain_record() -> SpawnRecord {
        SpawnRecord::new(None, None, HarnessId::Claude, 5)
    }

    #[test]
    fn a_cwd_target_leaves_the_record_without_a_repo() {
        let record = plain_record().with_target(&SpawnTarget::Cwd {
            repo: PathBuf::from("/p/r"),
        });
        assert_eq!(record, plain_record());
        assert_eq!(record.placement, SpawnPlacement::Cwd);
        assert!(record.lane().is_none());
    }

    #[test]
    fn a_repo_target_records_the_repo() {
        let record = plain_record().with_target(&SpawnTarget::Repo {
            repo: PathBuf::from("/p/a/vntana-model-ops"),
        });
        assert_eq!(
            record.placement,
            SpawnPlacement::Repo {
                repo: "/p/a/vntana-model-ops".into()
            }
        );
        assert!(record.lane().is_none());
    }

    #[test]
    fn a_lane_target_records_the_repo_and_the_lane_path() {
        let record = plain_record().with_target(&SpawnTarget::Lane {
            repo: PathBuf::from("/p/r"),
            worktree: PathBuf::from("/p/r/.worktrees/feat"),
            branch: Some("feat".into()),
        });
        assert!(
            matches!(&record.placement, SpawnPlacement::Lane {repo,..} if repo == Path::new("/p/r"))
        );
        assert_eq!(record.lane(), Some("/p/r/.worktrees/feat"));
    }

    #[test]
    fn a_target_record_round_trips_and_old_records_have_no_target() {
        let record = plain_record().with_target(&SpawnTarget::Lane {
            repo: PathBuf::from("/p/r"),
            worktree: PathBuf::from("/p/r/.worktrees/feat"),
            branch: None,
        });
        let raw = encode_spawn_record(&record).unwrap();
        assert_eq!(decode_spawn_record(&raw), Some(record));
        let old = decode_spawn_record(r#"{"at":5,"harness":"claude"}"#).unwrap();
        assert_eq!(old.placement, SpawnPlacement::Cwd);
    }

    #[test]
    fn legacy_records_without_placement_keep_cwd_repo_lane_and_lane_only_meanings() {
        use SpawnPlacement::*;
        for (json, expected) in [
            (r#"{}"#, Cwd),
            (r#"{"repo":null,"lane":null}"#, Cwd),
            (r#"{"repo":"/r"}"#, Repo { repo: "/r".into() }),
            (
                r#"{"repo":"/r","lane":"/l"}"#,
                Lane {
                    repo: "/r".into(),
                    lane: "/l".into(),
                },
            ),
            (r#"{"lane":"/l"}"#, CwdLane { lane: "/l".into() }),
        ] {
            let mut old: serde_json::Value = serde_json::from_str(json).unwrap();
            old["ticket"] = "GUZ-1".into();
            old["base_sha"] = "abc".into();
            old["model"] = "openai/gpt-6".into();
            let record = decode_spawn_record(&old.to_string()).unwrap();
            assert_eq!(record.placement, expected);
            assert_eq!(record.ticket.as_deref(), Some("GUZ-1"));
            assert_eq!(record.base_sha.as_deref(), Some("abc"));
            assert_eq!(record.model.unwrap().as_str(), "openai/gpt-6");
        }
    }

    #[test]
    fn every_placement_round_trips_with_one_top_level_tag() {
        use SpawnPlacement::*;
        for (placement, tag) in [
            (Cwd, "cwd"),
            (Repo { repo: "/r".into() }, "repo"),
            (
                Lane {
                    repo: "/r".into(),
                    lane: "/l".into(),
                },
                "lane",
            ),
            (CwdLane { lane: "/l".into() }, "cwd_lane"),
            (InPlace { dir: "/d".into() }, "in_place"),
        ] {
            let record = SpawnRecord {
                placement,
                ..plain_record()
            };
            let raw = encode_spawn_record(&record).unwrap();
            assert_eq!(raw.matches(r#""placement":"#).count(), 1);
            assert_eq!(serde_json::to_value(&record).unwrap()["placement"], tag);
            assert_eq!(decode_spawn_record(&raw), Some(record));
        }
    }

    #[test]
    fn an_unknown_tag_never_becomes_cwd() {
        for raw in [
            r#"{"placement":"other"}"#,
            r#"{"placement":null}"#,
            r#"{"placement":"in_place"}"#,
        ] {
            assert!(decode_spawn_record(raw).is_none(), "{raw}");
        }
    }
}
