use crate::alarms_handler::AlarmTracker;
use crate::app_logic::{
    LogicAction,
    LogicCommand,
    LogicEvent,
    LogicState,
    compute_alive_period_ticks,
    compute_watchdog_timeout_secs,
    extract_alarm_payload,
    get_watchdog_timeout_secs,
    handle_event,
    handle_sender_tick,
    map_logical_to_physical_index,
    resolve_alive_period_delay_percent,
    resolve_alive_period_minutes,
};
use crate::constants::{
    ALARMS_ACCUMULATE_PERIOD_SECONDS,
    ALIVE_PERIOD_MINUTES,
    CALLBACK_PERIOD_MINUTES,
    RECEIVER_ALIVE_PERIOD_DELAY_PERCENT,
};
use crate::gsm_time_converter::GsmTime;
use crate::sim800_parser::SimSlot;

#[test]
fn extracts_alarm_payload_only_for_valid_messages() {
    use crate::constants::{SMS_DIVIDER, SMS_PREFIX};
    use core::fmt::Write;

    let mut valid_msg = heapless::String::<64>::new();
    let _ = write!(valid_msg, "{}{}{}{}260507160700", SMS_PREFIX, SMS_DIVIDER, "1234", SMS_DIVIDER);
    assert_eq!(extract_alarm_payload(&valid_msg).as_deref(), Some("1234"));

    let mut invalid_len = heapless::String::<64>::new();
    let _ = write!(invalid_len, "{}{}{}{}260507160700", SMS_PREFIX, SMS_DIVIDER, "123", SMS_DIVIDER);
    assert_eq!(extract_alarm_payload(&invalid_len), None);

    let mut invalid_prefix = heapless::String::<64>::new();
    let _ = write!(invalid_prefix, "XXX{}{}{}260507160700", SMS_DIVIDER, "1234", SMS_DIVIDER);
    assert_eq!(extract_alarm_payload(&invalid_prefix), None);

    assert_eq!(extract_alarm_payload("1234"), None);
}

#[test]
fn dtmf_event_visualizes_full_packet_and_clears_buffer() {
    let mut state = LogicState::new();
    let mut buffer = heapless::String::new();

    for c in ['1', '2', '3'] {
        let actions = handle_event(&mut state, &mut buffer, LogicEvent::DtmfReceived(c));
        assert!(actions.is_empty());
    }

    let actions = handle_event(&mut state, &mut buffer, LogicEvent::DtmfReceived('4'));
    assert_eq!(buffer.len(), 0);
    assert_eq!(actions.len(), 2);
    assert!(matches!(&actions[0], LogicAction::Visualize(payload) if payload.as_str() == "1234"));
}

#[test]
fn call_received_event_requests_incoming_call_handling_with_sim_slot() {
    let mut state = LogicState::new();
    let mut buffer = heapless::String::new();
    let actions = handle_event(
        &mut state,
        &mut buffer,
        LogicEvent::CallReceived {
            sim: SimSlot::Sim2,
            number: "+998".try_into().unwrap(),
        },
    );

    assert!(matches!(
        &actions[0],
        LogicAction::SendCommand(LogicCommand::HandleIncomingCall { sim, phone_number })
            if *sim == SimSlot::Sim2 && phone_number.as_str() == "+998"
    ));
}

#[test]
fn valid_sms_received_queues_flash_call_ack_before_visualization() {
    let mut state = LogicState::new();
    let mut buffer = heapless::String::new();
    let actions = handle_event(
        &mut state,
        &mut buffer,
        LogicEvent::SmsReceived {
            sim: SimSlot::Sim2,
            number: "+79211234567".try_into().unwrap(),
            message: "PPP_0600_260507160700".try_into().unwrap(),
        },
    );

    assert_eq!(actions.len(), 3);
    assert!(matches!(
        &actions[0],
        LogicAction::SendCommand(LogicCommand::SendFlashCallAck { sim, phone_number })
            if *sim == SimSlot::Sim2 && phone_number.as_str() == "+79211234567"
    ));
    assert!(matches!(&actions[1], LogicAction::Visualize(p) if p.as_str() == "0600"));
    assert!(matches!(&actions[2], LogicAction::SetWatchdog(Some(_))));
}

