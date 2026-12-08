// /src/sim800_logic.rs
use heapless::{String, Vec};

use crate::constants::{DTMF_PACKET_LENGTH, MAX_PHONE_LENGTH};
use crate::phone_book::{MAX_PHONE_COUNT, PhoneBook, numbers_match};
use crate::sim800_parser::SimSlot;

const DUPLICATE_ALARM_WINDOW_SEC: u64 = 120;

#[derive(Clone, PartialEq, Debug)]
pub enum AlarmCallDecision {
    NoNumber,
    SkipDuplicate,
    PlaceCall { number: String<MAX_PHONE_LENGTH> },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AlarmTransmissionDecision {
    NoNumber,
    SkipDuplicate,
    Transmit,
}

#[derive(Clone, PartialEq, Debug)]
pub struct AlarmDedupState {
    pub last_dtmf: String<DTMF_PACKET_LENGTH>,
    pub last_time: u64,
}

impl AlarmDedupState {
    pub fn new() -> Self {
        Self {
            last_dtmf: String::new(),
            last_time: 0,
        }
    }

    pub fn should_skip(&self, dtmf: &str, now: u64) -> bool {
        self.last_dtmf.as_str() == dtmf
            && now.saturating_sub(self.last_time) < DUPLICATE_ALARM_WINDOW_SEC
    }

    pub fn record_success(&mut self, dtmf: &str, now: u64) {
        self.last_dtmf.clear();
        let _ = self.last_dtmf.push_str(dtmf);
        self.last_time = now;
    }
}

impl Default for AlarmDedupState {
    fn default() -> Self {
        Self::new()
    }
}

/// Remembers the last working SIM slot and phone number to minimize active RF
/// time on battery-powered transmitters (Variant 1).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct LastSuccessRoute {
    pub sim: Option<SimSlot>,
    pub number: Option<String<MAX_PHONE_LENGTH>>,
}

impl LastSuccessRoute {
    pub const fn new() -> Self {
        Self {
            sim: None,
            number: None,
        }
    }

    pub fn record(&mut self, sim: SimSlot, number: &str) {
        self.sim = Some(sim);
        let mut s = String::new();
        if s.push_str(number).is_ok() {
            self.number = Some(s);
        }
    }

    pub fn preferred_sim(&self) -> SimSlot {
        self.sim.unwrap_or(SimSlot::Sim1)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FailoverPlan {
    pub sim_order: Vec<SimSlot, 2>,
    pub numbers: Vec<String<MAX_PHONE_LENGTH>, MAX_PHONE_COUNT>,
}

impl FailoverPlan {
    pub fn is_empty(&self) -> bool {
        self.sim_order.is_empty() || self.numbers.is_empty()
    }
}

pub fn build_failover_plan(
    book: &PhoneBook,
    sim1_present: bool,
    sim2_present: bool,
    last_success: &LastSuccessRoute,
) -> FailoverPlan {
    let mut sim_order = Vec::<SimSlot, 2>::new();
    let preferred = last_success.preferred_sim();
    for sim in [preferred, preferred.other()] {
        let present = match sim {
            SimSlot::Sim1 => sim1_present,
            SimSlot::Sim2 => sim2_present,
        };
        if present {
            let _ = sim_order.push(sim);
        }
    }

    let mut numbers = Vec::<String<MAX_PHONE_LENGTH>, MAX_PHONE_COUNT>::new();

    // Put the last successful number first (if it still exists in the combined PhoneBook)
    if let Some(last_num) = last_success.number.as_deref() {
        if let Some(matched) = book.iter().find(|entry| numbers_match(entry, last_num)) {
            let mut s = String::new();
            if s.push_str(matched).is_ok() {
                let _ = numbers.push(s);
            }
        }
    }

    // Append all remaining unique numbers in order
    for entry in book.iter() {
        if !numbers.iter().any(|existing| numbers_match(existing.as_str(), entry)) {
            let mut s = String::new();
            if s.push_str(entry).is_ok() {
                let _ = numbers.push(s);
            }
        }
    }

    FailoverPlan { sim_order, numbers }
}

/// Software whitelist backed by the combined PhoneBook of inserted SIMs.
/// If the phonebook is empty, all numbers are allowed to avoid lockout.
pub fn is_number_authorized(book: &PhoneBook, number: &str) -> bool {
    if book.is_empty() {
        return true;
    }
    book.contains(number)
}

pub fn first_phonebook_number(book: &PhoneBook) -> Option<String<MAX_PHONE_LENGTH>> {
    let mut out = String::<MAX_PHONE_LENGTH>::new();
    out.push_str(book.get_first()?).ok()?;
    Some(out)
}

pub fn decide_alarm_call(
    book: &PhoneBook,
    dedup: &AlarmDedupState,
    dtmf: &str,
    now: u64,
) -> AlarmCallDecision {
    let Some(number) = first_phonebook_number(book) else {
        return AlarmCallDecision::NoNumber;
    };

    if dedup.should_skip(dtmf, now) {
        AlarmCallDecision::SkipDuplicate
    } else {
        AlarmCallDecision::PlaceCall { number }
    }
}

pub fn decide_alarm_transmission(
    book: &PhoneBook,
    dedup: &AlarmDedupState,
    dtmf: &str,
    now: u64,
) -> AlarmTransmissionDecision {
    if book.is_empty() {
        return AlarmTransmissionDecision::NoNumber;
    }

    if dedup.should_skip(dtmf, now) {
        AlarmTransmissionDecision::SkipDuplicate
    } else {
        AlarmTransmissionDecision::Transmit
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct UsbCommandState {
    in_command_mode: bool,
    buf: String<64>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct UsbInputOutcome {
    pub echo: bool,
    pub forward_to_modem: bool,
    pub command_to_execute: Option<String<64>>,
}

impl UsbCommandState {
    pub fn new() -> Self {
        Self {
            in_command_mode: false,
            buf: String::new(),
        }
    }

    pub fn reset(&mut self) {
        self.in_command_mode = false;
        self.buf.clear();
    }

    pub fn push_byte(&mut self, byte: u8, modem_powered: bool) -> UsbInputOutcome {
        let c = byte as char;

        if !self.in_command_mode && c == '_' {
            self.in_command_mode = true;
            self.buf.clear();
            let _ = self.buf.push('_');
            return UsbInputOutcome {
                echo: true,
                forward_to_modem: false,
                command_to_execute: None,
            };
        }

        if self.in_command_mode {
            if c == '\r' || c == '\n' {
                let command_to_execute = if self.buf.is_empty() {
                    None
                } else {
                    Some(self.buf.clone())
                };
                self.buf.clear();
                self.in_command_mode = false;
                return UsbInputOutcome {
                    echo: true,
                    forward_to_modem: false,
                    command_to_execute,
                };
            }

            if c == '\x08' || c == '\x7f' {
                self.buf.pop();
            } else if self.buf.len() < self.buf.capacity() {
                let _ = self.buf.push(c);
            }

            return UsbInputOutcome {
                echo: true,
                forward_to_modem: false,
                command_to_execute: None,
            };
        }

        UsbInputOutcome {
            echo: true,
            forward_to_modem: modem_powered,
            command_to_execute: None,
        }
    }
}

impl Default for UsbCommandState {
    fn default() -> Self {
        Self::new()
    }
}
