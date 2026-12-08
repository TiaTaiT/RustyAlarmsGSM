// /src/sim800_parser.rs
use heapless::String;

use crate::constants::MAX_PHONE_LENGTH;
use crate::custom_strings::{extract_after_delimiter, extract_between_delimiters};
use crate::gsm_time_converter::GsmTime;

#[cfg_attr(not(test), derive(defmt::Format))]
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum SimSlot {
    Sim1,
    Sim2,
}

impl SimSlot {
    pub const fn as_at_param(self) -> u8 {
        match self {
            SimSlot::Sim1 => 1,
            SimSlot::Sim2 => 2,
        }
    }

    pub const fn other(self) -> Self {
        match self {
            SimSlot::Sim1 => SimSlot::Sim2,
            SimSlot::Sim2 => SimSlot::Sim1,
        }
    }
}

#[cfg_attr(not(test), derive(defmt::Format))]
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub struct CdsdsStatus {
    pub active: SimSlot,
    pub sim1_present: bool,
    pub sim2_present: bool,
}

impl CdsdsStatus {
    pub const fn is_present(&self, sim: SimSlot) -> bool {
        match sim {
            SimSlot::Sim1 => self.sim1_present,
            SimSlot::Sim2 => self.sim2_present,
        }
    }

    pub const fn present_count(&self) -> usize {
        self.sim1_present as usize + self.sim2_present as usize
    }
}

#[cfg_attr(not(test), derive(defmt::Format))]
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub struct CregUpdate {
    pub sim: SimSlot,
    pub stat: u8,
}

impl CregUpdate {
    pub const fn is_registered(&self) -> bool {
        self.stat == 1 || self.stat == 5
    }

