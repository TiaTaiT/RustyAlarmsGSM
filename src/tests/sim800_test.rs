use crate::hardware::{
    ModemControl, ModemControlInterface, ModemRx, ModemRxInterface, ModemTx, ModemTxInterface,
    PowerState,
};
use crate::sim800::{Sim800Driver, SimError, SimEvent, TestEventSink};
use crate::sim800_parser::SimSlot;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

struct NoopWaker;

impl Wake for NoopWaker {
    fn wake(self: Arc<Self>) {}
}

fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(NoopWaker));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);

    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn make_driver() -> (Sim800Driver<ModemTx, ModemRx, ModemControl>, ModemTx, ModemRx) {
    let tx = ModemTx::new();
    let rx = ModemRx::new();
    let driver = Sim800Driver::new(tx.clone(), rx.clone(), ModemControl::default());
    (driver, tx, rx)
}

// --- Reactive SIM800C-DS Mock Modem for End-to-End Driver Tests ---

#[derive(Clone, Debug)]
enum CallOutcome {
    Success,
    Busy,
    NoCarrier,
    NoAnswer,
}

#[derive(Clone, Debug)]
enum SmsOutcome {
    Error,
    OkNoAck,
    OkWithFlashCallAck { ack_sim: SimSlot, ack_caller: String },
}

struct FakeModemState {
    rx_queue: VecDeque<u8>,
    tx_line_buf: String,
    tx_log: Vec<String>,
    awaiting_sms_body: bool,
    pending_sms_target: Option<String>,
    active_sim: SimSlot,
    sim1_present: bool,
    sim2_present: bool,
    sim1_creg_stat: u8,
    sim2_creg_stat: u8,
    sim1_phonebook: Vec<String>,
    sim2_phonebook: Vec<String>,
    clts_enabled: bool,
    inject_stale_ok_after_ate0: bool,
    configured_cmds: Vec<(SimSlot, String)>,
    dial_attempts: Vec<(SimSlot, String)>,
    sms_attempts: Vec<(SimSlot, String)>,
    cpbr_commands: Vec<(SimSlot, String)>,
    call_outcomes: VecDeque<CallOutcome>,
    sms_outcomes: VecDeque<SmsOutcome>,
    incoming_dtmf_on_ata: Option<String>,
    ata_sim: Option<SimSlot>,
    chup_count: usize,
    flash_call_ack_returns_busy: bool,
}

impl Default for FakeModemState {
    fn default() -> Self {
        Self {
            rx_queue: VecDeque::new(),
            tx_line_buf: String::new(),
            tx_log: Vec::new(),
            awaiting_sms_body: false,
            pending_sms_target: None,
            active_sim: SimSlot::Sim1,
            sim1_present: true,
            sim2_present: true,
            sim1_creg_stat: 1,
            sim2_creg_stat: 1,
            sim1_phonebook: Vec::new(),
            sim2_phonebook: Vec::new(),
            clts_enabled: true,
            inject_stale_ok_after_ate0: false,
            configured_cmds: Vec::new(),
            dial_attempts: Vec::new(),
            sms_attempts: Vec::new(),
            cpbr_commands: Vec::new(),
            call_outcomes: VecDeque::new(),
            sms_outcomes: VecDeque::new(),
            incoming_dtmf_on_ata: None,
            ata_sim: None,
            chup_count: 0,
            flash_call_ack_returns_busy: false,
        }
    }
}

impl FakeModemState {
    fn push_rx(&mut self, s: &str) {
        self.rx_queue.extend(s.as_bytes());
    }

    fn handle_command(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return;
        }
        self.tx_log.push(cmd.to_string());

