use super::*;

fn stored_entry(source: &str, id: serde_json::Value) -> serde_json::Value {
    let report = serde_json::json!({"worker": "A", "at": "2026-01-01T00:00:00Z", "status": "done", "text": source});
    serde_json::json!({"id": id, "source": source, "report": report})
}

fn reloaded(stored: &impl Serialize) -> Ledger {
    let (ledger, skipped) = Ledger::decode(&serde_json::to_vec(stored).unwrap());
    assert!(skipped.is_empty());
    ledger
}

pub(super) fn saved_ids(ledger: &Ledger) -> serde_json::Value {
    let saved = serde_json::to_value(ledger).unwrap();
    let ids: Vec<_> = saved["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].clone())
        .collect();
    serde_json::json!({"next_id": saved["next_id"], "ids": ids})
}

pub(super) fn numbering(next_id: u64, ids: &[u64]) -> serde_json::Value {
    serde_json::json!({"next_id": next_id, "ids": ids})
}

#[test]
fn a_saved_ledger_numbers_every_entry_and_stores_the_next_id() {
    let mut ledger = Ledger::default();
    ledger.ingest([arrival("a"), arrival("b")]);
    assert_eq!(saved_ids(&ledger), numbering(3, &[1, 2]));
}

#[test]
fn a_removed_id_is_not_given_to_a_later_report() {
    let mut ledger = Ledger::default();
    ledger.ingest([arrival("a"), arrival("b")]);
    ledger.take(Selection::All);
    let mut ledger = reloaded(&ledger);
    ledger.ingest([arrival("a")]);
    assert_eq!(saved_ids(&ledger), numbering(4, &[3]));
}

#[test]
fn stored_ids_survive_a_reload() {
    let stored = serde_json::json!({
        "next_id": 9,
        "entries": [stored_entry("a", 7.into()), stored_entry("b", 3.into())],
    });
    assert_eq!(saved_ids(&reloaded(&stored)), numbering(9, &[7, 3]));
}

#[test]
fn a_repeated_or_unreadable_id_is_replaced_and_the_report_kept() {
    let too_large = u64::from(u32::MAX) + 1;
    let mut missing = stored_entry("d", 0.into());
    missing.as_object_mut().unwrap().remove("id");
    for next_id in [serde_json::json!("x"), serde_json::json!(4)] {
        let stored = serde_json::json!({
            "next_id": next_id,
            "entries": [
                stored_entry("a", 5.into()),
                stored_entry("b", 5.into()),
                stored_entry("c", "x".into()),
                missing.clone(),
                stored_entry("e", 0.into()),
                stored_entry("f", too_large.into()),
                stored_entry("g", 2.into()),
            ],
        });
        let ledger = reloaded(&stored);
        assert_eq!(sources(&ledger), ["a", "b", "c", "d", "e", "f", "g"]);
        assert_eq!(saved_ids(&ledger), numbering(11, &[5, 6, 7, 8, 9, 10, 2]));
    }
}

#[test]
fn a_known_arrival_keeps_its_id_and_takes_no_new_one() {
    let mut ledger = Ledger::default();
    ledger.ingest([arrival("a")]);
    ledger.ingest([arrival("a"), arrival("b")]);
    assert_eq!(saved_ids(&ledger), numbering(3, &[1, 2]));
}
