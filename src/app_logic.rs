use heapless::String;
use crate::hardware::Eeprom;

use crate::alarms_handler::{AlarmStack, AlarmTracker};
use crate::constants::{
    ALARMS_ACCUMULATE_PERIOD_SECONDS,
    ALARMS_CHANNELS_AMOUNT,
    ALARMS_MESSAGE_STRING_LENGTH,
    ALIVE_PERIOD_MINUTES,
    CALLBACK_PERIOD_MINUTES,
    DTMF_PACKET_LENGTH,
    RECEIVER_ALIVE_PERIOD_DELAY_PERCENT,
    SIM800_LINE_BUFFER_SIZE,
    SMS_DIVIDER,
    SMS_PREFIX,
};
use crate::date_converter::format_gsm_time;
use crate::gsm_time_converter::GsmTime;
use crate::sim800_parser::SimSlot;
use heapless::String as HeaplessString;

#[derive(Clone, PartialEq, Debug)]
pub enum LogicCommand {
    HandleIncomingCall {
        sim: SimSlot,
        phone_number: HeaplessString<{ crate::constants::MAX_PHONE_LENGTH }>,
    },
    SendFlashCallAck {
        sim: SimSlot,
        phone_number: HeaplessString<{ crate::constants::MAX_PHONE_LENGTH }>,
    },
    SendAlarmSms {
        message: HeaplessString<SIM800_LINE_BUFFER_SIZE>,
    },
    CallAlarmWithDtmf {
        dtmf: HeaplessString<DTMF_PACKET_LENGTH>,
    },
}

#[derive(Clone, PartialEq, Debug)]
pub enum LogicEvent {
    SmsReceived {
        sim: SimSlot,
        number: HeaplessString<{ crate::constants::MAX_PHONE_LENGTH }>,
        message: HeaplessString<SIM800_LINE_BUFFER_SIZE>,
    },
    CallReceived {
        sim: SimSlot,
        number: HeaplessString<{ crate::constants::MAX_PHONE_LENGTH }>,
    },
    DtmfReceived(char),
    CallEnded,
    CallExecuted(bool),
    SmsExecuted(bool),
    TimeReceived(GsmTime),
    LocalAlarmsChanged([bool; ALARMS_CHANNELS_AMOUNT]),
}

#[derive(Clone)]
pub struct LogicState {
    pub alarm_stack: AlarmStack,
    pub alive_countdown: u32,
    pub pending_dtmf: Option<String<DTMF_PACKET_LENGTH>>,
    pub pending_sms: Option<String<SIM800_LINE_BUFFER_SIZE>>,
    pub retry_countdown: Option<u32>,
    pub pending_alive_message: bool,
}

