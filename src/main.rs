mod patterns;
mod probe;
mod safety;
mod server;
mod usb_output;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "lasercube-control", about = "Safety-first control & simulator for LaserCube Gen 1 USB")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Read-only USB hardware probe (firmware, max rate, ring buffer; NEVER enables output)
    ProbeInfo,
    /// Launch local web operator UI and safety simulator (boots DISARMED)
    Serve {
        /// Localhost port for the operator UI
        #[arg(long, default_value_t = 8765)]
        port: u16,
        /// Allow USB output mode (still boots DISARMED and requires two-step arming)
        #[arg(long, default_value_t = false)]
        allow_usb: bool,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let cli = Cli::parse();

    match cli.command {
        Command::ProbeInfo => probe::run_probe_info(),
        Command::Serve { port, allow_usb } => server::run_server(port, allow_usb),
    }
}