        if cmd == "AT" {
            self.push_rx("OK\r\n");
        } else if cmd == "ATE0" {
            self.push_rx("OK\r\n");
            if self.inject_stale_ok_after_ate0 {
                self.inject_stale_ok_after_ate0 = false;
                self.push_rx("OK\r\n");
            }
        } else if cmd == "AT+CMEE=1" {
            self.push_rx("OK\r\n");
        } else if cmd == "AT+CDSDS?" {
            let active = match self.active_sim {
                SimSlot::Sim1 => "SIM1",
                SimSlot::Sim2 => "SIM2",
            };
            let s1 = self.sim1_present as u8;
            let s2 = self.sim2_present as u8;
            self.push_rx(&format!("+CDSDS: {},{},{}\r\nOK\r\n", active, s1, s2));
        } else if cmd == "AT+CDSDS=1" {
            self.active_sim = SimSlot::Sim1;
            self.push_rx("OK\r\n");
        } else if cmd == "AT+CDSDS=2" {
            self.active_sim = SimSlot::Sim2;
            self.push_rx("OK\r\n");
        } else if cmd == "AT+CREGDS?" {
            let s1 = if self.sim1_present { self.sim1_creg_stat } else { 0 };
            let s2 = if self.sim2_present { self.sim2_creg_stat } else { 0 };
            self.push_rx(&format!(
                "+CREG: 0,{}\r\n+CREGDS: 0,{}\r\nOK\r\n",
                s1, s2
            ));
        } else if cmd == "AT+CLTS?" {
            self.push_rx(&format!("+CLTS: {}\r\nOK\r\n", self.clts_enabled as u8));
        } else if cmd == "AT+CLTS=1" {
            self.clts_enabled = true;
            self.push_rx("OK\r\n");
        } else if cmd == "AT&W" || cmd == "AT+CFUN=1,1" {
            self.push_rx("OK\r\n");
        } else if cmd.starts_with("AT+CPBR=") {
            self.cpbr_commands.push((self.active_sim, cmd.to_string()));
            let entries = match self.active_sim {
                SimSlot::Sim1 => self.sim1_phonebook.clone(),
                SimSlot::Sim2 => self.sim2_phonebook.clone(),
            };
            let mut out = String::new();
            for (idx, num) in entries.iter().enumerate() {
                out.push_str(&format!(
                    "+CPBR: {},\"{}\",145,\"N{}\"\r\n",
                    idx + 1,
                    num,
                    idx + 1
                ));
            }
            out.push_str("OK\r\n");
            self.push_rx(&out);
        } else if cmd == "AT+CHUP" {
            self.chup_count += 1;
            self.push_rx("OK\r\n");
        } else if cmd == "ATA" {
            self.ata_sim = Some(self.active_sim);
            self.push_rx("OK\r\n");
        } else if cmd.starts_with("AT+VTS=") {
            self.push_rx("OK\r\n");
            if cmd == "AT+VTS=\"*\"" {
                if let Some(digits) = self.incoming_dtmf_on_ata.take() {
                    for ch in digits.chars() {
                        self.push_rx(&format!("+DTMF: {}\r\n", ch));
                    }
                }
            } else if cmd != "AT+VTS=\"#\"" {
                // Transmitter sent DTMF payload; respond with confirmation '#'
                self.push_rx("+DTMF: #\r\n");
            }
        } else if let Some(rest) = cmd.strip_prefix("ATD") {
            let number = rest.trim_end_matches(';').to_string();
            self.dial_attempts.push((self.active_sim, number));
            if self.flash_call_ack_returns_busy {
                self.push_rx("OK\r\nBUSY\r\n");
            } else {
                let outcome = self.call_outcomes.pop_front().unwrap_or(CallOutcome::Busy);
                match outcome {
                    CallOutcome::Success => self.push_rx("OK\r\n+DTMF: *\r\n"),
                    CallOutcome::Busy => self.push_rx("OK\r\nBUSY\r\n"),
                    CallOutcome::NoCarrier => self.push_rx("OK\r\nNO CARRIER\r\n"),
                    CallOutcome::NoAnswer => self.push_rx("OK\r\nNO ANSWER\r\n"),
                }
            }
        } else if let Some(rest) = cmd.strip_prefix("AT+CMGS=") {
            let number = rest.trim_matches('"').to_string();
            self.sms_attempts.push((self.active_sim, number.clone()));
            self.pending_sms_target = Some(number);
            self.awaiting_sms_body = true;
            self.push_rx("> ");
        } else {
            // SIM configuration commands (AT+CLIP=1, AT+CMGF=1, AT+CSMP=17,0,0,0, etc.)
            self.configured_cmds.push((self.active_sim, cmd.to_string()));
            self.push_rx("OK\r\n");
        }
    }

    fn handle_sms_body_submit(&mut self) {
        self.awaiting_sms_body = false;
        let _target = self.pending_sms_target.take();
        let outcome = self.sms_outcomes.pop_front().unwrap_or(SmsOutcome::Error);
        match outcome {
            SmsOutcome::Error => {
                self.push_rx("+CMS ERROR: 500\r\n");
            }
            SmsOutcome::OkNoAck => {
                self.push_rx("+CMGS: 1\r\nOK\r\n");
                // No +CLIP follows -> wait_for_flash_call_ack hits empty RX (error/timeout)
            }
            SmsOutcome::OkWithFlashCallAck {
                ack_sim,
                ack_caller,
            } => {
                let urc = match ack_sim {
                    SimSlot::Sim1 => format!("RING\r\n+CLIP: \"{}\",145\r\n", ack_caller),
                    SimSlot::Sim2 => format!("RINGDS\r\n+CLIPDS: \"{}\",145\r\n", ack_caller),
                };
                self.push_rx(&format!("+CMGS: 2\r\nOK\r\n{}", urc));
            }
        }
    }
}