impl LogicState {
    pub const fn new() -> Self {
        Self {
            alarm_stack: AlarmStack::new(),
            alive_countdown: 0,
            pending_dtmf: None,
            pending_sms: None,
            retry_countdown: None,
            pending_alive_message: false,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum LogicAction {
    Visualize(String<DTMF_PACKET_LENGTH>),
    SendCommand(LogicCommand),
    BlinkAlarm3,
    UpdateRtc(GsmTime),
    SetWatchdog(Option<u64>),
    UpdateLocalAlarms([bool; ALARMS_CHANNELS_AMOUNT]),
}

pub fn handle_event(
    state: &mut LogicState,
    dtmf_buffer: &mut String<DTMF_PACKET_LENGTH>,
    event: LogicEvent,
) -> heapless::Vec<LogicAction, 4> {
    let mut actions = heapless::Vec::new();

    match event {
        LogicEvent::SmsReceived { sim, number, message } => {
            if let Some(alarm_str) = extract_alarm_payload(&message) {
                // Queue Flash-Call ACK before relay visualization so the battery-powered
                // transmitter gets confirmation immediately instead of waiting ~9s.
                let _ = actions.push(LogicAction::SendCommand(LogicCommand::SendFlashCallAck {
                    sim,
                    phone_number: number,
                }));
                let _ = actions.push(LogicAction::Visualize(alarm_str));
                let _ = actions.push(LogicAction::SetWatchdog(Some(get_watchdog_timeout_secs())));
            }
        }
        LogicEvent::DtmfReceived(c) => {
            if dtmf_buffer.push(c).is_ok() && dtmf_buffer.len() == DTMF_PACKET_LENGTH {
                let mut packet = String::<DTMF_PACKET_LENGTH>::new();
                let _ = packet.push_str(dtmf_buffer.as_str());
                let _ = actions.push(LogicAction::Visualize(packet));
                let _ = actions.push(LogicAction::SetWatchdog(Some(get_watchdog_timeout_secs())));
                dtmf_buffer.clear();
            }
        }
        LogicEvent::CallEnded => {
            dtmf_buffer.clear();
        }
        LogicEvent::CallReceived { sim, number } => {
            let _ = actions.push(LogicAction::SendCommand(LogicCommand::HandleIncomingCall {
                sim,
                phone_number: number,
            }));
        }
        LogicEvent::CallExecuted(success) => {
            if success {
                state.pending_dtmf = None;
                state.retry_countdown = None;
                state.pending_alive_message = false;
                state.alive_countdown = compute_alive_period_ticks(
                    effective_alive_period_minutes(),
                    ALARMS_ACCUMULATE_PERIOD_SECONDS,
                );
                let _ = actions.push(LogicAction::BlinkAlarm3);
            } else if state.pending_dtmf.is_some() {
                state.retry_countdown = Some(CALLBACK_PERIOD_MINUTES);
            }
        }
        LogicEvent::SmsExecuted(success) => {
            if success {
                state.pending_sms = None;
                state.retry_countdown = None;
                state.pending_alive_message = false;
                state.alive_countdown = compute_alive_period_ticks(
                    effective_alive_period_minutes(),
                    ALARMS_ACCUMULATE_PERIOD_SECONDS,
                );
                let _ = actions.push(LogicAction::BlinkAlarm3);
            } else if state.pending_sms.is_some() {
                state.retry_countdown = Some(CALLBACK_PERIOD_MINUTES);
            }
        }
        LogicEvent::TimeReceived(time) => {
            let _ = actions.push(LogicAction::UpdateRtc(time));
        }
        LogicEvent::LocalAlarmsChanged(alarms) => {
            // Simply emit an action to update the LEDs
            let _ = actions.push(LogicAction::UpdateLocalAlarms(alarms));
        }
    }

    actions
}

pub fn handle_sender_tick(
    state: &mut LogicState,
    use_sms: bool,
    current_time: Option<&GsmTime>,
) -> heapless::Vec<LogicAction, 2> {
    let mut actions = heapless::Vec::new();

    if state.alive_countdown > 0 {
        state.alive_countdown -= 1;
    }
    let tick = state.alive_countdown == 0;

    if let Some(countdown) = state.retry_countdown.as_mut() {
        if *countdown > 0 {
            *countdown -= 1;
        }
    }

    let should_retry = matches!(state.retry_countdown, Some(0));
    let has_pending = state.pending_dtmf.is_some() || state.pending_sms.is_some();
    let should_send_new = !has_pending
        && !state.pending_alive_message
        && (state.alarm_stack.has_changes() || tick);

    if should_retry {
        if let Some(dtmf) = state.pending_dtmf.clone() {
            state.retry_countdown = Some(CALLBACK_PERIOD_MINUTES);
            let _ = actions.push(LogicAction::SendCommand(LogicCommand::CallAlarmWithDtmf { dtmf }));
        } else if let Some(message) = state.pending_sms.clone() {
            state.retry_countdown = Some(CALLBACK_PERIOD_MINUTES);
            let _ = actions.push(LogicAction::SendCommand(LogicCommand::SendAlarmSms { message }));
        } else {
            state.retry_countdown = None;
        }
    } else if should_send_new {
        let alive_ticks = compute_alive_period_ticks(
            effective_alive_period_minutes(),
            ALARMS_ACCUMULATE_PERIOD_SECONDS,
        );

        if use_sms {
            if let Some(time) = current_time {
                let bits = state.alarm_stack.export_bits();
                let payload: String<DTMF_PACKET_LENGTH> = bits.iter().collect();
                state.alarm_stack.acknowledge_export();
                state.alive_countdown = alive_ticks;

                let mut msg = String::<SIM800_LINE_BUFFER_SIZE>::new();
                let time_buf = format_gsm_time(time);
                use core::fmt::Write;
                let _ = write!(
                    msg,
                    "{}{}{}{}{}",
                    SMS_PREFIX,
                    SMS_DIVIDER,
                    payload,
                    SMS_DIVIDER,
                    time_buf.as_str()
                );
                state.pending_sms = Some(msg.clone());
                state.retry_countdown = None;
                state.pending_alive_message = tick;
                let _ = actions.push(LogicAction::SendCommand(LogicCommand::SendAlarmSms {
                    message: msg,
                }));
            }
        } else {
            let bits = state.alarm_stack.export_bits();
            let payload: String<DTMF_PACKET_LENGTH> = bits.iter().collect();
            state.alarm_stack.acknowledge_export();
            state.alive_countdown = alive_ticks;

            state.pending_dtmf = Some(payload.clone());
            state.retry_countdown = None;
            state.pending_alive_message = tick;
            let _ = actions.push(LogicAction::SendCommand(LogicCommand::CallAlarmWithDtmf {
                dtmf: payload,
            }));
        }
    }

    actions
}

pub fn extract_alarm_payload(message: &str) -> Option<String<DTMF_PACKET_LENGTH>> {
    // Expected format: SMS_PREFIX + SMS_DIVIDER + PAYLOAD + SMS_DIVIDER + TIME
    // Example: "PPP_0600_260507160700"
    
    let mut parts = message.split(SMS_DIVIDER);
    
    // 1. Validate Prefix
    let prefix = parts.next()?;
    if prefix != SMS_PREFIX {
        return None;
    }

    // 2. Extract and Validate Payload Length
    let alarm_str = parts.next()?;
    if alarm_str.len() != ALARMS_MESSAGE_STRING_LENGTH {
        return None;
    }

    // 3. Return successfully
    let mut out = String::<DTMF_PACKET_LENGTH>::new();
    out.push_str(alarm_str).ok()?;
    Some(out)
}

pub const fn map_logical_to_physical_index(logical_idx: usize) -> usize {
    match logical_idx {
        0 => 1, // Alarm 1 (string char 0) maps to physical output 1
        1 => 2, // Alarm 2 (string char 1) maps to physical output 2
        2 => 3, // Alarm 3 (string char 2) maps to physical output 3
        3 => 0, // Tamper (string char 3) maps to physical output 0 (Tamper)
        _ => logical_idx, // Fallback for out-of-bounds safety
    }
}

pub fn resolve_alive_period_minutes(raw_eeprom: u32) -> u32 {
    if raw_eeprom == 0 {
        ALIVE_PERIOD_MINUTES
    } else {
        raw_eeprom
    }
}

pub fn resolve_alive_period_delay_percent(raw_eeprom: u32) -> u32 {
    if raw_eeprom == 0 {
        RECEIVER_ALIVE_PERIOD_DELAY_PERCENT
    } else {
        raw_eeprom
    }
}

pub fn effective_alive_period_minutes() -> u32 {
    resolve_alive_period_minutes(Eeprom::read_alive_period())
}

pub fn effective_alive_period_delay_percent() -> u32 {
    resolve_alive_period_delay_percent(Eeprom::read_alive_period_delay())
}

pub fn compute_alive_period_ticks(alive_period_minutes: u32, frame_secs: u64) -> u32 {
    let secs = alive_period_minutes as u64 * 60;
    let ticks = secs / frame_secs.max(1);
    ticks.max(1) as u32
}

pub fn compute_watchdog_timeout_secs(alive_period_minutes: u32, delay_percent: u32) -> u64 {
    (alive_period_minutes as u64 * 60 * (100 + delay_percent as u64) + 99) / 100
}

pub fn get_watchdog_timeout_secs() -> u64 {
    compute_watchdog_timeout_secs(
        effective_alive_period_minutes(),
        effective_alive_period_delay_percent(),
    )
}