    pub const fn is_searching(&self) -> bool {
        self.stat == 2
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum ParsedUrc {
    SmsHeader {
        sim: SimSlot,
        number: String<MAX_PHONE_LENGTH>,
    },
    Clip {
        sim: SimSlot,
        number: String<MAX_PHONE_LENGTH>,
    },
    Dtmf(char),
    Time(GsmTime),
}

pub fn parse_cdsds_line(line: &str) -> Option<CdsdsStatus> {
    let payload = extract_after_delimiter(line, "+CDSDS:")?.trim();
    let mut parts = payload.split(',');

    let active_raw = parts.next()?.trim().trim_matches('"');
    let active = match active_raw {
        "SIM1" => SimSlot::Sim1,
        "SIM2" => SimSlot::Sim2,
        // Guards against SMS status report URC `+CDSDS: <fo>,<mr>,...`
        _ => return None,
    };

    let sim1_present = match parts.next()?.trim() {
        "0" => false,
        "1" => true,
        _ => return None,
    };

    let sim2_present = match parts.next()?.trim() {
        "0" => false,
        "1" => true,
        _ => return None,
    };

    if parts.next().is_some() {
        return None;
    }

    Some(CdsdsStatus {
        active,
        sim1_present,
        sim2_present,
    })
}

pub fn parse_creg_line(line: &str) -> Option<CregUpdate> {
    let (sim, payload) = if let Some(rest) = extract_after_delimiter(line, "+CREGDS:") {
        (SimSlot::Sim2, rest.trim())
    } else if let Some(rest) = extract_after_delimiter(line, "+CREG:") {
        (SimSlot::Sim1, rest.trim())
    } else {
        return None;
    };

    let mut parts = payload.split(',');
    let first = parts.next()?.trim();
    let second = parts.next().map(|s| s.trim());

    // Query format: `<n>,<stat>[,<lac>,<ci>]` (second field is unquoted digits)
    // URC format:   `<stat>[,<lac>,<ci>]` (second field, if present, is quoted `<lac>`)
    let stat_str = match second {
        Some(s) if !s.is_empty() && !s.starts_with('"') && s.bytes().all(|b| b.is_ascii_digit()) => s,
        _ => first,
    };

    let stat = stat_str.parse::<u8>().ok()?;
    Some(CregUpdate { sim, stat })
}

pub fn parse_cclk_line(line: &str) -> Option<GsmTime> {
    let content = extract_between_delimiters(line, "\"", "\"")?;
    let bytes = content.as_bytes();
    if bytes.len() < 17 {
        return None;
    }
    if bytes[2] != b'/' || bytes[5] != b'/' || bytes[8] != b',' || bytes[11] != b':' || bytes[14] != b':' {
        return None;
    }

    let parse2 = |i: usize| -> Option<u8> {
        let d1 = bytes.get(i)?.wrapping_sub(b'0');
        let d2 = bytes.get(i + 1)?.wrapping_sub(b'0');
        if d1 > 9 || d2 > 9 {
            return None;
        }
        Some(d1 * 10 + d2)
    };

    Some(GsmTime {
        year: parse2(0)?,
        month: parse2(3)?,
        day: parse2(6)?,
        hour: parse2(9)?,
        minute: parse2(12)?,
        second: parse2(15)?,
    })
}

pub fn parse_cpbr_number(line: &str) -> Option<String<MAX_PHONE_LENGTH>> {
    if !line.contains("+CPBR:") {
        return None;
    }
    parse_quoted_number(line)
}

pub fn parse_sms_header_urc(line: &str) -> Option<(SimSlot, String<MAX_PHONE_LENGTH>)> {
    let sim = if line.contains("+CMTDS:") {
        SimSlot::Sim2
    } else if line.contains("+CMT:") {
        SimSlot::Sim1
    } else {
        return None;
    };
    Some((sim, parse_quoted_number(line)?))
}

pub fn parse_sms_header_number(line: &str) -> Option<String<MAX_PHONE_LENGTH>> {
    parse_sms_header_urc(line).map(|(_, number)| number)
}

pub fn parse_clip_urc(line: &str) -> Option<(SimSlot, String<MAX_PHONE_LENGTH>)> {
    let sim = if line.contains("+CLIPDS:") {
        SimSlot::Sim2
    } else if line.contains("+CLIP:") {
        SimSlot::Sim1
    } else {
        return None;
    };
    Some((sim, parse_quoted_number(line)?))
}

pub fn parse_clip_number(line: &str) -> Option<String<MAX_PHONE_LENGTH>> {
    parse_clip_urc(line).map(|(_, number)| number)
}

pub fn parse_dtmf_char(line: &str) -> Option<char> {
    let val = extract_after_delimiter(line, "+DTMFDS:")
        .or_else(|| extract_after_delimiter(line, "+DTMF:"))?;
    val.trim().chars().next()
}

pub fn parse_clts_query_line(line: &str) -> Option<bool> {
    if !line.contains("+CLTS:") {
        return None;
    }

    let value = extract_after_delimiter(line, ":")?.trim();
    match value.chars().next()? {
        '1' => Some(true),
        '0' => Some(false),
        _ => None,
    }
}

pub fn line_indicates_call_connected(line: &str, online_signal: char) -> bool {
    // Rely solely on DTMF parsing so random URCs like *PSUTTZ don't trigger false positives
    parse_dtmf_char(line) == Some(online_signal)
}

pub fn line_indicates_call_failed(line: &str) -> bool {
    line.contains("NO CARRIER")
        || line.contains("BUSY")
        || line.contains("NO DIALTONE")
        || line.contains("NO ANSWER")
        || line.trim() == "ERROR"
}

pub fn classify_urc(line: &str) -> Option<ParsedUrc> {
    if let Some((sim, number)) = parse_sms_header_urc(line) {
        return Some(ParsedUrc::SmsHeader { sim, number });
    }
    if let Some((sim, number)) = parse_clip_urc(line) {
        return Some(ParsedUrc::Clip { sim, number });
    }
    if let Some(c) = parse_dtmf_char(line) {
        return Some(ParsedUrc::Dtmf(c));
    }
    if let Some(time) = parse_cclk_line(line) {
        return Some(ParsedUrc::Time(time));
    }
    None
}

fn parse_quoted_number(line: &str) -> Option<String<MAX_PHONE_LENGTH>> {
    let number = extract_between_delimiters(line, "\"", "\"")?;
    let mut out = String::<MAX_PHONE_LENGTH>::new();
    out.push_str(number).ok()?;
    Some(out)
}
