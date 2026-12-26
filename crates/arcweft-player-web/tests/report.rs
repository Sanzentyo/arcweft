use arcweft_player_web::report::WebObservationReport;
use arcweft_runtime_driver::{
    clock::RuntimeClockStep,
    session::{BundleSession, BundleSessionOptions, BundleStepInput},
};

#[test]
fn web_report_preserves_the_clock_and_input_gate_of_a_playable_bundle() {
    let mut session = BundleSession::from_awfb_bytes(
        include_bytes!("../../../web/demo.awfb"),
        BundleSessionOptions::for_player(),
    )
    .unwrap();
    let clock = RuntimeClockStep::from_millis(9, 16).unwrap();
    let step = session.step_with_clock(clock, BundleStepInput::default());
    let report = WebObservationReport::from_step(&step, 0);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["logical_tick"], 9);
    assert_eq!(json["logical_dt_millis"], 16);
    assert!(json.get("task_deliveries").is_none());
    let decoded: WebObservationReport = serde_json::from_value(json).unwrap();
    assert_eq!(decoded, report);
    let dialogue = decoded.dialogue.expect("the demo opens on a dialogue");
    assert_eq!(dialogue.page_count, 2);
    assert_eq!(dialogue.page_index, Some(0));
    assert!(dialogue.waiting_for_advance);
}