#[derive(Clone, Default)]
struct FakeModem {
    state: Arc<Mutex<FakeModemState>>,
}

impl FakeModem {
    fn new(state: FakeModemState) -> Self {
        Self {
            state: Arc::new(Mutex::new(state)),
        }
    }

    fn driver(&self) -> Sim800Driver<FakeModem, FakeModem, FakeModem> {
        Sim800Driver::new(self.clone(), self.clone(), self.clone())
    }
}

impl ModemTxInterface for FakeModem {
    async fn write(&mut self, buf: &[u8]) -> Result<(), ()> {
        let mut st = self.state.lock().unwrap();
        for &b in buf {
            if st.awaiting_sms_body {
                if b == 0x1A {
                    st.handle_sms_body_submit();
                }
                continue;
            }
            if b == b'\n' {
                let cmd = std::mem::take(&mut st.tx_line_buf);
                st.handle_command(&cmd);
            } else if b != b'\r' {
                st.tx_line_buf.push(b as char);
            }
        }
        Ok(())
    }
}

impl ModemRxInterface for FakeModem {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        let mut st = self.state.lock().unwrap();
        if st.rx_queue.is_empty() {
            return Err(());
        }
        let count = buf.len().min(st.rx_queue.len());
        for i in 0..count {
            buf[i] = st.rx_queue.pop_front().unwrap();
        }
        Ok(count)
    }

    async fn read_until_idle(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        self.read(buf).await
    }
}

impl ModemControlInterface for FakeModem {
    fn set_power_key(&mut self, _state: PowerState) {}
    fn set_dc_power(&mut self, _state: PowerState) {}
}

// --- Original Low-Level Driver Tests ---

#[test]
fn send_cmd_wait_ok_returns_ok_on_ok() {
    let (mut driver, tx, rx) = make_driver();
    rx.push_idle_read(b"OK\r\n");

    let result = block_on(driver.test_send_cmd_wait_ok("AT", 50));

    assert_eq!(result, Ok(()));
    assert_eq!(tx.writes(), vec![b"AT".to_vec(), b"\r\n".to_vec()]);
}

#[test]
fn send_cmd_wait_ok_returns_at_error_on_error() {
    let (mut driver, _tx, rx) = make_driver();
    rx.push_idle_read(b"ERROR\r\n");

    let result = block_on(driver.test_send_cmd_wait_ok("AT", 50));

    assert_eq!(result, Err(SimError::AtError));
}

