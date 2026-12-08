#![no_std]
#![no_main]

use defmt::{info, warn};
use defmt_rtt as _;
use panic_probe as _;

use embassy_executor::Spawner;
use embassy_futures::select::{Either3, select3};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Instant, Timer};
use heapless::String;

mod alarms_handler;
mod app_logic;
mod constants;
mod custom_strings;
mod date_converter;
mod gsm_time_converter;
mod hardware;
mod mcu_commands;
mod monitoring;
mod phone_book;
mod runtime;
mod sim800;
mod sim800_logic;
mod sim800_parser;
mod system_state;
mod visualization;

//#[cfg(test)]
//mod tests;

use crate::alarms_handler::{AlarmTracker};
use crate::app_logic::{LogicAction, LogicCommand, LogicEvent, handle_event, handle_sender_tick, map_logical_to_physical_index};
use crate::constants::*;
#[cfg(feature = "receiver")]
use crate::hardware::AlarmRelays;
use crate::hardware::{Hardware, LedInterface, PowerState, RtcControl, StatusLeds, SystemSensors};
#[cfg(feature = "receiver")]
use crate::hardware::RelayInterface;
use crate::monitoring::{SensorSnapshot, apply_monitor_update, evaluate_monitor_update};
use crate::runtime::{RUNTIME_SNAPSHOT, USB_RX_PIPE, USB_TX_PIPE};
use crate::sim800::{Command, Sim800Driver, SimEvent};
use crate::hardware::Rtc;
use crate::system_state::SystemState;
use static_cell::StaticCell;
use crate::visualization::{VisualizationState, build_visualization_frames};

// --- Global Signals/Channels ---
static CMD_CHANNEL: Channel<CriticalSectionRawMutex, Command, 4> = Channel::new();
static EVENT_CHANNEL: Channel<CriticalSectionRawMutex, SimEvent, 4> = Channel::new();
static USB_STATE: StaticCell<hardware::UsbResources> = StaticCell::new();
static RTC_STATE: StaticCell<Mutex<CriticalSectionRawMutex, RtcControl>> = StaticCell::new();
static ALARM_CHANNEL: Channel<CriticalSectionRawMutex, [bool; ALARMS_CHANNELS_AMOUNT], 4> = Channel::new();

static STATE: Mutex<CriticalSectionRawMutex, SystemState> = Mutex::new(SystemState::new());

#[cfg(feature = "receiver")]
static RELAY_STATES: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    // 1. Initialize new Hardware struct
    let mut hw: Hardware = hardware::init();

    let mut leds = hw.leds;
    let sim_control = hw.modem_ctrl;
    let sensors = hw.sensors;
    let tx = hw.modem_tx;
    let rx = hw.modem_rx;

    #[cfg(feature = "transmitter")]
    let alarms_ctrl = hw.alarms_ctrl;
    
    #[cfg(feature = "receiver")]
    let relays = hw.relays;

    let rtc = RTC_STATE.init(Mutex::new(RtcControl::init()));

    info!("Starting Embassy800c on STM32L0...");
    leds.set_system(PowerState::On);
    Timer::after(Duration::from_millis(200)).await;
    leds.set_system(PowerState::Off);

    spawner.spawn(sim800_task(tx, rx, sim_control).unwrap());
    spawner.spawn(monitor_task(sensors).unwrap());

    #[cfg(feature = "transmitter")]
    spawner.spawn(logic_task(leds, alarms_ctrl, rtc).unwrap());

    #[cfg(feature = "receiver")]
    spawner.spawn(logic_task(leds, relays, rtc).unwrap());

    spawner.spawn(system_monitor_task().unwrap());

    let usb_peripherals = hw.usb_peripherals.take().unwrap();
    spawner.spawn(usb_task(usb_peripherals).unwrap());
}

