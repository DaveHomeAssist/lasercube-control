//! Pure-Rust ILDA (.ild) reader and writer for the ILDA Image Data Transfer Format,
//! IDTF Revision 011 (ILDA Technical Committee, 2014-11-16):
//! <https://www.ilda.com/resources/StandardsDocs/ILDA_IDTF14_rev011.pdf>
//!
//! - Every section starts with a 32-byte header beginning with ASCII "ILDA".
//!   Offsets here count from 0 (the spec counts from 1): format code at 7,
//!   name 8..16, company 16..24, number of records 24..26 (u16 BE), frame or
//!   palette number 26..28, total frames 28..30, projector number 30.
//! - Format 0: 3D indexed colour (8 bytes/point)
//! - Format 1: 2D indexed colour (6 bytes/point)
//! - Format 2: colour palette, R-G-B (3 bytes/entry, 2 to 256 entries). Each
//!   projector has its own palette: a palette applies to the following
//!   indexed frames for its projector until that projector gets another one
//!   (IDTF s. 3.4). A projector with no palette uses [`DEFAULT_PALETTE`].
//! - Format 4: 3D true colour B-G-R (10 bytes/point)
//! - Format 5: 2D true colour B-G-R (8 bytes/point)
//! - Format 3 was never approved (IDTF s. 3.2) and is refused, like every
//!   other unknown code.
//! - A header with 0 records marks the end of the file (IDTF s. 4.2.6).
//! - Status bit 6 (0x40) = blanked point; it wins over any colour (s. 5.2.4).
//!
//! Broken or hostile files are refused with an error and never panic:
//! [`parse_ilda`] walks every header and checks the [`ParseLimits`] (file
//! size, frame count, points per frame) in a first pass that allocates no
//! point data, and only then decodes the points.

use crate::safety::DEFAULT_MAX_PPS;
use laser_dac::LaserPoint;
use std::collections::HashMap;

/// Bytes in every section header.
pub const HEADER_LEN: usize = 32;

/// Largest `.ild` file [`ParseLimits::default`] accepts. The HTTP server
/// reads at most 8 MiB of request body, so a base64 upload always decodes to
/// less than this; the cap guards every other caller.
pub const MAX_ILDA_FILE_BYTES: usize = 8 * 1024 * 1024;

/// A frame with more points than this redraws slower than 25 Hz at the Gen 1
/// 25 kpps scan rate (25,000 / 1,000 = 25 Hz) and starts to flicker
/// (docs/research/v1-ilda-import-gap-analysis.md s. 3). Such frames are still
/// played as authored, never decimated: [`big_frame_warning`] tells the
/// operator instead.
pub const BIG_FRAME_POINTS: usize = 1_000;

/// IDTF Rev 011 Appendix A, Table 1 "Suggested Default Color Palette" (64
/// colours, originally from LFI and Aura Technologies), as `[R, G, B]`.
/// Used for indexed frames of a projector that has no Format 2 palette.
/// Values checked against the spec PDF and against the `DEFAULT_PALETTE` of
/// the `ilda-idtf` crate (MIT OR Apache-2.0); both agree entry for entry.
#[rustfmt::skip]
pub static DEFAULT_PALETTE: [[u8; 3]; 64] = [
    [255,   0,   0], [255,  16,   0], [255,  32,   0], [255,  48,   0], //  0 red
    [255,  64,   0], [255,  80,   0], [255,  96,   0], [255, 112,   0], //  4
    [255, 128,   0], [255, 144,   0], [255, 160,   0], [255, 176,   0], //  8
    [255, 192,   0], [255, 208,   0], [255, 224,   0], [255, 240,   0], // 12
    [255, 255,   0], [224, 255,   0], [192, 255,   0], [160, 255,   0], // 16 yellow
    [128, 255,   0], [ 96, 255,   0], [ 64, 255,   0], [ 32, 255,   0], // 20
    [  0, 255,   0], [  0, 255,  36], [  0, 255,  73], [  0, 255, 109], // 24 green
    [  0, 255, 146], [  0, 255, 182], [  0, 255, 219], [  0, 255, 255], // 28 (31 cyan)
    [  0, 227, 255], [  0, 198, 255], [  0, 170, 255], [  0, 142, 255], // 32
    [  0, 113, 255], [  0,  85, 255], [  0,  56, 255], [  0,  28, 255], // 36
    [  0,   0, 255], [ 32,   0, 255], [ 64,   0, 255], [ 96,   0, 255], // 40 blue
    [128,   0, 255], [160,   0, 255], [192,   0, 255], [224,   0, 255], // 44
    [255,   0, 255], [255,  32, 255], [255,  64, 255], [255,  96, 255], // 48 magenta
    [255, 128, 255], [255, 160, 255], [255, 192, 255], [255, 224, 255], // 52
    [255, 255, 255], [255, 224, 224], [255, 192, 192], [255, 160, 160], // 56 white
    [255, 128, 128], [255,  96,  96], [255,  64,  64], [255,  32,  32], // 60
];

/// Caps [`parse_ilda`] checks before it decodes any points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseLimits {
    /// Most frames in one file (colour palettes do not count).
    pub max_frames: usize,
    /// Most points in one frame.
    pub max_points: usize,
    /// Largest file, in bytes.
    pub max_file_bytes: usize,
}

impl Default for ParseLimits {
    /// The Show Mode clip player's caps and [`MAX_ILDA_FILE_BYTES`].
    fn default() -> Self {
        Self {
            max_frames: crate::clip::MAX_CLIP_FRAMES,
            max_points: crate::clip::MAX_FRAME_POINTS,
            max_file_bytes: MAX_ILDA_FILE_BYTES,
        }
    }
}

#[derive(Clone, Debug)]
pub struct IldaFrame {
    pub name: String,
    /// Header byte 30: the projector this frame is meant for (0 in
    /// single-projector files). Exposed only for now: frames of every
    /// projector are returned in file order.
    pub projector: u8,
    pub points: Vec<LaserPoint>,
}

/// A parsed `.ild` file.
#[derive(Clone, Debug, Default)]
pub struct IldaFile {
    pub frames: Vec<IldaFrame>,
    /// Problems the operator should see that did not stop the file loading
    /// (colour indices past the palette, ignored trailing bytes). Frame size
    /// warnings come from [`big_frame_warning`], which callers run over the
    /// whole clip.
    pub warnings: Vec<String>,
}

