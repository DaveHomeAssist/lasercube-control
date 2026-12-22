//! Dedicated stdin RGB -> stdout preview process. No AppState, transport or show.
use lasercube_control::video_trace::{Recipe, Trace};
use std::io::{self, BufRead, Read, Write};
fn main() -> io::Result<()> {
    let mut source = io::stdin().lock();
    let mut header = String::new();
    source.by_ref().take(1024).read_line(&mut header)?;
    let r: Recipe = serde_json::from_str(&header)?;
    if !r.valid() || !r.is_v1() {
        return Err(io::Error::other("invalid recipe"));
    }
    let mut bytes = vec![0; r.frame_bytes()];
    let mut state = Trace::default();
    let mut out = io::stdout().lock();
    while !source.fill_buf()?.is_empty() {
        source.read_exact(&mut bytes)?;
        writeln!(out, "{}", serde_json::to_string(&state.frame(&r, &bytes, None))?)?;
        out.flush()?;
    }
    Ok(())
}