#[test]
fn send_cmd_wait_ok_collects_phonebook_entries() {
    let (mut driver, _tx, rx) = make_driver();
    rx.push_idle_read(b"+CPBR: 1,\"+123456\",129,\"A\"\r\nOK\r\n");

    let result = block_on(driver.test_send_cmd_wait_ok("AT+CPBR=1", 50));

    assert_eq!(result, Ok(()));
    assert_eq!(driver.test_phonebook_first().as_deref(), Some("+123456"));
}

#[test]
fn read_line_handles_chunked_crlf_data() {
    let (mut driver, _tx, rx) = make_driver();
    rx.push_idle_read(b"HEL");
    rx.push_idle_read(b"LO\r\n");

    let line = block_on(driver.test_read_line()).unwrap();

    assert_eq!(line.as_str(), "HELLO");
}

#[test]
fn read_line_processes_sms_urc_and_emits_event() {
    let (mut driver, _tx, rx) = make_driver();
    let events = TestEventSink::new();
    driver.test_set_event_channel(events.clone());
    rx.push_idle_read(b"+CMT: \"+998\",\"\",\"\"\r\nhello\r\n");

    let line = block_on(driver.test_read_line_and_process_urcs()).unwrap();
    let event = events.try_receive().unwrap();

    assert_eq!(line.as_str(), "+CMT: \"+998\",\"\",\"\"");
    match event {
        SimEvent::SmsReceived {
            sim,
            number,
            message,
        } => {
            assert_eq!(sim, SimSlot::Sim1);
            assert_eq!(number.as_str(), "+998");
            assert_eq!(message.as_str(), "hello");
        }
        _ => panic!("unexpected event"),
    }
}

#[test]
fn read_line_processes_dtmf_urc_and_emits_event() {
    let (mut driver, _tx, rx) = make_driver();
    let events = TestEventSink::new();
    driver.test_set_event_channel(events.clone());
    rx.push_idle_read(b"+DTMF: #\r\n");

    let line = block_on(driver.test_read_line_and_process_urcs()).unwrap();
    let event = events.try_receive().unwrap();

    assert_eq!(line.as_str(), "+DTMF: #");
    match event {
        SimEvent::DtmfReceived('#') => {}
        _ => panic!("unexpected event"),
    }
}

// --- Dual-SIM (SIM800C-DS) End-to-End Driver Tests ---

#[test]
fn power_on_collects_unique_numbers_from_both_sims_and_drains_stale_ok() {
    let modem = FakeModem::new(FakeModemState {
        sim1_present: true,
        sim2_present: true,
        sim1_phonebook: vec!["+79211111111".into(), "+79212222222".into()],
        sim2_phonebook: vec!["89212222222".into(), "+79213333333".into()],
        inject_stale_ok_after_ate0: true,
        ..Default::default()
    });
    let mut driver = modem.driver();

    block_on(driver.power_on());

    assert_eq!(driver.test_sim_presence(), (true, true));
    assert_eq!(
        driver.test_phonebook_numbers(),
        vec!["+79211111111", "+79212222222", "+79213333333"]
    );

    let st = modem.state.lock().unwrap();
    // Both SIM1 and SIM2 must receive SIM-dependent configuration (including short 5-min CSMP)
    assert!(st
        .configured_cmds
        .contains(&(SimSlot::Sim1, "AT+CSMP=17,0,0,0".to_string())));
    assert!(st
        .configured_cmds
        .contains(&(SimSlot::Sim2, "AT+CSMP=17,0,0,0".to_string())));
    assert!(st
        .configured_cmds
        .contains(&(SimSlot::Sim2, "AT+CLIP=1".to_string())));
}

#[test]
fn power_on_works_with_only_sim2_inserted() {
    let modem = FakeModem::new(FakeModemState {
        active_sim: SimSlot::Sim1, // Modem boots defaulting to empty SIM1
        sim1_present: false,
        sim2_present: true,
        sim1_creg_stat: 0,
        sim2_creg_stat: 1,
        sim2_phonebook: vec!["+79215556677".into()],
        ..Default::default()
    });
    let mut driver = modem.driver();

    block_on(driver.power_on());

    assert_eq!(driver.test_sim_presence(), (false, true));
    assert_eq!(driver.test_active_sim(), SimSlot::Sim2);
    assert_eq!(driver.test_phonebook_numbers(), vec!["+79215556677"]);

    let st = modem.state.lock().unwrap();
    // Must not attempt to configure empty SIM1
    assert!(!st.configured_cmds.iter().any(|(sim, _)| *sim == SimSlot::Sim1));
    assert!(st.configured_cmds.iter().any(|(sim, _)| *sim == SimSlot::Sim2));
}

