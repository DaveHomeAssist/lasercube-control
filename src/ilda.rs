//! Pure-Rust ILDA (.ild) parser supporting Formats 0, 1, 4, and 5.
//!
//! Per ILDA IDTF14:
//! - 32-byte header starting with ASCII "ILDA"
//! - Format 0: 3D indexed color (8 bytes/point)
//! - Format 1: 2D indexed color (6 bytes/point)
//! - Format 4: 3D true color B-G-R (10 bytes/point)
//! - Format 5: 2D true color B-G-R (8 bytes/point)
//! - Status bit 6 (0x40) = blanked point.

use laser_dac::LaserPoint;

#[derive(Clone, Debug)]
pub struct IldaFrame {
    pub name: String,
    pub points: Vec<LaserPoint>,
}

/// Parse an ILDA binary buffer into one or more frames.
pub fn parse_ilda(data: &[u8]) -> Result<Vec<IldaFrame>, String> {
    let mut frames = Vec::new();
    let mut offset = 0usize;

    while offset + 32 <= data.len() {
        let hdr = &data[offset..offset + 32];
        if &hdr[0..4] != b"ILDA" {
            return Err(format!("Invalid ILDA magic at offset {offset}"));
        }
        let format = hdr[7];
        let name = String::from_utf8_lossy(&hdr[8..16]).trim_end_matches('\0').trim().to_string();
        let record_count = u16::from_be_bytes([hdr[24], hdr[25]]) as usize;
        offset += 32;

        if record_count == 0 {
            break; // End-of-file marker
        }

        let record_size = match format {
            0 => 8,  // 3D indexed
            1 => 6,  // 2D indexed
            2 => 3,  // Color palette (skip in v1; use default palette)
            4 => 10, // 3D true color BGR
            5 => 8,  // 2D true color BGR
            other => return Err(format!("Unsupported ILDA format code {other}")),
        };

        let bytes_needed = record_count * record_size;
        if offset + bytes_needed > data.len() {
            return Err(format!("Truncated ILDA frame '{name}' (need {bytes_needed} bytes)"));
        }

        if format == 2 {
            offset += bytes_needed;
            continue;
        }

        let mut points = Vec::with_capacity(record_count);
        for i in 0..record_count {
            let rec = &data[offset + i * record_size..offset + (i + 1) * record_size];
            let x_raw = i16::from_be_bytes([rec[0], rec[1]]);
            let y_raw = i16::from_be_bytes([rec[2], rec[3]]);
            let x = (x_raw as f32 / 32767.0).clamp(-1.0, 1.0);
            let y = (y_raw as f32 / 32767.0).clamp(-1.0, 1.0);

            let (status, r, g, b) = match format {
                0 => {
                    let (r8, g8, b8) = default_palette(rec[7]);
                    (rec[6], r8, g8, b8)
                }
                1 => {
                    let (r8, g8, b8) = default_palette(rec[5]);
                    (rec[4], r8, g8, b8)
                }
                4 => (rec[6], rec[9], rec[8], rec[7]), // B=7, G=8, R=9
                5 => (rec[4], rec[7], rec[6], rec[5]), // B=5, G=6, R=7
                _ => unreachable!(),
            };

            let blanked = (status & 0x40) != 0;
            if blanked || (r == 0 && g == 0 && b == 0) {
                points.push(LaserPoint::blanked(x, y));
            } else {
                points.push(LaserPoint::new(
                    x,
                    y,
                    (r as u16) * 257,
                    (g as u16) * 257,
                    (b as u16) * 257,
                    65535,
                ));
            }
        }

        frames.push(IldaFrame { name, points });
        offset += bytes_needed;
    }

    if frames.is_empty() {
        return Err("ILDA file contained no frames".to_string());
    }
    Ok(frames)
}

/// Minimal ILDA standard color palette fallback for Formats 0/1.
fn default_palette(idx: u8) -> (u8, u8, u8) {
    match idx % 8 {
        0 => (255, 0, 0),
        1 => (255, 128, 0),
        2 => (255, 255, 0),
        3 => (0, 255, 0),
        4 => (0, 255, 255),
        5 => (0, 0, 255),
        6 => (255, 0, 255),
        _ => (255, 255, 255),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_format_5_true_color_bgr_and_blanking() {
        let mut buf = Vec::new();
        // Header: 2 points, format 5
        buf.extend_from_slice(b"ILDA");
        buf.extend_from_slice(&[0, 0, 0, 5]);
        buf.extend_from_slice(b"TEST    ");
        buf.extend_from_slice(b"CO      ");
        buf.extend_from_slice(&2u16.to_be_bytes()); // count
        buf.extend_from_slice(&0u16.to_be_bytes()); // frame_num
        buf.extend_from_slice(&1u16.to_be_bytes()); // total_frames
        buf.extend_from_slice(&[0, 0]);
        // Point 0: (16384, -16384), status=0, B=10, G=20, R=255
        buf.extend_from_slice(&16384i16.to_be_bytes());
        buf.extend_from_slice(&(-16384i16).to_be_bytes());
        buf.extend_from_slice(&[0x00, 10, 20, 255]);
        // Point 1: blanked (status=0x40)
        buf.extend_from_slice(&0i16.to_be_bytes());
        buf.extend_from_slice(&0i16.to_be_bytes());
        buf.extend_from_slice(&[0x40, 255, 255, 255]);

        let frames = parse_ilda(&buf).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].name, "TEST");
        assert_eq!(frames[0].points.len(), 2);
        assert!(frames[0].points[0].r > 65000);
        assert!(frames[0].points[0].b < 3000);
        assert_eq!(frames[0].points[1].intensity, 0);
    }
}