#[test]
fn invalid_sms_received_emits_no_actions() {
    let mut state = LogicState::new();
    let mut buffer = heapless::String::new();
    let actions = handle_event(
        &mut state,
        &mut buffer,
        LogicEvent::SmsReceived {
            sim: SimSlot::Sim1,
            number: "+79211234567".try_into().unwrap(),
            message: "SPAM MESSAGE".try_into().unwrap(),
        },
    );
    assert!(actions.is_empty());
}

#[test]
fn successful_call_execution_clears_pending_state() {
    let mut state = LogicState::new();
    state.pending_dtmf = Some("1234".try_into().unwrap());
    state.pending_alive_message = true;
    state.retry_countdown = Some(1);
    state.logic_alarm_push();

    let mut buffer = heapless::String::new();
    let actions = handle_event(&mut state, &mut buffer, LogicEvent::CallExecuted(true));

    assert!(state.pending_dtmf.is_none());
    assert!(state.retry_countdown.is_none());
    assert!(!state.pending_alive_message);
    assert!(actions.iter().any(|action| matches!(action, LogicAction::BlinkAlarm3)));
}

#[test]
fn failed_sms_execution_schedules_retry_after_timeout_and_clears_on_success() {
    let mut state = LogicState::new();
    let mut buffer = heapless::String::new();
    state.logic_alarm_push_variant();
    let time = GsmTime {
        year: 26,
        month: 5,
        day: 7,
        hour: 16,
        minute: 7,
        second: 0,
    };

    // Initial send
    let actions = handle_sender_tick(&mut state, true, Some(&time));
    assert_eq!(actions.len(), 1);
    let sent_msg = match &actions[0] {
        LogicAction::SendCommand(LogicCommand::SendAlarmSms { message }) => message.clone(),
        _ => panic!("expected SendAlarmSms"),
    };
    assert_eq!(state.pending_sms.as_ref(), Some(&sent_msg));

    // All SIMs & numbers failed -> schedules retry timeout
    let _ = handle_event(&mut state, &mut buffer, LogicEvent::SmsExecuted(false));
    assert_eq!(state.retry_countdown, Some(CALLBACK_PERIOD_MINUTES));

    // Ticks before countdown expires should not retry yet
    for _ in 0..(CALLBACK_PERIOD_MINUTES - 1) {
        let tick_actions = handle_sender_tick(&mut state, true, Some(&time));
        assert!(tick_actions.is_empty());
    }

    // Tick when countdown hits 0 retries the exact same pending SMS
    let retry_actions = handle_sender_tick(&mut state, true, Some(&time));
    assert_eq!(retry_actions.len(), 1);
    assert!(matches!(
        &retry_actions[0],
        LogicAction::SendCommand(LogicCommand::SendAlarmSms { message }) if message == &sent_msg
    ));

    // Success clears pending_sms and retry_countdown
    let ok_actions = handle_event(&mut state, &mut buffer, LogicEvent::SmsExecuted(true));
    assert!(state.pending_sms.is_none());
    assert!(state.retry_countdown.is_none());
    assert!(ok_actions.iter().any(|a| matches!(a, LogicAction::BlinkAlarm3)));
}

#[test]
fn sender_tick_builds_alarm_sms_when_enabled() {
    let mut state = LogicState::new();
    state.logic_alarm_push();
    state.logic_alarm_push_variant();
    let time = GsmTime {
        year: 24,
        month: 12,
        day: 31,
        hour: 23,
        minute: 59,
        second: 58,
    };

    let actions = handle_sender_tick(&mut state, true, Some(&time));
    assert!(matches!(
        &actions[0],
        LogicAction::SendCommand(LogicCommand::SendAlarmSms { message }) if message.contains("PPP_")
    ));
}

