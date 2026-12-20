use super::*;

#[test]
fn unknown_fx_spend_stops_capped_run() {
    let file = approved(plan());
    let unpriced = Ended {
        cost_usd: None,
        ..ended(&file)
    };
    let ticked = tick(&driving(0, Awaiting::Turn, spent(1, 0.25)), &unpriced);
    assert_eq!(ticked.next, Next::Stop(StopReason::CostCap));
    let free = Ended {
        cost_usd: Some(0.0),
        ..ended(&file)
    };
    let ticked = tick(&driving(0, Awaiting::Turn, spent(1, 0.25)), &free);
    assert_eq!(ticked.next, hold("E1"));
}