fn drain_usb_pipes() {
    let mut tmp = [0u8; 64];
    while USB_RX_PIPE.try_read(&mut tmp).is_ok() {}
    while USB_TX_PIPE.try_read(&mut tmp).is_ok() {}
}

#[embassy_executor::task]
async fn usb_task(mut usb_hw: hardware::UsbPeripherals) {
    let res = USB_STATE.init(hardware::UsbResources::new());

    loop {
        hardware::USB_CONNECTED.store(false, core::sync::atomic::Ordering::Relaxed);
        hardware::usb_hw_power_off();
        drain_usb_pipes();

        // Sleep on EXTI1 until USB VBUS (PB1) goes high
        usb_hw.vbus.wait_for_high().await;
        Timer::after(Duration::from_millis(50)).await;
        if usb_hw.vbus.is_low() {
            continue;
        }

        info!("USB VBUS detected on PB1, powering on USB block");
        drain_usb_pipes();
        hardware::usb_hw_power_on();
        hardware::USB_CONNECTED.store(true, core::sync::atomic::Ordering::Relaxed);
        CMD_CHANNEL.send(Command::UsbConnected).await;

        {
            let driver = embassy_stm32::usb::Driver::new(
                usb_hw.usb.reborrow(),
                hardware::Irqs,
                usb_hw.dp.reborrow(),
                usb_hw.dm.reborrow(),
            );
            let mut cdc_state = embassy_usb::class::cdc_acm::State::new();
            let (mut device, serial) = hardware::build_usb(driver, res, &mut cdc_state);

            let wait_unplug = async {
                loop {
                    usb_hw.vbus.wait_for_low().await;
                    Timer::after(Duration::from_millis(50)).await;
                    if usb_hw.vbus.is_low() {
                        break;
                    }
                }
            };

            let serial_fut = async {
                let (mut sender, mut receiver) = serial.split();
                loop {
                    sender.wait_connection().await;
                    info!("USB terminal connected");

                    let rx_fut = async {
                        let mut buf = [0u8; 64];
                        loop {
                            match receiver.read_packet(&mut buf).await {
                                Ok(n) => {
                                    for &b in &buf[..n] {
                                        let _ = USB_RX_PIPE.try_write(&[b]);
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                    };

                    let tx_fut = async {
                        let mut buf = [0u8; 64];
                        loop {
                            let n = USB_TX_PIPE.read(&mut buf).await;
                            if n > 0 {
                                if sender.write_packet(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    };

                    embassy_futures::select::select(rx_fut, tx_fut).await;
                    info!("USB terminal disconnected");
                }
            };

            embassy_futures::select::select(
                wait_unplug,
                embassy_futures::join::join(device.run(), serial_fut),
            )
            .await;
        }

        hardware::USB_CONNECTED.store(false, core::sync::atomic::Ordering::Relaxed);
        hardware::usb_hw_power_off();
        drain_usb_pipes();
        CMD_CHANNEL.send(Command::UsbDisconnected).await;
        info!("USB VBUS lost on PB1, USB block powered off");
    }
}

#[embassy_executor::task]
async fn sim800_task(
    tx: hardware::ModemTx,
    rx: hardware::ModemRx,
    control: hardware::ModemControl,
) {
    let mut driver = Sim800Driver::new(tx, rx, control);

    CMD_CHANNEL.send(Command::UpdateTime).await;

    driver
        .run(CMD_CHANNEL.receiver(), EVENT_CHANNEL.sender())
        .await;
}

#[embassy_executor::task]
async fn monitor_task(mut sensors: SystemSensors) {
    loop {
        let snapshot = read_sensor_snapshot(&mut sensors).await;

        let update = {
            let mut state = STATE.lock().await;
            let update = evaluate_monitor_update(&state, snapshot);

            if update.tamper_just_detected {
                warn!("Case opening detected!");
            }

            #[cfg(feature = "transmitter")]
            {
                state.logic.alarm_stack.push(&update.current_alarms);
            }

            apply_monitor_update(&mut state, &update);
            update
        };

        #[cfg(feature = "transmitter")]
        if update.alarms_changed {
            let _ = ALARM_CHANNEL.try_send(update.current_alarms);
        }

        {
            let mut snapshot = RUNTIME_SNAPSHOT.lock().await;
            snapshot.battery_level = update.battery_level;
            snapshot.tamper_detected = update.tamper_detected;
            
            #[cfg(feature = "transmitter")]
            {
                snapshot.adc_values = update.adc_values;
                snapshot.current_alarms = update.current_alarms;
            }
        }

        Timer::after(Duration::from_millis(500)).await;
    }
}

async fn read_sensor_snapshot(sensors: &mut SystemSensors) -> SensorSnapshot {
    let battery_level = sensors.read_battery_voltage().await;
    let tamper_detected = sensors.is_housing_open();

    #[cfg(feature = "transmitter")]
    let adc_values = sensors.read_alarms().await;

    #[cfg(not(feature = "transmitter"))]
    let adc_values = [0; INTRUSION_CHANNELS_AMOUNT];

    SensorSnapshot {
        battery_level,
        tamper_detected,
        adc_values,
    }
}

#[cfg(feature = "transmitter")]
#[embassy_executor::task]
async fn logic_task(
    leds: StatusLeds,
    mut alarms_ctrl: hardware::AlarmsControl,
    rtc: &'static Mutex<CriticalSectionRawMutex, RtcControl>,
) {
    alarms_ctrl.set_pullup(PowerState::On);
    let use_sms = alarms_ctrl.is_sms_enabled();
    info!("Alarms pull-up enabled. SMS mode: {}", use_sms);
    run_logic(leds, rtc, use_sms).await;
}

#[cfg(feature = "receiver")]
#[embassy_executor::task]
async fn logic_task(
    leds: StatusLeds,
    mut relays: AlarmRelays,
    rtc: &'static Mutex<CriticalSectionRawMutex, RtcControl>,
) {
    run_logic(leds, &mut relays, rtc).await;
}
/*
#[cfg(feature = "transmitter")]
async fn visualize_leds<L: LedInterface>(leds: &mut L, alarm_str: &str) {
    visualize_common(alarm_str, |idx, state| {
        leds.set_by_index(idx + 1, state);
    })
    .await;
}
*/

#[cfg(feature = "receiver")]
async fn visualize_relays<L: LedInterface, R: RelayInterface>(
    relays: &mut R,
    leds: &mut L,
    alarm_str: &str,
) {
    visualize_common(alarm_str, |idx, state| {
        relays.set(idx, state);
        leds.set_by_index(idx + 1, state);

        let mut bits = RELAY_STATES.load(core::sync::atomic::Ordering::Relaxed);
        if state == PowerState::On {
            bits |= 1 << idx;
        } else {
            bits &= !(1 << idx);
        }
        RELAY_STATES.store(bits, core::sync::atomic::Ordering::Relaxed);
    })
    .await;
}

async fn run_logic(
    mut leds: impl LedInterface,
    #[cfg(feature = "receiver")]
    relays: &mut impl RelayInterface,
    rtc: &'static Mutex<CriticalSectionRawMutex, RtcControl>,
    #[cfg(feature = "transmitter")]
    use_sms: bool
) {
    let mut watchdog_deadline: Option<Instant> = None;
    let mut dtmf_buffer = String::<DTMF_PACKET_LENGTH>::new();
    let mut next_sender_tick = Instant::now() + Duration::from_secs(ALARMS_ACCUMULATE_PERIOD_SECONDS);

    loop {
        let watchdog_fut = async {
            if let Some(deadline) = watchdog_deadline {
                Timer::at(deadline).await;
                true
            } else {
                core::future::pending::<bool>().await
            }
        };
        let sender_fut = Timer::at(next_sender_tick);
        
        // Select over both SimEvents and Local Alarms, mapping them to a single LogicEvent type
        let event_fut = async {
            match embassy_futures::select::select(EVENT_CHANNEL.receive(), ALARM_CHANNEL.receive()).await {
                embassy_futures::select::Either::First(event) => map_sim_event(event),
                embassy_futures::select::Either::Second(alarms) => LogicEvent::LocalAlarmsChanged(alarms),
            }
        };

        match select3(event_fut, sender_fut, watchdog_fut).await {
            Either3::First(logic_event) => {
                let actions = {
                    let mut state = STATE.lock().await;
                    handle_event(&mut state.logic, &mut dtmf_buffer, logic_event)
                };
                apply_logic_actions(
                    &actions,
                    &mut leds,
                    #[cfg(feature = "receiver")]
                    relays,
                    rtc,
                    &mut watchdog_deadline,
                )
                .await;
            }

            Either3::Second(_) => {
                let now = Instant::now();
                next_sender_tick += Duration::from_secs(ALARMS_ACCUMULATE_PERIOD_SECONDS);
                if next_sender_tick < now {
                    next_sender_tick = now + Duration::from_secs(ALARMS_ACCUMULATE_PERIOD_SECONDS);
                }

                #[cfg(feature = "transmitter")]
                {
                    let current_time = {
                        let rtc = rtc.lock().await;
                        rtc.get_time()
                    };
                    let actions = {
                        let mut state = STATE.lock().await;
                        handle_sender_tick(&mut state.logic, use_sms, Some(&current_time))
                    };
                    apply_logic_actions(
                        &actions,
                        &mut leds,
                        #[cfg(feature = "receiver")]
                        relays,
                        rtc,
                        &mut watchdog_deadline,
                    )
                    .await;
                }
            }

            Either3::Third(_) => {
                let time = {
                    let rtc = rtc.lock().await;
                    rtc.get_time()
                };
                let uptime = Instant::now().as_secs();
                info!(
                    "Watchdog expired at 20{:02}-{:02}-{:02} {:02}:{:02}:{:02} (Uptime: {}s). Resetting outputs.",
                    time.year, time.month, time.day, time.hour, time.minute, time.second, uptime
                );

                leds.set_system(PowerState::Off);
                leds.set_alarm1(PowerState::Off);
                leds.set_alarm2(PowerState::Off);
                leds.set_alarm3(PowerState::Off);
                leds.set_alarm4(PowerState::Off);

                #[cfg(feature = "receiver")]
                {
                    relays.set_all(PowerState::Off);
                    RELAY_STATES.store(0, core::sync::atomic::Ordering::Relaxed);
                }

                watchdog_deadline = None;
            }
        }
    }
}

async fn visualize_common<F>(alarm_str: &str, mut set_output: F)
where
    F: FnMut(usize, PowerState),
{
    info!("Visualizing: {}", alarm_str);
    let Some(frames) = build_visualization_frames(alarm_str) else {
        return;
    };

    for row in frames.iter() {
        for (idx, &active) in row.iter().enumerate() {
            let mapped_idx = map_logical_to_physical_index(idx);
            set_output(
                mapped_idx,
                match active {
                    VisualizationState::On => PowerState::On,
                    VisualizationState::Off => PowerState::Off,
                },
            );
        }
        Timer::after(Duration::from_secs(RELAYS_FRAME_DURATION_SECONDS)).await;
    }
}

#[embassy_executor::task]
async fn system_monitor_task() {
    loop {
        Timer::after(Duration::from_secs(
            SYSTEM_MONITOR_PERIOD_HOURS as u64 * 3600,
        ))
        .await;
        CMD_CHANNEL.send(Command::UpdateTime).await;
    }
}

async fn apply_logic_actions(
    actions: &[LogicAction],
    leds: &mut impl LedInterface,
    #[cfg(feature = "receiver")]
    relays: &mut impl RelayInterface,
    rtc: &'static Mutex<CriticalSectionRawMutex, RtcControl>,
    watchdog_deadline: &mut Option<Instant>,
) {
    for action in actions {
        match action {
            LogicAction::Visualize(alarm_str) => {
                #[cfg(feature = "receiver")]
                visualize_relays(relays, leds, alarm_str).await;

                #[cfg(feature = "transmitter")]
                {
                    // Transmitters only visualize their physical local alarms, not incoming payloads.
                    let _ = alarm_str;
                }
            }
            LogicAction::SendCommand(cmd) => {
                #[cfg(feature = "transmitter")]
                if matches!(
                    cmd,
                    LogicCommand::HandleIncomingCall { .. } | LogicCommand::SendFlashCallAck { .. }
                ) {
                    continue;
                }
                CMD_CHANNEL.send(map_logic_command(cmd.clone())).await;
            }
            LogicAction::BlinkAlarm3 => {
                #[cfg(feature = "receiver")]
                {
                    leds.set_alarm3(PowerState::On);
                    Timer::after(Duration::from_secs(1)).await;
                    leds.set_alarm3(PowerState::Off);
                }
            }
            LogicAction::UpdateRtc(time) => {
                let mut rtc = rtc.lock().await;
                rtc.set_time(*time);
            }
            LogicAction::SetWatchdog(timeout) => {
                #[cfg(feature = "receiver")]
                {
                    *watchdog_deadline = timeout
                        .map(|secs| Instant::now() + Duration::from_secs(secs));
                }
                #[cfg(not(feature = "receiver"))]
                {
                    let _ = timeout;
                }
            }
            LogicAction::UpdateLocalAlarms(alarms) => {
                #[cfg(feature = "transmitter")]
                {
                    // alarms[3] holds `!tamper`. So if it's true, the housing is CLOSED.
                    let is_housing_closed = alarms[3];

                    if is_housing_closed {
                        // Tamper is closed: Shut down all LEDs for power safety
                        leds.set_system(PowerState::Off);
                        leds.set_alarm1(PowerState::Off);
                        leds.set_alarm2(PowerState::Off);
                        leds.set_alarm3(PowerState::Off);
                    } else {
                        // Tamper is open: Show real-time alarm states for the installer
                        leds.set_alarm1(if alarms[0] { PowerState::On } else { PowerState::Off });
                        leds.set_alarm2(if alarms[1] { PowerState::On } else { PowerState::Off });
                        leds.set_alarm3(if alarms[2] { PowerState::On } else { PowerState::Off });
                        leds.set_alarm4(if alarms[3] { PowerState::On } else { PowerState::Off });
                    }
                }
            }
        }
    }
}

fn map_sim_event(event: SimEvent) -> LogicEvent {
    match event {
        SimEvent::SmsReceived { sim, number, message } => {
            LogicEvent::SmsReceived { sim, number, message }
        }
        SimEvent::CallReceived { sim, number } => LogicEvent::CallReceived { sim, number },
        SimEvent::DtmfReceived(c) => LogicEvent::DtmfReceived(c),
        SimEvent::CallEnded => LogicEvent::CallEnded,
        SimEvent::CallExecuted(success) => LogicEvent::CallExecuted(success),
        SimEvent::SmsExecuted(success) => LogicEvent::SmsExecuted(success),
        SimEvent::TimeReceived(time) => LogicEvent::TimeReceived(time),
    }
}

fn map_logic_command(command: LogicCommand) -> Command {
    match command {
        LogicCommand::HandleIncomingCall { sim, phone_number } => {
            Command::HandleIncomingCall { sim, phone_number }
        }
        LogicCommand::SendFlashCallAck { sim, phone_number } => {
            Command::SendFlashCallAck { sim, phone_number }
        }
        LogicCommand::SendAlarmSms { message } => Command::SendAlarmSms { message },
        LogicCommand::CallAlarmWithDtmf { dtmf } => Command::CallAlarmWithDtmf { dtmf },
    }
}