#[test]
fn sender_tick_retries_pending_dtmf_call() {
    let mut state = LogicState::new();
    state.pending_dtmf = Some("9876".try_into().unwrap());
    state.retry_countdown = Some(0);

    let actions = handle_sender_tick(&mut state, false, None);
    assert_eq!(state.retry_countdown, Some(CALLBACK_PERIOD_MINUTES));
    assert!(matches!(
        &actions[0],
        LogicAction::SendCommand(LogicCommand::CallAlarmWithDtmf { dtmf }) if dtmf.as_str() == "9876"
    ));
}

#[test]
fn local_alarms_changed_event_produces_update_action() {
    let mut state = LogicState::new();
    let mut buffer = heapless::String::new();

    let test_alarms = [true, false, true, true];
    let actions = handle_event(
        &mut state,
        &mut buffer,
        LogicEvent::LocalAlarmsChanged(test_alarms),
    );

    assert_eq!(actions.len(), 1);
    assert!(matches!(
        &actions[0],
        LogicAction::UpdateLocalAlarms(alarms) if alarms == &test_alarms
    ));
}

#[test]
fn visualization_indices_map_to_correct_hardware_outputs() {
    assert_eq!(map_logical_to_physical_index(0), 1);
    assert_eq!(map_logical_to_physical_index(1), 2);
    assert_eq!(map_logical_to_physical_index(2), 3);
    assert_eq!(map_logical_to_physical_index(3), 0);
    assert_eq!(map_logical_to_physical_index(4), 4);
    assert_eq!(map_logical_to_physical_index(99), 99);
}

#[test]
fn sender_tick_sms_mode_acknowledges_alarm_stack_to_prevent_infinite_retry() {
    let mut state = LogicState::new();
    state.logic_alarm_push_variant();
    assert!(state.alarm_stack.has_changes());

    let time = GsmTime {
        year: 26,
        month: 5,
        day: 7,
        hour: 15,
        minute: 30,
        second: 51,
    };

    let actions = handle_sender_tick(&mut state, true, Some(&time));
    assert_eq!(actions.len(), 1);
    assert!(matches!(
        &actions[0],
        LogicAction::SendCommand(LogicCommand::SendAlarmSms { .. })
    ));

    assert!(!state.alarm_stack.has_changes());

    let next_actions = handle_sender_tick(&mut state, true, Some(&time));
    assert!(next_actions.is_empty());
}

#[test]
fn sender_stays_silent_when_alarms_unchanged_and_sends_watchdog_every_alive_period() {
    let mut state = LogicState::new();
    let mut buffer = heapless::String::new();
    let static_alarms = [false, false, true, false]; // Encodes as "0070"
    for _ in 0..3 {
        state.alarm_stack.push(&static_alarms);
    }

    let time = GsmTime {
        year: 26,
        month: 12,
        day: 8,
        hour: 20,
        minute: 0,
        second: 0,
    };

    // Tick 1 (startup): sends initial state
    let first = handle_sender_tick(&mut state, true, Some(&time));
    assert_eq!(first.len(), 1);
    assert!(matches!(
        &first[0],
        LogicAction::SendCommand(LogicCommand::SendAlarmSms { message }) if message.contains("_0070_")
    ));
    let _ = handle_event(&mut state, &mut buffer, LogicEvent::SmsExecuted(true));

    let expected_ticks = compute_alive_period_ticks(ALIVE_PERIOD_MINUTES, ALARMS_ACCUMULATE_PERIOD_SECONDS);
    assert_eq!(expected_ticks, 90);

    // Next 89 frames with unchanged alarms: must send NOTHING
    for tick_idx in 1..expected_ticks {
        state.alarm_stack.push(&static_alarms);
        let actions = handle_sender_tick(&mut state, true, Some(&time));
        assert!(
            actions.is_empty(),
            "Unexpected transmission on quiet tick {} (expected silence until tick {})",
            tick_idx,
            expected_ticks
        );
    }

    // Tick 90 (exact ALIVE_PERIOD_MINUTES after last transmission): sends Watchdog
    state.alarm_stack.push(&static_alarms);
    let watchdog = handle_sender_tick(&mut state, true, Some(&time));
    assert_eq!(watchdog.len(), 1);
    assert!(matches!(
        &watchdog[0],
        LogicAction::SendCommand(LogicCommand::SendAlarmSms { message }) if message.contains("_0070_")
    ));
}