#[test]
fn power_on_works_with_only_sim1_inserted() {
    let modem = FakeModem::new(FakeModemState {
        active_sim: SimSlot::Sim1,
        sim1_present: true,
        sim2_present: false,
        sim1_phonebook: vec!["+79210001122".into()],
        ..Default::default()
    });
    let mut driver = modem.driver();

    block_on(driver.power_on());

    assert_eq!(driver.test_sim_presence(), (true, false));
    assert_eq!(driver.test_active_sim(), SimSlot::Sim1);
    assert_eq!(driver.test_phonebook_numbers(), vec!["+79210001122"]);

    let st = modem.state.lock().unwrap();
    assert!(!st.tx_log.iter().any(|c| c == "AT+CDSDS=2"));
}

#[test]
fn dtmf_failover_switches_numbers_then_sims_and_remembers_last_success() {
    let modem = FakeModem::new(FakeModemState {
        sim1_present: true,
        sim2_present: true,
        sim1_phonebook: vec!["+79211111111".into()],
        sim2_phonebook: vec!["+79212222222".into()],
        call_outcomes: VecDeque::from([
            CallOutcome::Busy,      // SIM1, num1
            CallOutcome::NoCarrier, // SIM1, num2
            CallOutcome::NoAnswer,  // SIM2, num1
            CallOutcome::Success,   // SIM2, num2 -> succeeds!
            CallOutcome::Success,   // Next alarm starts straight with (SIM2, num2)!
        ]),
        ..Default::default()
    });
    let mut driver = modem.driver();
    let events = TestEventSink::new();
    driver.test_set_event_channel(events.clone());

    // Note: driver starts powered OFF; call_alarm_dtmf_with_failover must power on first!
    assert!(block_on(driver.call_alarm_dtmf_with_failover("1001", 10)));
    assert_eq!(events.try_receive(), Some(SimEvent::CallExecuted(true)));
    assert_eq!(driver.test_last_success().sim, Some(SimSlot::Sim2));
    assert_eq!(
        driver.test_last_success().number.as_deref(),
        Some("+79212222222")
    );

    {
        let st = modem.state.lock().unwrap();
        assert_eq!(
            st.dial_attempts,
            vec![
                (SimSlot::Sim1, "+79211111111".into()),
                (SimSlot::Sim1, "+79212222222".into()),
                (SimSlot::Sim2, "+79211111111".into()),
                (SimSlot::Sim2, "+79212222222".into()),
            ]
        );
    }

    // Next alarm with different payload should immediately try (Sim2, "+79212222222") first
    assert!(block_on(driver.call_alarm_dtmf_with_failover("2002", 20)));
    assert_eq!(events.try_receive(), Some(SimEvent::CallExecuted(true)));

    let st = modem.state.lock().unwrap();
    assert_eq!(
        st.dial_attempts.last(),
        Some(&(SimSlot::Sim2, "+79212222222".into()))
    );
    assert_eq!(st.dial_attempts.len(), 5);
}

#[test]
fn dtmf_failover_skips_unregistered_sim1_and_uses_sim2() {
    let modem = FakeModem::new(FakeModemState {
        sim1_present: true,
        sim2_present: true,
        sim1_creg_stat: 3, // Registration denied
        sim2_creg_stat: 1, // Registered
        sim1_phonebook: vec!["+79211111111".into()],
        sim2_phonebook: vec!["+79212222222".into()],
        call_outcomes: VecDeque::from([CallOutcome::Success]),
        ..Default::default()
    });
    let mut driver = modem.driver();
    let events = TestEventSink::new();
    driver.test_set_event_channel(events.clone());

    assert!(block_on(driver.call_alarm_dtmf_with_failover("0100", 10)));
    assert_eq!(events.try_receive(), Some(SimEvent::CallExecuted(true)));

    let st = modem.state.lock().unwrap();
    assert_eq!(
        st.dial_attempts,
        vec![(SimSlot::Sim2, "+79211111111".into())]
    );
}

