// /src/hardware/usb.rs
use core::sync::atomic::AtomicBool;

use embassy_stm32::exti::ExtiInput;
use embassy_stm32::interrupt::typelevel::Interrupt;
use embassy_stm32::mode::Async;
use embassy_stm32::pac;
use embassy_stm32::peripherals::{PA11, PA12, USB};
use embassy_stm32::usb::{Driver as UsbDriver, Instance as UsbInstance};
use embassy_stm32::Peri;
use embassy_usb::class::cdc_acm::{CdcAcmClass, State as CdcState};
use embassy_usb::Builder as UsbBuilder;
use embassy_usb::Config as UsbConfig;
use embassy_usb::UsbDevice;

pub type BoardUsbDriver<'d> = UsbDriver<'d, USB>;
pub type UsbSerial<'d> = CdcAcmClass<'d, BoardUsbDriver<'d>>;

pub static USB_CONNECTED: AtomicBool = AtomicBool::new(false);

pub struct UsbPeripherals {
    pub usb: Peri<'static, USB>,
    pub dp: Peri<'static, PA12>,
    pub dm: Peri<'static, PA11>,
    pub vbus: ExtiInput<'static, Async>,
}

pub struct UsbResources {
    pub device_descriptor: [u8; 256],
    pub config_descriptor: [u8; 256],
    pub bos_descriptor: [u8; 256],
    pub msos_descriptor: [u8; 256],
}

impl UsbResources {
    pub const fn new() -> Self {
        Self {
            device_descriptor: [0u8; 256],
            config_descriptor: [0u8; 256],
            bos_descriptor: [0u8; 256],
            msos_descriptor: [0u8; 256],
        }
    }
}

/// Powers on the HSI48 oscillator (with VREFINT reference) and CRS USB SOF auto-trimming
/// before instantiating `UsbDriver`.
pub fn usb_hw_power_on() {
    cortex_m::interrupt::free(|_| {
        pac::SYSCFG.cfgr3().modify(|w| {
            w.set_enref_hsi48(true);
            w.set_en_vrefint(true);
        });
        pac::RCC.crrcr().modify(|w| w.set_hsi48on(true));
    });

    while !pac::RCC.crrcr().read().hsi48rdy() {}

    cortex_m::interrupt::free(|_| {
        pac::RCC.apb1enr().modify(|w| w.set_crsen(true));
        pac::RCC.apb1rstr().modify(|w| w.set_crsrst(true));
        pac::RCC.apb1rstr().modify(|w| w.set_crsrst(false));

        pac::CRS.cfgr().modify(|w| {
            w.set_syncsrc(pac::crs::vals::Syncsrc::USB);
        });
        pac::CRS.cr().modify(|w| {
            w.set_autotrimen(true);
            w.set_cen(true);
        });
    });
}

/// Completely powers down the USB peripheral, D+ pull-up, CRS, HSI48 oscillator,
/// VREFINT HSI48 reference, and places PA11/PA12 into Analog high-Z mode for minimum current draw.
pub fn usb_hw_power_off() {
    cortex_m::interrupt::free(|_| {
        <USB as UsbInstance>::Interrupt::disable();
        <USB as UsbInstance>::Interrupt::unpend();

        if pac::RCC.apb1enr().read().usben() {
            pac::USB.bcdr().write(|w| w.set_dppu(false));
            pac::USB.cntr().write(|w| {
                w.set_pdwn(true);
                w.set_fres(true);
            });
            pac::USB.istr().write_value(pac::usb::regs::Istr(0));
            pac::RCC.apb1enr().modify(|w| w.set_usben(false));
        }

        pac::RCC.apb1enr().modify(|w| w.set_crsen(false));
        pac::RCC.crrcr().modify(|w| w.set_hsi48on(false));

        pac::SYSCFG.cfgr3().modify(|w| {
            w.set_enref_hsi48(false);
            w.set_en_vrefint(false);
        });

        pac::GPIOA.moder().modify(|w| {
            w.set_moder(11, pac::gpio::vals::Moder::ANALOG);
            w.set_moder(12, pac::gpio::vals::Moder::ANALOG);
        });
        pac::GPIOA.pupdr().modify(|w| {
            w.set_pupdr(11, pac::gpio::vals::Pupdr::FLOATING);
            w.set_pupdr(12, pac::gpio::vals::Pupdr::FLOATING);
        });
    });
}

pub fn build_usb<'d>(
    driver: BoardUsbDriver<'d>,
    res: &'d mut UsbResources,
    cdc_state: &'d mut CdcState<'d>,
) -> (UsbDevice<'d, BoardUsbDriver<'d>>, UsbSerial<'d>) {
    let mut cfg = UsbConfig::new(0x16c0, 0x27dd);
    cfg.manufacturer = Some("Investstroy");
    cfg.product = Some("USB-UART Bridge");
    cfg.serial_number = Some("00000001");
    cfg.max_power = 100;
    cfg.max_packet_size_0 = 64;

    let mut builder = UsbBuilder::new(
        driver,
        cfg,
        &mut res.device_descriptor,
        &mut res.config_descriptor,
        &mut res.bos_descriptor,
        &mut res.msos_descriptor,
    );

    let serial = CdcAcmClass::new(&mut builder, cdc_state, 64);
    let device = builder.build();

    (device, serial)
}