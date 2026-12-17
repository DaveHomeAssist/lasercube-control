mod burn;
mod clip;
mod cues;
mod events;
mod ilda;
mod live;
mod osc;
mod osc_feedback;
mod patterns;
mod probe;
mod remote;
mod safety;
mod server;
mod svg_path;
mod usb_output;
mod walkthrough;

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
        /// Simulator only: also accept this HOST:PORT in the Host/Origin guard, e.g. a Windows
        /// port-forward address. Repeatable. Refused at startup together with --allow-usb.
        /// The firewall stays the real boundary: Host/Origin checks do not stop non-browser clients.
        #[arg(long = "allow-host", value_name = "HOST:PORT")]
        allow_host: Vec<String>,
        /// Remote control: also listen on this Tailscale address (100.64.0.0/10), e.g.
        /// 100.123.118.113:8765. Remote requests need `Authorization: Bearer <token>`, except
        /// POST /api/disarm and /api/blackout; clients outside 100.64.0.0/10 are refused. Works
        /// with --allow-usb. The 127.0.0.1 listener is unchanged. Off unless given.
        #[arg(long = "remote-listen", value_name = "ADDR:PORT", requires = "remote_token_file")]
        remote_listen: Option<String>,
        /// Bearer token file for --remote-listen. Created with a new random token if missing.
        /// The token is never logged or printed.
        #[arg(long = "remote-token-file", value_name = "PATH", requires = "remote_listen")]
        remote_token_file: Option<std::path::PathBuf>,
    },
    /// Guided operator walkthroughs from step files (DRY RUN unless --live; see tools/walkthrough/)
    Walkthrough {
        #[command(subcommand)]
        cmd: walkthrough::WalkCmd,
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
            allow_host,
            remote_listen,
            remote_token_file,
        } => {
            let remote = remote_listen
                .zip(remote_token_file)
                .map(|(listen, token_file)| remote::RemoteArgs { listen, token_file });
            server::run_server(port, osc_port, allow_usb, &osc_feedback, &allow_host, remote.as_ref())
        }
        Command::Walkthrough { cmd } => std::process::exit(walkthrough::run_cli(cmd)),
    }
}