#[test]
fn alarm_change_resets_watchdog_interval_from_last_transmission() {
    let mut state = LogicState::new();
    let mut buffer = heapless::String::new();
    let quiet = [false, false, true, false];
    let triggered = [true, false, true, false];
    for _ in 0..3 {
        state.alarm_stack.push(&quiet);
    }

    let time = GsmTime {
        year: 26,
        month: 12,
        day: 8,
        hour: 20,
        minute: 0,
        second: 0,
    };

    // Initial startup message
    let _ = handle_sender_tick(&mut state, true, Some(&time));
    let _ = handle_event(&mut state, &mut buffer, LogicEvent::SmsExecuted(true));

    // 40 quiet ticks
    for _ in 0..40 {
        state.alarm_stack.push(&quiet);
        assert!(handle_sender_tick(&mut state, true, Some(&time)).is_empty());
    }

    // Alarm triggers on tick 41 -> must send immediately and reset alive timer to full 90 ticks
    state.alarm_stack.push(&triggered);
    let alarm_actions = handle_sender_tick(&mut state, true, Some(&time));
    assert_eq!(alarm_actions.len(), 1);
    let _ = handle_event(&mut state, &mut buffer, LogicEvent::SmsExecuted(true));

    // Next 89 quiet ticks after alarm must remain silent
    for _ in 1..90 {
        state.alarm_stack.push(&triggered);
        assert!(handle_sender_tick(&mut state, true, Some(&time)).is_empty());
    }

    // 90th tick after alarm sends Watchdog
    state.alarm_stack.push(&triggered);
    let watchdog = handle_sender_tick(&mut state, true, Some(&time));
    assert_eq!(watchdog.len(), 1);
}

#[test]
fn receiver_watchdog_timeout_uses_alive_period_plus_delay_percent_with_empty_eeprom_fallback() {
    assert_eq!(resolve_alive_period_minutes(0), ALIVE_PERIOD_MINUTES);
    assert_eq!(resolve_alive_period_minutes(30), 30);
    assert_eq!(
        resolve_alive_period_delay_percent(0),
        RECEIVER_ALIVE_PERIOD_DELAY_PERCENT
    );
    assert_eq!(resolve_alive_period_delay_percent(15), 15);

    // Default EEPROM (0, 0) -> 90 min + 20% = 108 min = 6480 sec
    assert_eq!(get_watchdog_timeout_secs(), 6480);
    assert_eq!(compute_watchdog_timeout_secs(10, 20), 720);

    // Incoming valid SMS sets receiver watchdog to 6480 sec
    let mut state = LogicState::new();
    let mut buffer = heapless::String::new();
    let actions = handle_event(
        &mut state,
        &mut buffer,
        LogicEvent::SmsReceived {
            sim: SimSlot::Sim1,
            number: "+79211234567".try_into().unwrap(),
            message: "PPP_0070_261208200144".try_into().unwrap(),
        },
    );
    assert!(actions.contains(&LogicAction::SetWatchdog(Some(6480))));
}

trait LogicStateTestExt {
    fn logic_alarm_push(&mut self);
    fn logic_alarm_push_variant(&mut self);
}

impl LogicStateTestExt for LogicState {
    fn logic_alarm_push(&mut self) {
        self.alarm_stack.push(&[false, false, false, false]);
    }

    fn logic_alarm_push_variant(&mut self) {
        self.alarm_stack.push(&[true, false, false, false]);
    }
}
