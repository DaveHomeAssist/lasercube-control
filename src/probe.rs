//! Read-only USB hardware inspection for LaserCube Gen 1 USB (0x1fc9:0x04d8).
//!
//! SAFETY GUARANTEE: This module NEVER calls `enable_output()` or `send_samples()`.
//! It only enumerates matching devices, opens control/data interfaces to read
//! `DeviceInfo` via control transfers, prints the result, and drops the stream
//! (which sends `disable_output()` + `clear_ringbuffer()` and releases interfaces).

use laser_dac::protocols::lasercube_usb::{get_serial_number, DacController, Stream};

pub fn run_probe_info() -> Result<(), Box<dyn std::error::Error>> {
    let controller = DacController::new()?;
    let devices = controller.list_devices()?;

    if devices.is_empty() {
        println!("No LaserCube USB (0x1fc9:0x04d8) devices found.");
        println!("Tip: Ensure main power switch is ON (keep both keys OFF and E-stop engaged).");
        return Ok(());
    }

    println!("Found {} LaserCube USB device(s) (read-only probe; output will NOT be enabled):", devices.len());

    for (idx, device) in devices.into_iter().enumerate() {
        let bus = device.bus_number();
        let addr = device.address();
        let serial = get_serial_number(&device).unwrap_or_else(|| "<unavailable>".to_string());
        println!("\n--- Device #{idx} (bus {bus}, addr {addr}, USB serial: {serial}) ---");

        match Stream::open(device) {
            Ok(stream) => {
                let info = stream.info();
                println!("  Firmware version        : {}.{}", info.firmware_version.major, info.firmware_version.minor);
                println!("  Max DAC rate            : {} pps", info.max_dac_rate);
                println!("  Current DAC rate        : {} pps", info.current_rate);
                println!("  DAC value range         : {}..={}", info.min_dac_value, info.max_dac_value);
                println!("  Ring buffer capacity    : {} samples", info.ringbuffer_capacity);
                println!("  Ring buffer free space  : {} samples", info.ringbuffer_free_space);
                println!("  Bulk packet size        : {} samples ({} bytes)", info.bulk_packet_sample_count, info.bulk_packet_sample_count * 8);
                println!("  Sample element count    : {}", info.sample_element_count);
                println!("  Output enabled (hw flag): {}", info.output_enabled);
                // Stream drops here -> disable_output() + clear_ringbuffer() + release interfaces.
            }
            Err(err) => {
                eprintln!("  Failed to open USB stream: {err}");
            }
        }
    }

    Ok(())
}