#[test]
fn dtmf_failover_reports_failure_when_all_routes_fail() {
    let modem = FakeModem::new(FakeModemState {
        sim1_present: true,
        sim2_present: true,
        sim1_phonebook: vec!["+79211111111".into()],
        sim2_phonebook: vec!["+79212222222".into()],
        call_outcomes: VecDeque::from([
            CallOutcome::Busy,
            CallOutcome::Busy,
            CallOutcome::Busy,
            CallOutcome::Busy,
        ]),
        ..Default::default()
    });
    let mut driver = modem.driver();
    let events = TestEventSink::new();
    driver.test_set_event_channel(events.clone());

    assert!(!block_on(driver.call_alarm_dtmf_with_failover("0100", 10)));
    assert_eq!(events.try_receive(), Some(SimEvent::CallExecuted(false)));
}

#[test]
fn sms_failover_with_flash_call_ack_switches_to_sim2_and_hangs_up_ack_call() {
    let modem = FakeModem::new(FakeModemState {
        sim1_present: true,
        sim2_present: true,
        sim1_phonebook: vec!["+79211111111".into()],
        sim2_phonebook: vec!["+79212222222".into()],
        sms_outcomes: VecDeque::from([
            SmsOutcome::OkNoAck, // SIM1 -> num1: SMSC OK, but no Flash-Call ACK
            SmsOutcome::Error,   // SIM1 -> num2: SMSC error
            SmsOutcome::OkWithFlashCallAck {
                ack_sim: SimSlot::Sim2,
                ack_caller: "89211111111".into(), // Normalized match for +79211111111
            },
        ]),
        ..Default::default()
    });
    let mut driver = modem.driver();
    let events = TestEventSink::new();
    driver.test_set_event_channel(events.clone());

    assert!(block_on(
        driver.send_alarm_sms_with_failover("PPP_0600_260507160700")
    ));
    assert_eq!(events.try_receive(), Some(SimEvent::SmsExecuted(true)));
    assert_eq!(driver.test_last_success().sim, Some(SimSlot::Sim2));
    assert_eq!(
        driver.test_last_success().number.as_deref(),
        Some("+79211111111")
    );

    let st = modem.state.lock().unwrap();
    assert_eq!(
        st.sms_attempts,
        vec![
            (SimSlot::Sim1, "+79211111111".into()),
            (SimSlot::Sim1, "+79212222222".into()),
            (SimSlot::Sim2, "+79211111111".into()),
        ]
    );
    assert!(st.chup_count >= 1, "Transmitter must hang up Flash-Call ACK immediately");
}

#[test]
fn receiver_incoming_call_on_sim2_selects_sim2_before_ata() {
    let modem = FakeModem::new(FakeModemState {
        active_sim: SimSlot::Sim1,
        sim1_present: true,
        sim2_present: true,
        sim1_phonebook: vec!["+79211111111".into()],
        incoming_dtmf_on_ata: Some("0600".into()),
        ..Default::default()
    });
    let mut driver = modem.driver();
    let events = TestEventSink::new();
    driver.test_set_event_channel(events.clone());

    block_on(driver.power_on());
    assert_eq!(driver.test_active_sim(), SimSlot::Sim1);

    block_on(driver.handle_incoming_call_flow(SimSlot::Sim2));

    let st = modem.state.lock().unwrap();
    assert_eq!(st.ata_sim, Some(SimSlot::Sim2));
    assert!(st.chup_count >= 1);

    // DTMF digits + CallEnded emitted
    let mut received_dtmf = String::new();
    let mut ended = false;
    while let Some(ev) = events.try_receive() {
        match ev {
            SimEvent::DtmfReceived(c) => received_dtmf.push(c),
            SimEvent::CallEnded => ended = true,
            _ => {}
        }
    }
    assert_eq!(received_dtmf, "0600");
    assert!(ended);
}

