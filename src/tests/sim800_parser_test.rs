use crate::gsm_time_converter::GsmTime;
use crate::sim800_parser::{
    CdsdsStatus, CregUpdate, ParsedUrc, SimSlot, classify_urc, line_indicates_call_connected,
    line_indicates_call_failed, parse_cclk_line, parse_cdsds_line, parse_clip_number,
    parse_clip_urc, parse_clts_query_line, parse_cpbr_number, parse_creg_line, parse_dtmf_char,
    parse_sms_header_number, parse_sms_header_urc,
};

#[test]
fn parses_cclk_time() {
    assert_eq!(
        parse_cclk_line(r#"+CCLK: "26/01/09,23:15:31+12""#),
        Some(GsmTime {
            year: 26,
            month: 1,
            day: 9,
            hour: 23,
            minute: 15,
            second: 31,
        })
    );
}

#[test]
fn rejects_invalid_cclk_time() {
    assert_eq!(parse_cclk_line(r#"+CCLK: "26/AA/09,23:15:31+12""#), None);
    assert_eq!(parse_cclk_line("+CCLK: missing"), None);
}

#[test]
fn parses_phone_numbers_from_modem_lines() {
    assert_eq!(
        parse_cpbr_number(r#"+CPBR: 2,"+12345",129,"A""#).as_deref(),
        Some("+12345")
    );
    assert_eq!(
        parse_sms_header_number(r#"+CMT: "+998","","""#).as_deref(),
        Some("+998")
    );
    assert_eq!(
        parse_clip_number(r#"+CLIP: "+777",145"#).as_deref(),
        Some("+777")
    );
}

#[test]
fn parses_dual_sim_clip_and_cmt_urcs() {
    assert_eq!(
        parse_clip_urc(r#"+CLIP: "+79211112233",145"#),
        Some((SimSlot::Sim1, "+79211112233".try_into().unwrap()))
    );
    assert_eq!(
        parse_clip_urc(r#"+CLIPDS: "+79214445566",145,"",,"",0"#),
        Some((SimSlot::Sim2, "+79214445566".try_into().unwrap()))
    );
    assert_eq!(
        parse_sms_header_urc(r#"+CMT: "+79211112233","","26/05/07,16:07:00+12""#),
        Some((SimSlot::Sim1, "+79211112233".try_into().unwrap()))
    );
    assert_eq!(
        parse_sms_header_urc(r#"+CMTDS: "+79214445566","","26/05/07,16:07:00+12""#),
        Some((SimSlot::Sim2, "+79214445566".try_into().unwrap()))
    );
}

#[test]
fn parses_cdsds_with_and_without_quotes_and_rejects_sms_status_report() {
    assert_eq!(
        parse_cdsds_line("+CDSDS: SIM1,1,1"),
        Some(CdsdsStatus {
            active: SimSlot::Sim1,
            sim1_present: true,
            sim2_present: true,
        })
    );
    assert_eq!(
        parse_cdsds_line(r#"+CDSDS: "SIM2",0,1"#),
        Some(CdsdsStatus {
            active: SimSlot::Sim2,
            sim1_present: false,
            sim2_present: true,
        })
    );
    assert_eq!(
        parse_cdsds_line(r#"+CDSDS: "SIM1",1,0"#),
        Some(CdsdsStatus {
            active: SimSlot::Sim1,
            sim1_present: true,
            sim2_present: false,
        })
    );
    // SMS delivery report URC on SIM2 starts with numeric <fo> and must NOT parse as CdsdsStatus
    assert_eq!(
        parse_cdsds_line(r#"+CDSDS: 6,12,"+79211234567",145,"26/05/07,16:07:00+12","26/05/07,16:07:05+12",0"#),
        None
    );
}

#[test]
fn parses_creg_and_cregds_queries_and_urcs() {
    assert_eq!(
        parse_creg_line("+CREG: 0,1"),
        Some(CregUpdate {
            sim: SimSlot::Sim1,
            stat: 1,
        })
    );
    assert_eq!(
        parse_creg_line("+CREGDS: 0,5"),
        Some(CregUpdate {
            sim: SimSlot::Sim2,
            stat: 5,
        })
    );
    assert_eq!(
        parse_creg_line(r#"+CREG: 2,1,"00C3","1234""#),
        Some(CregUpdate {
            sim: SimSlot::Sim1,
            stat: 1,
        })
    );
    assert_eq!(
        parse_creg_line("+CREGDS: 1"),
        Some(CregUpdate {
            sim: SimSlot::Sim2,
            stat: 1,
        })
    );
    assert_eq!(
        parse_creg_line(r#"+CREG: 1,"00C3","1234""#),
        Some(CregUpdate {
            sim: SimSlot::Sim1,
            stat: 1,
        })
    );
    let searching = parse_creg_line("+CREGDS: 1,2").unwrap();
    assert!(!searching.is_registered());
    assert!(searching.is_searching());
}

#[test]
fn parses_dtmf_and_clts_lines() {
    assert_eq!(parse_dtmf_char("+DTMF: #"), Some('#'));
    assert_eq!(parse_dtmf_char("+DTMFDS: *"), Some('*'));
    assert_eq!(parse_clts_query_line("+CLTS: 1"), Some(true));
    assert_eq!(parse_clts_query_line("+CLTS: 0"), Some(false));
}

#[test]
fn classifies_urcs() {
    assert_eq!(
        classify_urc(r#"+CLIP: "+777",145"#),
        Some(ParsedUrc::Clip {
            sim: SimSlot::Sim1,
            number: "+777".try_into().unwrap(),
        })
    );
    assert_eq!(
        classify_urc(r#"+CLIPDS: "+888",145"#),
        Some(ParsedUrc::Clip {
            sim: SimSlot::Sim2,
            number: "+888".try_into().unwrap(),
        })
    );
    assert_eq!(
        classify_urc(r#"+CMTDS: "+999","","""#),
        Some(ParsedUrc::SmsHeader {
            sim: SimSlot::Sim2,
            number: "+999".try_into().unwrap(),
        })
    );
    assert_eq!(classify_urc("+DTMF: *"), Some(ParsedUrc::Dtmf('*')));
}

#[test]
fn detects_call_status_lines() {
    assert!(line_indicates_call_connected("+DTMF: *", '*'));
    assert!(!line_indicates_call_connected("*", '*'));
    assert!(line_indicates_call_failed("NO CARRIER"));
    assert!(line_indicates_call_failed("BUSY"));
    assert!(!line_indicates_call_failed("OK"));
}