/// Where a point record keeps its colour.
#[derive(Clone, Copy)]
enum Colour {
    /// Palette index at this byte.
    Index(usize),
    /// Blue, green, red from this byte on.
    Bgr(usize),
}

#[derive(Clone, Copy)]
enum Layout {
    /// Format 2: R, G, B.
    Palette,
    /// Formats 0, 1, 4, 5: offset of the status byte and of the colour.
    Points { status: usize, colour: Colour },
}

/// Record size and layout of a format code (IDTF s. 5.1), `None` if unknown.
fn layout(format: u8) -> Option<(usize, Layout)> {
    use Colour::{Bgr, Index};
    Some(match format {
        0 => (8, Layout::Points { status: 6, colour: Index(7) }), // X Y Z status index
        1 => (6, Layout::Points { status: 4, colour: Index(5) }), // X Y status index
        2 => (3, Layout::Palette),                                // R G B
        4 => (10, Layout::Points { status: 6, colour: Bgr(7) }),  // X Y Z status B G R
        5 => (8, Layout::Points { status: 4, colour: Bgr(5) }),   // X Y status B G R
        _ => return None,
    })
}

struct Section<'a> {
    layout: Layout,
    name: &'a [u8],
    projector: u8,
    records: usize,
    record_len: usize,
    body: &'a [u8],
}

/// Walks the sections of a file, checking each header and that its records
/// fit in the buffer. Stops at the end-of-file header, at the end of the
/// data, or at the first error.
struct Sections<'a> {
    data: &'a [u8],
    offset: usize,
    done: bool,
    /// Ended on an end-of-file header (0 records).
    saw_eof: bool,
    /// Bytes skipped after the end-of-file header, or trailing bytes too
    /// short for a header that do not start like one.
    ignored: usize,
}

impl<'a> Sections<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0, done: false, saw_eof: false, ignored: 0 }
    }

    fn fail(&mut self, msg: String) -> Option<Result<Section<'a>, String>> {
        self.done = true;
        Some(Err(msg))
    }
}

impl<'a> Iterator for Sections<'a> {
    type Item = Result<Section<'a>, String>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let at = self.offset;
        let rest = self.data.get(at..).unwrap_or_default();
        if rest.is_empty() {
            self.done = true;
            return None;
        }
        if rest.len() < HEADER_LEN {
            // Real files sometimes carry a few bytes of padding with no
            // end-of-file header; that is fine. A cut-off header is not.
            let k = rest.len().min(4);
            if rest[..k] == b"ILDA"[..k] {
                return self.fail(format!(
                    "Truncated ILDA header at offset {at}: {} of {HEADER_LEN} bytes",
                    rest.len()
                ));
            }
            self.done = true;
            self.ignored = rest.len();
            return None;
        }
        let hdr = &rest[..HEADER_LEN];
        if &hdr[0..4] != b"ILDA" {
            return self.fail(format!("Invalid ILDA magic at offset {at}"));
        }
        let format = hdr[7];
        let name = &hdr[8..16];
        let records = u16::from_be_bytes([hdr[24], hdr[25]]) as usize;
        if records == 0 {
            self.done = true;
            self.saw_eof = true;
            self.ignored = rest.len() - HEADER_LEN;
            return None;
        }
        let Some((record_len, layout)) = layout(format) else {
            let why = if format == 3 { " (format 3 was never approved, IDTF s. 3.2)" } else { "" };
            return self.fail(format!("Unsupported ILDA format code {format} at offset {at}{why}"));
        };
        let len = records * record_len; // at most 65,535 * 10
        let Some(body) = rest.get(HEADER_LEN..HEADER_LEN + len) else {
            return self.fail(format!(
                "Truncated ILDA section '{}' at offset {at}: {records} records need {len} bytes, only {} left",
                frame_name(name),
                rest.len() - HEADER_LEN
            ));
        };
        self.offset = at + HEADER_LEN + len;
        Some(Ok(Section { layout, name, projector: hdr[30], records, record_len, body }))
    }
}

fn frame_name(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).trim_end_matches('\0').trim().to_string()
}

/// Lit points whose colour index the active palette does not have.
#[derive(Default)]
struct StrayIndices {
    count: usize,
    highest: u8,
}

/// Parse an ILDA binary buffer into its frames, refusing anything malformed
/// or over `limits` before any point is decoded.
pub fn parse_ilda(data: &[u8], limits: &ParseLimits) -> Result<IldaFile, String> {
    if data.len() > limits.max_file_bytes {
        return Err(format!(
            "ILDA file is {} bytes (limit {} bytes)",
            data.len(),
            limits.max_file_bytes
        ));
    }
    if data.is_empty() {
        return Err("ILDA file is empty".to_string());
    }
    if data.len() < HEADER_LEN {
        return Err(format!(
            "ILDA file is only {} bytes, shorter than one {HEADER_LEN}-byte header",
            data.len()
        ));
    }

    // Pass 1: check every header and the limits. No point data is allocated.
    let (mut frames, mut palettes) = (0usize, 0usize);
    for section in Sections::new(data) {
        let s = section?;
        match s.layout {
            Layout::Palette => {
                palettes += 1;
                if !(2..=256).contains(&s.records) {
                    return Err(format!(
                        "Color palette '{}' has {} entries (IDTF allows 2 to 256)",
                        frame_name(s.name),
                        s.records
                    ));
                }
            }
            Layout::Points { .. } => {
                frames += 1;
                if frames > limits.max_frames {
                    return Err(format!("ILDA file has more than {} frames", limits.max_frames));
                }
                if s.records > limits.max_points {
                    return Err(format!(
                        "Frame {frames} has {} points (limit {})",
                        s.records, limits.max_points
                    ));
                }
            }
        }
    }
    if frames == 0 {
        return Err(if palettes > 0 {
            format!("ILDA file contained no frames, only {palettes} color palette(s)")
        } else {
            "ILDA file contained no frames (it starts with the end-of-file header)".to_string()
        });
    }

    // Pass 2: decode.
    let mut out = IldaFile { frames: Vec::with_capacity(frames), warnings: Vec::new() };
    let mut palette_of: HashMap<u8, Vec<[u8; 3]>> = HashMap::new();
    let mut stray = StrayIndices::default();
    let mut sections = Sections::new(data);
    for section in sections.by_ref() {
        let s = section?;
        let (status_at, colour) = match s.layout {
            Layout::Palette => {
                palette_of.insert(s.projector, s.body.as_chunks::<3>().0.to_vec());
                continue;
            }
            Layout::Points { status, colour } => (status, colour),
        };
        let palette = palette_of.get(&s.projector).map_or(&DEFAULT_PALETTE[..], Vec::as_slice);
        let mut points = Vec::with_capacity(s.records);
        for rec in s.body.chunks_exact(s.record_len) {
            points.push(decode_point(rec, status_at, colour, palette, &mut stray));
        }
        out.frames.push(IldaFrame { name: frame_name(s.name), projector: s.projector, points });
    }

    if stray.count > 0 {
        out.warnings.push(format!(
            "{} lit point{} use{} a color index past the end of the active palette (highest {}); drawn blanked",
            stray.count,
            if stray.count == 1 { "" } else { "s" },
            if stray.count == 1 { "s" } else { "" },
            stray.highest
        ));
    }
    if sections.ignored > 0 {
        out.warnings.push(if sections.saw_eof {
            format!("ignored {} byte(s) after the end-of-file header", sections.ignored)
        } else {
            format!("ignored {} trailing byte(s) that are not an ILDA header", sections.ignored)
        });
    }
    Ok(out)
}

