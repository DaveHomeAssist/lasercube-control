mod burn;
mod cues;
mod events;
// The .ild parser is tested but not yet wired into the Show Mode player.
#[cfg_attr(not(test), allow(dead_code))]
mod ilda;
mod osc;
mod osc_feedback;
mod patterns;
mod probe;
mod safety;
mod server;
mod svg_path;
mod usb_output;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "lasercube-control", about = "Safety-first v1 operator console and offline simulator for LaserCube Gen 1 USB")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Strictly read-only Interface 0 USB probe (firmware, max rate, ring buffer; zero mutations)
    ProbeInfo,
    /// Launch local viewport-locked operator UI, simulator, and OSC receiver (boots DISARMED)
    Serve {
        /// Localhost HTTP port for the operator UI
        #[arg(long, default_value_t = 8765)]
        port: u16,
        /// UDP port for OSC receiver (/lasercube/cue/<n>, /blackout, /dimmer, /mode)
        #[arg(long, default_value_t = 9000)]
        osc_port: u16,
        /// Allow USB output mode (still boots DISARMED and requires ARM -> LASER ON)
        #[arg(long, default_value_t = false)]
        allow_usb: bool,
        /// Send read-only OSC status feedback (state, mode, cue, dimmer, watchdog) to HOST:PORT,
        /// e.g. Companion's Generic OSC feedback port. Repeat for several targets. Off unless given.
        #[arg(long = "osc-feedback", value_name = "HOST:PORT")]
        osc_feedback: Vec<String>,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let cli = Cli::parse();

    match cli.command {
        Command::ProbeInfo => probe::run_probe_info(),
        Command::Serve {
            port,
            osc_port,
            allow_usb,
            osc_feedback,
        } => server::run_server(port, osc_port, allow_usb, &osc_feedback),
    }
}
