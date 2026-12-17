//! Strictly READ-ONLY USB control-endpoint probe for LaserCube Gen 1 USB (0x1fc9:0x04d8).
//!
//! SAFETY GUARANTEE:
//! - Uses `rusb` directly and claims ONLY Interface 0 (control bulk pipes 0x01 / 0x81).
//! - NEVER claims Interface 1, NEVER changes alt settings, NEVER writes to Bulk OUT 0x03.
//! - NEVER sends state-changing opcodes: 0x80 (SET_OUTPUT), 0x82 (SET_DAC_RATE),
//!   0x8D (CLEAR_RINGBUFFER), or 0xC0 (RUNNER_MODE).
//! - Unlike `laser_dac::protocols::lasercube_usb::Stream::open()`, this probe sends
//!   zero mutations on open or drop.

use laser_dac::protocols::lasercube_usb::protocol::{
    CMD_GET_BULK_PACKET_SAMPLE_COUNT, CMD_GET_DAC_RATE, CMD_GET_ISO_PACKET_SAMPLE_COUNT,
    CMD_GET_MAX_DAC_RATE, CMD_GET_MAX_DAC_VALUE, CMD_GET_MIN_DAC_VALUE, CMD_GET_OUTPUT,
    CMD_GET_RINGBUFFER_EMPTY_SAMPLE_COUNT, CMD_GET_RINGBUFFER_SAMPLE_COUNT,
    CMD_GET_SAMPLE_ELEMENT_COUNT, CMD_GET_VERSION_MAJOR, CMD_GET_VERSION_MINOR,
    CONTROL_INTERFACE, CONTROL_PACKET_SIZE, CONTROL_TIMEOUT, ENDPOINT_CONTROL_IN,
    ENDPOINT_CONTROL_OUT,
};
use laser_dac::protocols::lasercube_usb::{get_serial_number, rusb, DacController};

fn read_u8<T: rusb::UsbContext>(handle: &rusb::DeviceHandle<T>, cmd: u8) -> rusb::Result<u8> {
    let mut resp = [0u8; CONTROL_PACKET_SIZE];
    handle.write_bulk(ENDPOINT_CONTROL_OUT, &[cmd], CONTROL_TIMEOUT)?;
    let n = handle.read_bulk(ENDPOINT_CONTROL_IN, &mut resp, CONTROL_TIMEOUT)?;
    if n != CONTROL_PACKET_SIZE || resp[1] != 0 {
        return Err(rusb::Error::Io);
    }
    Ok(resp[2])
}

fn read_u32<T: rusb::UsbContext>(handle: &rusb::DeviceHandle<T>, cmd: u8) -> rusb::Result<u32> {
    let mut resp = [0u8; CONTROL_PACKET_SIZE];
    handle.write_bulk(ENDPOINT_CONTROL_OUT, &[cmd], CONTROL_TIMEOUT)?;
    let n = handle.read_bulk(ENDPOINT_CONTROL_IN, &mut resp, CONTROL_TIMEOUT)?;
    if n != CONTROL_PACKET_SIZE || resp[1] != 0 {
        return Err(rusb::Error::Io);
    }
    Ok(u32::from_le_bytes([resp[2], resp[3], resp[4], resp[5]]))
}

fn fmt_res<T: std::fmt::Display>(res: &rusb::Result<T>) -> String {
    match res {
        Ok(v) => v.to_string(),
        Err(e) => format!("<error: {e}>"),
    }
}

pub fn run_probe_info() -> Result<(), Box<dyn std::error::Error>> {
    let controller = DacController::new()?;
    let devices = controller.list_devices()?;

    if devices.is_empty() {
        println!("No LaserCube USB (0x1fc9:0x04d8) devices found.");
        println!("Tip: Ensure main power switch is ON (keep both keys OFF and E-stop engaged).");
        return Ok(());
    }

    println!(
        "Found {} LaserCube USB device(s) (strictly read-only Interface 0 probe):",
        devices.len()
    );

    for (idx, device) in devices.into_iter().enumerate() {
        let bus = device.bus_number();
        let addr = device.address();
        let serial = get_serial_number(&device).unwrap_or_else(|| "<unavailable>".to_string());
        println!("\n--- Device #{idx} (bus {bus}, addr {addr}, USB serial: {serial}) ---");

        let handle = match device.open() {
            Ok(h) => h,
            Err(err) => {
                eprintln!("  Failed to open USB device: {err}");
                continue;
            }
        };

        if let Err(err) = handle.claim_interface(CONTROL_INTERFACE) {
            eprintln!("  Failed to claim control interface 0: {err}");
            continue;
        }

        let output_enabled = read_u8(&handle, CMD_GET_OUTPUT);
        let current_rate = read_u32(&handle, CMD_GET_DAC_RATE);
        let max_rate = read_u32(&handle, CMD_GET_MAX_DAC_RATE);
        let sample_elems = read_u32(&handle, CMD_GET_SAMPLE_ELEMENT_COUNT);
        let iso_pkts = read_u32(&handle, CMD_GET_ISO_PACKET_SAMPLE_COUNT);
        let min_val = read_u32(&handle, CMD_GET_MIN_DAC_VALUE);
        let max_val = read_u32(&handle, CMD_GET_MAX_DAC_VALUE);
        let ring_cap = read_u32(&handle, CMD_GET_RINGBUFFER_SAMPLE_COUNT);
        let ring_free = read_u32(&handle, CMD_GET_RINGBUFFER_EMPTY_SAMPLE_COUNT);
        let fw_major = read_u32(&handle, CMD_GET_VERSION_MAJOR);
        let fw_minor = read_u32(&handle, CMD_GET_VERSION_MINOR);
        let bulk_pkts = read_u32(&handle, CMD_GET_BULK_PACKET_SAMPLE_COUNT);

        let fw_str = match (&fw_major, &fw_minor) {
            (Ok(maj), Ok(min)) => format!("{maj}.{min}"),
            _ => format!("{}.{}", fmt_res(&fw_major), fmt_res(&fw_minor)),
        };
        println!("  Firmware version        : {fw_str}");
        println!(
            "  Output enabled (0x81)   : {} (note: Gen 1 FW boots at 1; keys/E-stop hold emission off)",
            fmt_res(&output_enabled)
        );
        println!("  Current DAC rate (0x83) : {} pps", fmt_res(&current_rate));
        println!("  Max DAC rate (0x84)     : {} pps", fmt_res(&max_rate));
        println!("  Sample elements (0x85)  : {}", fmt_res(&sample_elems));
        println!("  ISO packet samples(0x86): {}", fmt_res(&iso_pkts));
        println!(
            "  DAC value range         : {}..={}",
            fmt_res(&min_val),
            fmt_res(&max_val)
        );
        println!("  Ring buffer capacity    : {} samples", fmt_res(&ring_cap));
        println!("  Ring buffer free space  : {} samples", fmt_res(&ring_free));
        println!("  Bulk packet size (0x8E) : {} samples", fmt_res(&bulk_pkts));

        let _ = handle.release_interface(CONTROL_INTERFACE);
    }

    Ok(())
}