fn decode_point(
    rec: &[u8],
    status_at: usize,
    colour: Colour,
    palette: &[[u8; 3]],
    stray: &mut StrayIndices,
) -> LaserPoint {
    let x = (i16::from_be_bytes([rec[0], rec[1]]) as f32 / 32767.0).clamp(-1.0, 1.0);
    let y = (i16::from_be_bytes([rec[2], rec[3]]) as f32 / 32767.0).clamp(-1.0, 1.0);
    let blanked = (rec[status_at] & 0x40) != 0;
    let [r, g, b] = match colour {
        Colour::Bgr(i) => [rec[i + 2], rec[i + 1], rec[i]],
        Colour::Index(i) => match palette.get(rec[i] as usize) {
            Some(&rgb) => rgb,
            None => {
                // Never guess a colour: an index the palette lacks stays dark.
                if !blanked {
                    stray.count += 1;
                    stray.highest = stray.highest.max(rec[i]);
                }
                [0, 0, 0]
            }
        },
    };
    if blanked || (r == 0 && g == 0 && b == 0) {
        LaserPoint::blanked(x, y)
    } else {
        LaserPoint::new(x, y, (r as u16) * 257, (g as u16) * 257, (b as u16) * 257, 65535)
    }
}

/// Write frames as an `.ild` file: Format 5 (2D, true colour), one section per
/// frame in play order, then the end-of-file header.
///
/// An ILDA file has no frame rate and no loop setting, so neither is written.
/// A frame with no points gets one dark point at the centre: a section with 0
/// records would end the file there.
pub fn write_ilda(name: &str, frames: &[Vec<LaserPoint>]) -> Result<Vec<u8>, String> {
    if frames.is_empty() {
        return Err("no frames to write".into());
    }
    let max = usize::from(u16::MAX);
    let total = u16::try_from(frames.len()).map_err(|_| format!("{} frames is over the ILDA limit of {max}", frames.len()))?;
    // Eight printable ASCII bytes, padded with spaces.
    let mut label = [b' '; 8];
    for (slot, c) in label.iter_mut().zip(name.chars()) {
        *slot = if c == ' ' || c.is_ascii_graphic() { c as u8 } else { b'_' };
    }
    let mut out = Vec::with_capacity(frames.iter().map(|f| HEADER_LEN + 8 * f.len().max(1)).sum::<usize>() + HEADER_LEN);
    let header = |out: &mut Vec<u8>, records: u16, frame: u16| {
        out.extend_from_slice(b"ILDA\0\0\0\x05");
        out.extend_from_slice(&label);
        out.extend_from_slice(b"LASRLIVE");
        for v in [records, frame, total] {
            out.extend_from_slice(&v.to_be_bytes());
        }
        out.extend_from_slice(&[0, 0]); // projector 0, reserved
    };
    let dark = [LaserPoint::blanked(0.0, 0.0)];
    for (k, frame) in (0u16..).zip(frames) {
        let points = if frame.is_empty() { &dark[..] } else { frame };
        let records = u16::try_from(points.len())
            .map_err(|_| format!("frame {} has {} points, over the ILDA limit of {max}", k + 1, points.len()))?;
        header(&mut out, records, k);
        for (i, p) in points.iter().enumerate() {
            let placed = p.x.is_finite() && p.y.is_finite();
            for v in [p.x, p.y] {
                // `as` turns NaN into 0; such a point is dark as well.
                out.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_be_bytes());
            }
            let level = |c: u16| ((f32::from(c) / 257.0) * (f32::from(p.intensity) / 65535.0)).round() as u8;
            let bgr = if placed { [p.b, p.g, p.r].map(level) } else { [0; 3] };
            let blanked = if bgr == [0; 3] { 0x40 } else { 0 };
            let last = if i + 1 == points.len() { 0x80 } else { 0 };
            out.push(blanked | last);
            out.extend_from_slice(&bgr);
        }
    }
    header(&mut out, 0, 0);
    Ok(out)
}

