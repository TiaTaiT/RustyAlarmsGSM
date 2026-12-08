use crate::phone_book::PhoneBook;
use crate::sim800_logic::{
    AlarmCallDecision, AlarmDedupState, AlarmTransmissionDecision, LastSuccessRoute,
    UsbCommandState, build_failover_plan, decide_alarm_call, decide_alarm_transmission,
    is_number_authorized,
};
use crate::sim800_parser::SimSlot;

#[test]
fn suppresses_duplicate_alarm_calls_inside_window() {
    let mut dedup = AlarmDedupState::new();
    dedup.record_success("1234", 100);

    assert!(dedup.should_skip("1234", 150));
    assert!(!dedup.should_skip("1234", 230));
    assert!(!dedup.should_skip("9999", 150));
}

#[test]
fn decides_alarm_calls_from_phonebook_and_dedup_state() {
    let mut book = PhoneBook::new();
    book.add_number("+123456").unwrap();

    let dedup = AlarmDedupState::new();
    assert_eq!(
        decide_alarm_call(&book, &dedup, "1111", 10),
        AlarmCallDecision::PlaceCall {
            number: "+123456".try_into().unwrap(),
        }
    );
    assert_eq!(
        decide_alarm_transmission(&book, &dedup, "1111", 10),
        AlarmTransmissionDecision::Transmit
    );

    let mut dedup = AlarmDedupState::new();
    dedup.record_success("1111", 50);
    assert_eq!(
        decide_alarm_call(&book, &dedup, "1111", 100),
        AlarmCallDecision::SkipDuplicate
    );
    assert_eq!(
        decide_alarm_transmission(&book, &dedup, "1111", 100),
        AlarmTransmissionDecision::SkipDuplicate
    );

    let empty = PhoneBook::new();
    assert_eq!(
        decide_alarm_call(&empty, &dedup, "1111", 100),
        AlarmCallDecision::NoNumber
    );
    assert_eq!(
        decide_alarm_transmission(&empty, &dedup, "1111", 100),
        AlarmTransmissionDecision::NoNumber
    );
}

#[test]
fn failover_plan_orders_sims_and_numbers_for_two_sims_and_last_success() {
    let mut book = PhoneBook::new();
    book.add_number("+79211111111").unwrap();
    book.add_number("+79212222222").unwrap();
    book.add_number("+79213333333").unwrap();

    let mut last = LastSuccessRoute::new();
    let default_plan = build_failover_plan(&book, true, true, &last);
    assert_eq!(default_plan.sim_order.as_slice(), &[SimSlot::Sim1, SimSlot::Sim2]);
    let nums: Vec<&str> = default_plan.numbers.iter().map(|s| s.as_str()).collect();
    assert_eq!(nums, vec!["+79211111111", "+79212222222", "+79213333333"]);

    // After succeeding on SIM2 with the second number (normalized match), prioritize both
    last.record(SimSlot::Sim2, "89212222222");
    let preferred_plan = build_failover_plan(&book, true, true, &last);
    assert_eq!(preferred_plan.sim_order.as_slice(), &[SimSlot::Sim2, SimSlot::Sim1]);
    let nums: Vec<&str> = preferred_plan.numbers.iter().map(|s| s.as_str()).collect();
    assert_eq!(nums, vec!["+79212222222", "+79211111111", "+79213333333"]);
}

#[test]
fn failover_plan_handles_single_sim1_single_sim2_and_zero_sims() {
    let mut book = PhoneBook::new();
    book.add_number("+79211111111").unwrap();
    book.add_number("+79212222222").unwrap();

    let mut last = LastSuccessRoute::new();
    // Only SIM2 inserted even with no prior history
    let sim2_only = build_failover_plan(&book, false, true, &last);
    assert_eq!(sim2_only.sim_order.as_slice(), &[SimSlot::Sim2]);

    // Only SIM1 inserted even if prior success was SIM2
    last.record(SimSlot::Sim2, "+79219999999"); // removed from phonebook
    let sim1_only = build_failover_plan(&book, true, false, &last);
    assert_eq!(sim1_only.sim_order.as_slice(), &[SimSlot::Sim1]);
    let nums: Vec<&str> = sim1_only.numbers.iter().map(|s| s.as_str()).collect();
    assert_eq!(nums, vec!["+79211111111", "+79212222222"]);

    // No SIM inserted
    let none = build_failover_plan(&book, false, false, &last);
    assert!(none.is_empty());
}

#[test]
fn whitelist_allows_all_when_empty_and_filters_when_populated() {
    let mut book = PhoneBook::new();
    assert!(is_number_authorized(&book, "+79990000000"));

    book.add_number("+79211112233").unwrap();
    assert!(is_number_authorized(&book, "+79211112233"));
    assert!(is_number_authorized(&book, "89211112233"));
    assert!(!is_number_authorized(&book, "+79990000000"));
}

#[test]
fn usb_command_state_executes_prefixed_commands() {
    let mut state = UsbCommandState::new();

    let first = state.push_byte(b'_', true);
    assert!(first.echo);
    assert!(!first.forward_to_modem);

    state.push_byte(b'a', true);
    let newline = state.push_byte(b'\n', true);
    assert_eq!(newline.command_to_execute.as_deref(), Some("_a"));
    assert!(newline.echo);
}

#[test]
fn usb_command_state_handles_backspace_and_passthrough() {
    let mut state = UsbCommandState::new();
    state.push_byte(b'_', false);
    state.push_byte(b'a', false);
    state.push_byte(0x08, false);
    let newline = state.push_byte(b'\r', false);
    assert_eq!(newline.command_to_execute.as_deref(), Some("_"));

    let passthrough = state.push_byte(b'A', true);
    assert!(passthrough.echo);
    assert!(passthrough.forward_to_modem);
}