#[test]
fn receiver_send_flash_call_ack_selects_sim2_dials_and_hangs_up() {
    let modem = FakeModem::new(FakeModemState {
        active_sim: SimSlot::Sim1,
        sim1_present: true,
        sim2_present: true,
        flash_call_ack_returns_busy: true,
        ..Default::default()
    });
    let mut driver = modem.driver();
    block_on(driver.power_on());

    block_on(driver.send_flash_call_ack(SimSlot::Sim2, "+79211111111"));

    let st = modem.state.lock().unwrap();
    assert_eq!(
        st.dial_attempts,
        vec![(SimSlot::Sim2, "+79211111111".into())]
    );
    assert!(st.chup_count >= 1);
}

#[test]
fn receiver_whitelist_filters_unauthorized_calls_and_sms_on_both_sims() {
    let (mut driver, _tx, rx) = make_driver();
    let events = TestEventSink::new();
    driver.test_set_event_channel(events.clone());
    driver.test_add_phonebook_number("+79211112233").unwrap();

    // Unauthorized call on SIM2 -> ignored
    rx.push_idle_read(b"+CLIPDS: \"+79990000000\",145\r\n");
    let _ = block_on(driver.test_read_line_and_process_urcs()).unwrap();
    assert_eq!(events.try_receive(), None);

    // Unauthorized SMS on SIM1 -> ignored
    rx.push_idle_read(b"+CMT: \"+79990000000\",\"\",\"\"\r\nPPP_0600_260507160700\r\n");
    let _ = block_on(driver.test_read_line_and_process_urcs()).unwrap();
    assert_eq!(events.try_receive(), None);

    // Authorized call on SIM2 (normalized 8... matching +7...) -> accepted!
    rx.push_idle_read(b"+CLIPDS: \"89211112233\",145\r\n");
    let _ = block_on(driver.test_read_line_and_process_urcs()).unwrap();
    assert_eq!(
        events.try_receive(),
        Some(SimEvent::CallReceived {
            sim: SimSlot::Sim2,
            number: "89211112233".try_into().unwrap(),
        })
    );

    // Authorized SMS on SIM2 -> accepted!
    rx.push_idle_read(b"+CMTDS: \"89211112233\",\"\",\"\"\r\nPPP_0600_260507160700\r\n");
    let _ = block_on(driver.test_read_line_and_process_urcs()).unwrap();
    assert_eq!(
        events.try_receive(),
        Some(SimEvent::SmsReceived {
            sim: SimSlot::Sim2,
            number: "89211112233".try_into().unwrap(),
            message: "PPP_0600_260507160700".try_into().unwrap(),
        })
    );
}

#[test]
fn transmitter_caches_phonebook_across_power_cycles_until_marked_dirty() {
    let modem = FakeModem::new(FakeModemState {
        sim1_present: true,
        sim2_present: false,
        sim1_phonebook: vec!["+79211111111".into()],
        ..Default::default()
    });
    let mut driver = modem.driver();

    // First boot loads phonebook
    block_on(driver.power_on());
    assert_eq!(modem.state.lock().unwrap().cpbr_commands.len(), 1);

    // Second boot uses RAM cache (0 extra AT+CPBR reads)
    block_on(driver.power_off());
    block_on(driver.power_on());
    assert_eq!(modem.state.lock().unwrap().cpbr_commands.len(), 1);

    // After USB disconnect marks dirty, next boot reloads phonebook
    driver.test_mark_phonebook_dirty();
    modem.state.lock().unwrap().sim1_phonebook.push("+79219998877".into());
    block_on(driver.power_off());
    block_on(driver.power_on());
    assert_eq!(modem.state.lock().unwrap().cpbr_commands.len(), 2);
    assert_eq!(
        driver.test_phonebook_numbers(),
        vec!["+79211111111", "+79219998877"]
    );
}