/// Operator warning when any frame has more than [`BIG_FRAME_POINTS`]
/// points, or `None`. `frame_points` are the frame sizes in play order; the
/// frame number in the text counts from 1.
pub fn big_frame_warning(frame_points: impl IntoIterator<Item = usize>) -> Option<String> {
    let (mut total, mut big, mut worst, mut worst_at) = (0usize, 0usize, 0usize, 0usize);
    for (i, n) in frame_points.into_iter().enumerate() {
        total += 1;
        if n > BIG_FRAME_POINTS {
            big += 1;
            if n > worst {
                (worst, worst_at) = (n, i + 1);
            }
        }
    }
    (big > 0).then(|| {
        format!(
            "{big} of {total} frame{} over {BIG_FRAME_POINTS} points (largest: frame {worst_at}, {worst} points, \
             at most {:.1} Hz at {} kpps), expect flicker; played as authored, not decimated",
            if total == 1 { "" } else { "s" },
            DEFAULT_MAX_PPS as f32 / worst as f32,
            DEFAULT_MAX_PPS / 1000
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(data: &[u8]) -> Result<IldaFile, String> {
        parse_ilda(data, &ParseLimits::default())
    }

    fn header(format: u8, name: &[u8], records: usize, projector: u8) -> Vec<u8> {
        let mut h = Vec::with_capacity(HEADER_LEN);
        h.extend_from_slice(b"ILDA");
        h.extend_from_slice(&[0, 0, 0, format]);
        let mut n = [0u8; 8];
        let k = name.len().min(8);
        n[..k].copy_from_slice(&name[..k]);
        h.extend_from_slice(&n);
        h.extend_from_slice(b"T182    ");
        h.extend_from_slice(&(records as u16).to_be_bytes());
        h.extend_from_slice(&0u16.to_be_bytes()); // frame or palette number
        h.extend_from_slice(&(if format == 2 { 0u16 } else { 1 }).to_be_bytes());
        h.push(projector);
        h.push(0);
        h
    }

    /// Format 0 or 1 point. Format 0 gets a non-zero Z, which must be ignored.
    fn indexed(format: u8, x: i16, y: i16, status: u8, idx: u8) -> Vec<u8> {
        let mut r = Vec::new();
        r.extend_from_slice(&x.to_be_bytes());
        r.extend_from_slice(&y.to_be_bytes());
        if format == 0 {
            r.extend_from_slice(&(x ^ 0x1234).to_be_bytes());
        }
        r.extend_from_slice(&[status, idx]);
        r
    }

    /// Format 4 or 5 point; `rgb` is written in the file's B, G, R order.
    fn true_colour(format: u8, x: i16, y: i16, z: i16, status: u8, rgb: [u8; 3]) -> Vec<u8> {
        let mut r = Vec::new();
        r.extend_from_slice(&x.to_be_bytes());
        r.extend_from_slice(&y.to_be_bytes());
        if format == 4 {
            r.extend_from_slice(&z.to_be_bytes());
        }
        r.extend_from_slice(&[status, rgb[2], rgb[1], rgb[0]]);
        r
    }

    fn frame(format: u8, name: &[u8], projector: u8, recs: &[Vec<u8>]) -> Vec<u8> {
        let mut f = header(format, name, recs.len(), projector);
        recs.iter().for_each(|r| f.extend_from_slice(r));
        f
    }

    fn palette(projector: u8, entries: &[[u8; 3]]) -> Vec<u8> {
        let mut f = header(2, b"PAL", entries.len(), projector);
        entries.iter().for_each(|e| f.extend_from_slice(e));
        f
    }

    fn eof() -> Vec<u8> {
        header(5, b"", 0, 0)
    }

    fn file(sections: &[Vec<u8>]) -> Vec<u8> {
        sections.concat()
    }

    fn rgb16(p: &LaserPoint) -> [u16; 3] {
        [p.r, p.g, p.b]
    }

    fn scaled(c: [u8; 3]) -> [u16; 3] {
        c.map(|v| v as u16 * 257)
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        fn byte(&mut self) -> u8 {
            self.next() as u8
        }
        fn i16(&mut self) -> i16 {
            self.next() as i16
        }
    }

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

        let parsed = parse(&buf).unwrap();
        let frames = &parsed.frames;
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].name, "TEST");
        assert_eq!(frames[0].points.len(), 2);
        assert!(frames[0].points[0].r > 65000);
        assert!(frames[0].points[0].b < 3000);
        assert_eq!(frames[0].points[1].intensity, 0);
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn writes_format_5_byte_for_byte() {
        let c = |v: u16| v * 257;
        let frames = vec![
            vec![
                LaserPoint::blanked(-1.0, 1.0),
                LaserPoint::new(0.5, -0.5, c(255), c(20), c(10), 65535),
            ],
            vec![LaserPoint::new(0.0, 0.0, c(1), c(2), c(3), 65535)],
        ];
        let mut want = vec![];
        let head = |records: u16, frame: u16| {
            let mut h = b"ILDA\0\0\0\x05EYE LOOPLASRLIVE".to_vec();
            for v in [records, frame, 2] {
                h.extend_from_slice(&v.to_be_bytes());
            }
            h.extend_from_slice(&[0, 0]);
            assert_eq!(h.len(), HEADER_LEN);
            h
        };
        want.extend(head(2, 0));
        want.extend([0x80, 0x01, 0x7f, 0xff, 0x40, 0, 0, 0]); // x -32767, y 32767, blanked
        want.extend([0x40, 0x00, 0xc0, 0x00, 0x80, 10, 20, 255]); // last point, B G R
        want.extend(head(1, 1));
        want.extend([0, 0, 0, 0, 0x80, 3, 2, 1]);
        want.extend(head(0, 0)); // end of file
        assert_eq!(write_ilda("EYE LOOPING", &frames).unwrap(), want);
    }

    #[test]
    fn written_files_read_back_point_for_point() {
        let mut rng = Rng(77);
        let frames: Vec<Vec<LaserPoint>> = (0..40)
            .map(|k| {
                (0..1 + k * 12)
                    .map(|_| {
                        // The clip grid: ten thousandths of the field.
                        let xy = [(); 2].map(|()| (rng.below(20_001) as i32 - 10_000) as f32 / 10_000.0);
                        let rgb = [(); 3].map(|()| u16::from(rng.byte()) * 257);
                        if rng.below(4) == 0 || rgb == [0; 3] {
                            LaserPoint::blanked(xy[0], xy[1])
                        } else {
                            LaserPoint::new(xy[0], xy[1], rgb[0], rgb[1], rgb[2], 65535)
                        }
                    })
                    .collect()
            })
            .collect();
        let back = parse(&write_ilda("trip", &frames).unwrap()).unwrap();
        assert!(back.warnings.is_empty(), "{:?}", back.warnings);
        assert_eq!(back.frames.len(), frames.len());
        let grid = |v: f32| (v * 10_000.0).round() as i32;
        for (a, b) in frames.iter().zip(&back.frames) {
            assert_eq!(a.len(), b.points.len());
            for (p, q) in a.iter().zip(&b.points) {
                assert_eq!((grid(p.x), grid(p.y)), (grid(q.x), grid(q.y)));
                assert_eq!((rgb16(p), p.intensity), (rgb16(q), q.intensity));
            }
        }
    }

    #[test]
    fn an_empty_frame_never_ends_the_file_early() {
        // A header with 0 records means end of file, so later frames would be lost.
        let lit = vec![LaserPoint::new(0.1, 0.1, 65535, 0, 0, 65535)];
        let back = parse(&write_ilda("gap", &[lit.clone(), vec![], lit]).unwrap()).unwrap();
        assert_eq!(back.frames.len(), 3);
        assert_eq!(back.frames[1].points, [LaserPoint::blanked(0.0, 0.0)]);
    }

    #[test]
    fn writing_refuses_what_the_format_cannot_hold_and_keeps_odd_points_safe() {
        assert!(write_ilda("x", &[]).unwrap_err().contains("no frames"));
        let dot = LaserPoint::blanked(0.0, 0.0);
        assert!(write_ilda("x", &[vec![dot; 65_536]]).unwrap_err().contains("65535"));
        assert!(write_ilda("x", &vec![vec![dot]; 65_536]).unwrap_err().contains("65535"));
        let odd = vec![
            LaserPoint::new(f32::NAN, 0.3, 65535, 65535, 65535, 65535), // nowhere: dark
            LaserPoint::new(2.0, -9.0, 65535, 0, 0, 65535),
            LaserPoint::new(0.0, 0.0, 65535, 0, 0, 0), // no intensity: dark
        ];
        let f = &parse(&write_ilda("Auge \u{e9}\n1", &[odd]).unwrap()).unwrap().frames[0];
        assert_eq!(f.name, "Auge __1");
        assert_eq!(f.points[0], LaserPoint::blanked(0.0, (0.3_f32 * 32767.0).round() / 32767.0));
        assert_eq!((f.points[1].x, f.points[1].y), (1.0, -1.0));
        assert_eq!(f.points[2], dot);
    }

    #[test]
    fn format_4_and_5_map_bgr_to_rgb_scaled_to_16_bits() {
        for format in [4u8, 5] {
            let data = file(&[
                frame(format, b"TC", 0, &[
                    true_colour(format, 32767, -32768, 99, 0x00, [200, 100, 50]),
                    true_colour(format, 0, 0, 0, 0x80, [1, 2, 3]), // last-point bit: still lit
                    true_colour(format, 0, 0, 0, 0x40, [255, 255, 255]), // blanking bit wins
                    true_colour(format, 0, 0, 0, 0x00, [0, 0, 0]), // black = blanked
                ]),
                eof(),
            ]);
            let f = &parse(&data).unwrap().frames[0];
            assert_eq!((f.points[0].x, f.points[0].y), (1.0, -1.0), "i16::MIN clamps to -1");
            assert_eq!(rgb16(&f.points[0]), scaled([200, 100, 50]), "format {format}");
            assert_eq!(f.points[0].intensity, 65535);
            assert_eq!(rgb16(&f.points[1]), scaled([1, 2, 3]));
            assert_eq!(f.points[2], LaserPoint::blanked(0.0, 0.0));
            assert_eq!(f.points[3], LaserPoint::blanked(0.0, 0.0));
        }
    }

    #[test]
    fn indexed_file_without_palette_uses_the_idtf_default() {
        // Appendix A anchors: red, yellow, green, cyan, blue, magenta, white.
        let anchors = [
            (0u8, [255, 0, 0]),
            (16, [255, 255, 0]),
            (24, [0, 255, 0]),
            (31, [0, 255, 255]),
            (40, [0, 0, 255]),
            (48, [255, 0, 255]),
            (56, [255, 255, 255]),
            (63, [255, 32, 32]),
        ];
        for format in [0u8, 1] {
            let recs: Vec<Vec<u8>> = anchors.iter().map(|&(i, _)| indexed(format, 100, -100, 0, i)).collect();
            let parsed = parse(&file(&[frame(format, b"IDX", 0, &recs), eof()])).unwrap();
            let f = &parsed.frames[0];
            for (p, &(i, c)) in f.points.iter().zip(&anchors) {
                assert_eq!(rgb16(p), scaled(c), "format {format} index {i}");
                assert_eq!(p.intensity, 65535);
            }
            assert!(parsed.warnings.is_empty());
        }
        // Every one of the 64 default colours is a lit colour.
        assert!(DEFAULT_PALETTE.iter().all(|c| c.iter().any(|&v| v > 0)));
    }

    #[test]
    fn format_0_ignores_z() {
        let mut a = indexed(0, 1000, 2000, 0, 5);
        let mut b = a.clone();
        a[4..6].copy_from_slice(&(-32768i16).to_be_bytes());
        b[4..6].copy_from_slice(&32767i16.to_be_bytes());
        let pa = parse(&frame(0, b"Z", 0, &[a])).unwrap().frames[0].points[0];
        let pb = parse(&frame(0, b"Z", 0, &[b])).unwrap().frames[0].points[0];
        assert_eq!(pa, pb);
        assert_eq!(rgb16(&pa), scaled(DEFAULT_PALETTE[5]));
    }

    #[test]
    fn format_2_palette_is_rgb_and_colours_following_indexed_frames() {
        let pal = [[10, 20, 30], [200, 100, 50], [0, 0, 0]];
        let data = file(&[
            palette(0, &pal),
            frame(1, b"F1", 0, &[
                indexed(1, 0, 0, 0, 0),
                indexed(1, 0, 0, 0, 1),
                indexed(1, 0, 0, 0, 2),    // black entry: blanked
                indexed(1, 0, 0, 0x40, 1), // blanking bit wins over the palette
            ]),
            eof(),
        ]);
        let parsed = parse(&data).unwrap();
        assert_eq!(parsed.frames.len(), 1, "palettes are not frames");
        let p = &parsed.frames[0].points;
        assert_eq!(rgb16(&p[0]), [10 * 257, 20 * 257, 30 * 257], "R, G, B byte order");
        assert_eq!(rgb16(&p[1]), scaled([200, 100, 50]));
        assert_eq!(p[2], LaserPoint::blanked(0.0, 0.0));
        assert_eq!(p[3], LaserPoint::blanked(0.0, 0.0));
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn palette_switch_mid_file_applies_to_the_frames_after_it() {
        let data = file(&[
            frame(0, b"DEFAULT", 0, &[indexed(0, 0, 0, 0, 40)]),
            palette(0, &[[1, 2, 3], [4, 5, 6]]),
            frame(1, b"PAL A", 0, &[indexed(1, 0, 0, 0, 1)]),
            frame(5, b"TRUE", 0, &[true_colour(5, 0, 0, 0, 0, [9, 8, 7])]),
            frame(0, b"PAL A 2", 0, &[indexed(0, 0, 0, 0, 0)]),
            palette(0, &[[100, 110, 120], [130, 140, 150], [160, 170, 180]]),
            frame(1, b"PAL B", 0, &[indexed(1, 0, 0, 0, 1), indexed(1, 0, 0, 0, 2)]),
            eof(),
        ]);
        let f = parse(&data).unwrap().frames;
        let names: Vec<&str> = f.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["DEFAULT", "PAL A", "TRUE", "PAL A 2", "PAL B"]);
        assert_eq!(rgb16(&f[0].points[0]), scaled([0, 0, 255]), "default blue before any palette");
        assert_eq!(rgb16(&f[1].points[0]), scaled([4, 5, 6]));
        assert_eq!(rgb16(&f[2].points[0]), scaled([9, 8, 7]), "true color ignores palettes");
        assert_eq!(rgb16(&f[3].points[0]), scaled([1, 2, 3]), "palette A still active");
        assert_eq!(rgb16(&f[4].points[0]), scaled([130, 140, 150]), "palette B replaced A");
        assert_eq!(rgb16(&f[4].points[1]), scaled([160, 170, 180]));
    }

    #[test]
    fn palettes_and_projector_numbers_are_per_projector() {
        let data = file(&[
            palette(1, &[[7, 7, 7], [8, 8, 8]]),
            frame(1, b"P0", 0, &[indexed(1, 0, 0, 0, 0)]),
            frame(1, b"P1", 1, &[indexed(1, 0, 0, 0, 0)]),
            frame(5, b"P9", 9, &[true_colour(5, 0, 0, 0, 0, [1, 1, 1])]),
        ]);
        let f = parse(&data).unwrap().frames;
        assert_eq!(f.iter().map(|x| x.projector).collect::<Vec<_>>(), [0, 1, 9]);
        assert_eq!(rgb16(&f[0].points[0]), scaled([255, 0, 0]), "projector 0 keeps the default");
        assert_eq!(rgb16(&f[1].points[0]), scaled([7, 7, 7]), "projector 1 uses its palette");
    }

    #[test]
    fn colour_index_past_the_palette_is_blanked_with_a_warning() {
        let data = file(&[
            frame(0, b"DEF", 0, &[indexed(0, 0, 0, 0, 64), indexed(0, 0, 0, 0, 200), indexed(0, 0, 0, 0x40, 250)]),
            palette(0, &[[1, 1, 1], [2, 2, 2]]),
            frame(1, b"PAL", 0, &[indexed(1, 0, 0, 0, 1), indexed(1, 0, 0, 0, 2)]),
        ]);
        let parsed = parse(&data).unwrap();
        let (a, b) = (&parsed.frames[0].points, &parsed.frames[1].points);
        assert!(a.iter().all(|p| p.intensity == 0 && rgb16(p) == [0, 0, 0]));
        assert_eq!(rgb16(&b[0]), scaled([2, 2, 2]));
        assert_eq!(b[1], LaserPoint::blanked(0.0, 0.0));
        assert_eq!(parsed.warnings.len(), 1, "{:?}", parsed.warnings);
        // The already-blanked point with index 250 is not counted.
        assert!(parsed.warnings[0].starts_with("3 lit points"), "{}", parsed.warnings[0]);
        assert!(parsed.warnings[0].contains("highest 200"), "{}", parsed.warnings[0]);
    }

    fn err(data: &[u8]) -> String {
        match parse(data) {
            Ok(f) => panic!("accepted {} frame(s)", f.frames.len()),
            Err(e) => e,
        }
    }

    #[test]
    fn malformed_files_are_refused_with_a_clear_error() {
        let good = frame(5, b"OK", 0, &[true_colour(5, 0, 0, 0, 0, [255, 0, 0])]);

        assert!(err(b"").contains("empty"));
        assert!(err(b"NOPE").contains("shorter than one 32-byte header"));
        assert!(err(&b"ILDA\0\0\0\x05"[..]).contains("shorter than one 32-byte header"));

        // Wrong magic, first and mid-file.
        let mut bad = good.clone();
        bad[0] = b'X';
        assert!(err(&bad).contains("Invalid ILDA magic at offset 0"));
        let mut junk = good.clone();
        junk.extend_from_slice(&[b'J'; 40]);
        assert!(err(&junk).contains(&format!("Invalid ILDA magic at offset {}", good.len())));

        // Unknown formats, including the never-approved format 3.
        for code in [3u8, 6, 7, 255] {
            let e = err(&file(&[header(code, b"X", 1, 0), vec![0; 16]]));
            assert!(e.contains(&format!("Unsupported ILDA format code {code}")), "{e}");
        }
        assert!(err(&header(3, b"X", 1, 0)).contains("never approved"));

        // Record counts that overrun the buffer, for every format.
        for code in [0u8, 1, 2, 4, 5] {
            let mut f = header(code, b"SHORT", 3, 0);
            f.extend_from_slice(&[0; 7]);
            assert!(err(&f).contains("Truncated ILDA section 'SHORT'"), "format {code}");
        }
        let mut huge = header(5, b"HUGE", 65_535, 0);
        huge.extend_from_slice(&[0; 64]);
        assert!(err(&huge).contains("65535 records need 524280 bytes"));

        // A header cut short after a good frame.
        let mut cut = good.clone();
        cut.extend_from_slice(b"ILDA\0\0\0\x05TR");
        assert!(err(&cut).contains("Truncated ILDA header"));
        let mut cut = good.clone();
        cut.extend_from_slice(b"IL");
        assert!(err(&cut).contains("Truncated ILDA header"));

        // Zero-length frames: an end-of-file header first, or palettes only.
        assert!(err(&eof()).contains("no frames"));
        assert!(err(&file(&[eof(), good.clone()])).contains("no frames"));
        assert!(err(&file(&[palette(0, &[[1, 2, 3], [4, 5, 6]]), eof()])).contains("only 1 color palette"));

        // Palette sizes outside IDTF s. 4.2.6 (2 to 256 entries).
        assert!(err(&file(&[palette(0, &[[1, 2, 3]]), good.clone()])).contains("has 1 entries"));
        assert!(err(&file(&[palette(0, &[[9, 9, 9]; 257]), good.clone()])).contains("has 257 entries"));
        assert!(parse(&file(&[palette(0, &[[9, 9, 9]; 256]), good.clone()])).is_ok());

        // A malformed tail refuses the whole file, before decoding the frames ahead of it.
        let mut tail = file(&[good.clone(), good.clone()]);
        tail.extend(header(3, b"BAD", 1, 0));
        assert!(err(&tail).contains("format code 3"));
    }

    #[test]
    fn harmless_trailing_bytes_load_with_a_warning() {
        let good = frame(5, b"OK", 0, &[true_colour(5, 0, 0, 0, 0, [255, 0, 0])]);
        let padded = file(&[good.clone(), vec![0; 7]]);
        let p = parse(&padded).unwrap();
        assert_eq!(p.frames.len(), 1);
        assert_eq!(p.warnings, ["ignored 7 trailing byte(s) that are not an ILDA header"]);

        let after_eof = file(&[good.clone(), eof(), good.clone()]);
        let p = parse(&after_eof).unwrap();
        assert_eq!(p.frames.len(), 1, "nothing after the end-of-file header is read");
        assert_eq!(p.warnings, [format!("ignored {} byte(s) after the end-of-file header", good.len())]);

        // No end-of-file header at all is fine and silent.
        assert!(parse(&good).unwrap().warnings.is_empty());
    }

    #[test]
    fn parse_limits_refuse_oversize_input() {
        let one = |name: &[u8], n: usize| {
            frame(5, name, 0, &vec![true_colour(5, 0, 0, 0, 0, [255, 255, 255]); n])
        };
        let three = file(&[palette(0, &[[1, 1, 1], [2, 2, 2]]), one(b"A", 4), one(b"B", 8), one(b"C", 2)]);
        let limits = ParseLimits { max_frames: 3, max_points: 8, max_file_bytes: three.len() };
        assert_eq!(parse_ilda(&three, &limits).unwrap().frames.len(), 3, "exactly at every limit");

        let e = parse_ilda(&three, &ParseLimits { max_file_bytes: three.len() - 1, ..limits }).unwrap_err();
        assert_eq!(e, format!("ILDA file is {} bytes (limit {} bytes)", three.len(), three.len() - 1));
        let e = parse_ilda(&three, &ParseLimits { max_frames: 2, ..limits }).unwrap_err();
        assert_eq!(e, "ILDA file has more than 2 frames", "palettes do not count as frames");
        let e = parse_ilda(&three, &ParseLimits { max_points: 7, ..limits }).unwrap_err();
        assert_eq!(e, "Frame 2 has 8 points (limit 7)");

        // The defaults are the clip player's caps.
        let d = ParseLimits::default();
        assert_eq!(d.max_frames, crate::clip::MAX_CLIP_FRAMES);
        assert_eq!(d.max_points, crate::clip::MAX_FRAME_POINTS);
        assert_eq!(d.max_file_bytes, MAX_ILDA_FILE_BYTES);
        let many: Vec<Vec<u8>> = (0..=d.max_frames).map(|_| one(b"F", 1)).collect();
        assert!(err(&file(&many)).contains("more than 5000 frames"));
        assert!(err(&one(b"BIG", d.max_points + 1)).contains("has 8001 points (limit 8000)"));
        let mut over = one(b"F", 1);
        over.resize(MAX_ILDA_FILE_BYTES + 1, 0);
        assert!(err(&over).contains("limit 8388608 bytes"));
    }

    #[test]
    fn big_frame_warning_names_the_largest_frame_and_its_refresh_rate() {
        assert_eq!(big_frame_warning([BIG_FRAME_POINTS, 500, 1]), None);
        assert_eq!(big_frame_warning([]), None);
        let w = big_frame_warning([10, 1_001, 1_250, 400]).unwrap();
        assert!(w.starts_with("2 of 4 frames over 1000 points"), "{w}");
        assert!(w.contains("frame 3, 1250 points, at most 20.0 Hz at 25 kpps"), "{w}");
        assert!(w.contains("not decimated"), "{w}");
        let w = big_frame_warning([2_500]).unwrap();
        assert!(w.starts_with("1 of 1 frame over") && w.contains("10.0 Hz"), "{w}");
    }

    #[test]
    fn random_and_mutated_input_never_panics() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let tight = ParseLimits { max_frames: 3, max_points: 6, max_file_bytes: 400 };
        let check = |data: &[u8]| {
            let _ = parse(data);
            let _ = parse_ilda(data, &tight);
        };

        // Pure noise, half of it with the magic.
        for i in 0..4_000 {
            let mut buf: Vec<u8> = (0..rng.below(300)).map(|_| rng.byte()).collect();
            if i % 2 == 0 && buf.len() >= 4 {
                buf[..4].copy_from_slice(b"ILDA");
            }
            check(&buf);
        }

        // Plausible section chains: any format code, small record counts,
        // bodies a little short, exact or a little long.
        for _ in 0..4_000 {
            let mut buf = Vec::new();
            for _ in 0..1 + rng.below(5) {
                let format = [0u8, 1, 2, 3, 4, 5, 6, rng.byte()][rng.below(8)];
                let records = rng.below(12);
                buf.extend(header(format, b"FZ", records, rng.byte()));
                let size = layout(format).map_or(8, |(n, _)| n) * records;
                let len = (size + rng.below(5)).saturating_sub(rng.below(5));
                buf.extend((0..len).map(|_| rng.byte()));
            }
            check(&buf);
        }

        // Every truncation, and random byte flips, of a valid mixed file.
        let good = file(&[
            palette(0, &[[1, 2, 3], [4, 5, 6], [7, 8, 9]]),
            frame(0, b"A", 0, &[indexed(0, 1, 2, 0, 1), indexed(0, 3, 4, 0, 2)]),
            frame(1, b"B", 1, &[indexed(1, 5, 6, 0, 0), indexed(1, 7, 8, 0x40, 60)]),
            frame(4, b"C", 0, &[true_colour(4, 9, 9, 9, 0, [1, 2, 3])]),
            frame(5, b"D", 2, &[true_colour(5, 9, 9, 0, 0, [4, 5, 6]), true_colour(5, 0, 0, 0, 0x80, [7, 8, 9])]),
            eof(),
        ]);
        assert_eq!(parse(&good).unwrap().frames.len(), 4);
        for cut in 0..good.len() {
            check(&good[..cut]);
        }
        for _ in 0..4_000 {
            let mut m = good.clone();
            for _ in 0..1 + rng.below(4) {
                let at = rng.below(m.len());
                m[at] = rng.byte();
            }
            check(&m);
        }
    }

    /// `parse_ilda` and `default_palette` exactly as they were on main at
    /// f1f3997, before T182. Only the indentation differs. Used as the golden
    /// reference: true-colour files must decode bit for bit the same.
    mod main_f1f3997 {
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
    }

    fn bits(p: &LaserPoint) -> (u32, u32, u16, u16, u16, u16) {
        (p.x.to_bits(), p.y.to_bits(), p.r, p.g, p.b, p.intensity)
    }

    /// Compares names and every point bit for bit (`colours`), or only names,
    /// counts and coordinates (indexed files, whose colours changed on purpose).
    fn assert_matches_main(data: &[u8], colours: bool) {
        let old = main_f1f3997::parse_ilda(data).expect("main accepts the fixture");
        let new = parse(data).expect("T182 accepts the fixture");
        assert_eq!(old.len(), new.frames.len());
        for (a, b) in old.iter().zip(&new.frames) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.points.len(), b.points.len());
            for (p, q) in a.points.iter().zip(&b.points) {
                if colours {
                    assert_eq!(bits(p), bits(q));
                } else {
                    assert_eq!((p.x.to_bits(), p.y.to_bits()), (q.x.to_bits(), q.y.to_bits()));
                }
            }
        }
    }

    /// The clip player's test fixture (clip.rs `ilda()`): Format 5 frames.
    fn clip_fixture(frames: &[usize]) -> Vec<u8> {
        let mut buf = Vec::new();
        for (fi, &n) in frames.iter().enumerate() {
            buf.extend_from_slice(b"ILDA");
            buf.extend_from_slice(&[0, 0, 0, 5]);
            buf.extend_from_slice(b"CLIP    ");
            buf.extend_from_slice(b"TEST    ");
            buf.extend_from_slice(&(n as u16).to_be_bytes());
            buf.extend_from_slice(&(fi as u16).to_be_bytes());
            buf.extend_from_slice(&(frames.len() as u16).to_be_bytes());
            buf.extend_from_slice(&[0, 0]);
            for i in 0..n {
                buf.extend_from_slice(&((i % 300) as i16 * 100 + fi as i16).to_be_bytes());
                buf.extend_from_slice(&0i16.to_be_bytes());
                buf.extend_from_slice(&[0x00, 255, 0, 0]);
            }
        }
        buf.extend_from_slice(b"ILDA");
        buf.extend_from_slice(&[0, 0, 0, 5]);
        buf.extend_from_slice(&[0u8; 24]);
        buf
    }

    fn random_file(rng: &mut Rng, formats: &[u8]) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut frames = 0;
        while frames == 0 {
            for _ in 0..1 + rng.below(5) {
                if rng.below(5) == 0 {
                    let entries: Vec<[u8; 3]> =
                        (0..2 + rng.below(255)).map(|_| [rng.byte(), rng.byte(), rng.byte()]).collect();
                    buf.extend(palette(0, &entries)); // projector 0, where every frame below can see it
                    continue;
                }
                frames += 1;
                let format = formats[rng.below(formats.len())];
                let name: Vec<u8> = (0..rng.below(9)).map(|_| rng.byte()).collect();
                let recs: Vec<Vec<u8>> = (0..1 + rng.below(200))
                    .map(|_| {
                        let status = [0x00, 0x40, 0x80, 0xC0, rng.byte()][rng.below(5)];
                        let (x, y, z) = (rng.i16(), rng.i16(), rng.i16());
                        if format >= 4 {
                            let rgb = if rng.below(5) == 0 { [0, 0, 0] } else { [rng.byte(), rng.byte(), rng.byte()] };
                            true_colour(format, x, y, z, status, rgb)
                        } else {
                            indexed(format, x, y, status, rng.byte())
                        }
                    })
                    .collect();
                buf.extend(frame(format, &name, rng.byte(), &recs));
            }
        }
        match rng.below(4) {
            0 => {}
            1 => buf.extend(eof()),
            2 => buf.extend(vec![0; 1 + rng.below(31)]), // padding, no end-of-file header
            _ => {
                buf.extend(eof());
                buf.extend((0..rng.below(64)).map(|_| rng.byte()));
            }
        }
        buf
    }

    #[test]
    fn true_colour_output_is_bit_identical_to_main() {
        // The fixtures already in the repo.
        let mut existing = Vec::new();
        existing.extend_from_slice(b"ILDA\0\0\0\x05TEST    CO      \0\x02\0\0\0\x01\0\0");
        existing.extend_from_slice(&[0x40, 0x00, 0xC0, 0x00, 0x00, 10, 20, 255]);
        existing.extend_from_slice(&[0, 0, 0, 0, 0x40, 255, 255, 255]);
        assert_matches_main(&existing, true);
        let clip_cases: [&[usize]; 5] = [&[3, 4, 5], &[1], &[2], &[1_200, 10], &[crate::clip::MAX_FRAME_POINTS]];
        for frames in clip_cases {
            assert_matches_main(&clip_fixture(frames), true);
        }
        // Random Format 4/5 files, with palettes mixed in (main skipped them).
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        for _ in 0..500 {
            assert_matches_main(&random_file(&mut rng, &[4, 5]), true);
        }
        // Indexed files: colours change on purpose, geometry and counts do not.
        for _ in 0..300 {
            assert_matches_main(&random_file(&mut rng, &[0, 1, 4, 5]), false);
        }
    }
}
