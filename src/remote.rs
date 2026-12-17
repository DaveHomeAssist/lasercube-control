//! Opt-in remote control over Tailscale (`serve --remote-listen ADDR:PORT`).
//!
//! The local operator listener on 127.0.0.1 is unchanged. Remote mode adds a
//! second listener on one Tailscale address with its own guard (see
//! `check_remote_request` in `server.rs`):
//!
//! - the listen address and every client must be in 100.64.0.0/10, the
//!   Tailscale address range; any other client is refused;
//! - every request needs `Authorization: Bearer <token>` (401 otherwise),
//!   except the panic stops `POST /api/disarm` and `POST /api/blackout`, which
//!   are always accepted;
//! - a request that carries an `Origin` other than this listener's own is
//!   refused, so browser CSRF protection does not weaken, and POSTs must be JSON.
//!
//! The token lives in a file (`--remote-token-file`). If the file is missing it
//! is created with 32 random bytes from the OS. The token itself is never logged
//! or printed: only the file path is.

use std::fmt::Write as _;
use std::fs;
use std::io::{ErrorKind, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

/// Shortest token accepted from a token file, in characters.
pub const MIN_TOKEN_LEN: usize = 32;

/// `--remote-listen` and `--remote-token-file` as given on the command line.
pub struct RemoteArgs {
    pub listen: String,
    pub token_file: PathBuf,
}

/// Validated remote-control settings.
///
/// Holds the token, so it deliberately has no `Debug` impl.
pub struct RemoteConfig {
    pub listen: SocketAddr,
    pub token_file: PathBuf,
    /// True if this start created the token file.
    pub token_created: bool,
    token: String,
}

impl RemoteConfig {
    /// Validate the listen address, then load the token (creating it if missing).
    pub fn load(args: &RemoteArgs) -> Result<Self, String> {
        let listen = parse_listen(&args.listen)?;
        let (token, token_created) = load_or_create_token(&args.token_file)?;
        Ok(Self {
            listen,
            token_file: args.token_file.clone(),
            token_created,
            token,
        })
    }

    #[cfg(test)]
    pub fn for_test(listen: &str, token: &str) -> Self {
        Self {
            listen: listen.parse().unwrap(),
            token_file: PathBuf::new(),
            token_created: false,
            token: token.to_string(),
        }
    }

    /// The only `Origin` a remote request may carry (none is fine too).
    pub fn origin(&self) -> String {
        format!("http://{}", self.listen)
    }

    /// True if `authorization` is `Bearer <this token>`. Compares in constant time.
    pub fn authorized(&self, authorization: Option<&str>) -> bool {
        authorization
            .and_then(bearer_token)
            .is_some_and(|t| constant_time_eq(t.as_bytes(), self.token.as_bytes()))
    }
}

/// True for Tailscale's IPv4 range 100.64.0.0/10 (also as an IPv4-mapped IPv6 address).
pub fn is_tailnet(ip: IpAddr) -> bool {
    let v4 = match ip {
        IpAddr::V4(v4) => v4,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4,
            None => return false,
        },
    };
    let [a, b, _, _] = v4.octets();
    a == 100 && (b & 0b1100_0000) == 0b0100_0000
}

/// Parse `--remote-listen`: an IPv4 Tailscale address and a non-zero port.
///
/// `0.0.0.0`, localhost and LAN addresses are refused: remote control is only
/// ever offered on the tailnet.
pub fn parse_listen(raw: &str) -> Result<SocketAddr, String> {
    let addr: SocketAddr = raw.trim().parse().map_err(|_| {
        format!("--remote-listen {raw:?} must be IP:PORT, e.g. 100.123.118.113:8765 (no scheme, no host name)")
    })?;
    if addr.port() == 0 {
        return Err(format!("--remote-listen {raw:?}: the port must not be 0"));
    }
    if !(addr.is_ipv4() && is_tailnet(addr.ip())) {
        return Err(format!(
            "--remote-listen {raw:?}: the address must be this machine's Tailscale IPv4 address \
             (100.64.0.0/10; see `tailscale ip -4`). 0.0.0.0, localhost and LAN addresses are refused."
        ));
    }
    Ok(addr)
}

/// Read the token from `path`, or create the file with a new random token if it
/// does not exist. Returns the token and whether the file was created.
pub fn load_or_create_token(path: &Path) -> Result<(String, bool), String> {
    let ctx = |e: &dyn std::fmt::Display| format!("--remote-token-file {}: {e}", path.display());
    match fs::read(path) {
        Ok(bytes) => parse_token(&bytes).map(|t| (t, false)).map_err(|e| ctx(&e)),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let token = new_token().map_err(|e| ctx(&e))?;
            write_token_file(path, &token).map_err(|e| ctx(&e))?;
            Ok((token, true))
        }
        Err(e) => Err(ctx(&e)),
    }
}

/// The token in a token file: one line of printable ASCII, at least
/// [`MIN_TOKEN_LEN`] characters. Accepts UTF-8 (with or without a BOM) and
/// UTF-16LE with a BOM, which is what Windows PowerShell's `>` writes.
fn parse_token(bytes: &[u8]) -> Result<String, String> {
    let text = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        // Pairs of bytes (zip, not `as_chunks`, so older toolchains build it too).
        let units: Vec<u16> = rest
            .iter()
            .step_by(2)
            .zip(rest.iter().skip(1).step_by(2))
            .map(|(&lo, &hi)| u16::from_le_bytes([lo, hi]))
            .collect();
        String::from_utf16(&units).map_err(|_| "the file is not valid UTF-16 text".to_string())?
    } else {
        let s = std::str::from_utf8(bytes).map_err(|_| "the file is not valid UTF-8 text".to_string())?;
        s.strip_prefix('\u{feff}').unwrap_or(s).to_string()
    };
    let token = text.trim();
    if token.len() < MIN_TOKEN_LEN {
        return Err(format!(
            "the token must be at least {MIN_TOKEN_LEN} characters (delete the file to have a new one generated)"
        ));
    }
    if !token.chars().all(|c| c.is_ascii_graphic()) {
        return Err("the token must be one line of printable ASCII with no spaces".to_string());
    }
    Ok(token.to_string())
}

/// 32 random bytes from the OS, hex encoded (64 characters).
fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("no OS randomness for a new token: {e}"))?;
    let mut hex = String::with_capacity(64);
    for b in bytes {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

/// Create the token file (never overwrites; owner-only on Unix).
fn write_token_file(path: &Path, token: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(token.as_bytes())?;
    f.write_all(b"\n")?;
    f.sync_all()
}

/// The credentials of an `Authorization: Bearer <token>` header value.
fn bearer_token(header: &str) -> Option<&str> {
    let (scheme, rest) = header.trim().split_once(' ')?;
    let token = rest.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_path(name: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lc-remote-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir.join(name)
    }

    #[test]
    fn tailnet_range_is_100_64_slash_10() {
        for ok in ["100.64.0.0", "100.100.121.19", "100.123.118.113", "100.127.255.255", "::ffff:100.100.121.19"] {
            assert!(is_tailnet(ok.parse().unwrap()), "{ok}");
        }
        for bad in ["100.63.255.255", "100.128.0.0", "127.0.0.1", "192.168.1.20", "10.0.0.5", "0.0.0.0", "::1", "fd7a:115c:a1e0::1"] {
            assert!(!is_tailnet(bad.parse().unwrap()), "{bad}");
        }
    }

    #[test]
    fn listen_address_must_be_a_tailnet_ipv4_address() {
        assert_eq!(
            parse_listen(" 100.123.118.113:8765 ").unwrap(),
            "100.123.118.113:8765".parse::<SocketAddr>().unwrap()
        );
        for bad in [
            "0.0.0.0:8765",
            "127.0.0.1:8765",
            "192.168.1.20:8765",
            "100.123.118.113",
            "100.123.118.113:0",
            "http://100.123.118.113:8765",
            "desktop-oauru90:8765",
            "[::ffff:100.123.118.113]:8765",
            "",
        ] {
            assert!(parse_listen(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn missing_token_file_is_created_once_and_then_reused() {
        let path = temp_path("sub/remote-token");
        let (token, created) = load_or_create_token(&path).unwrap();
        assert!(created);
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "token file must be owner-only");
        }
        let (again, created) = load_or_create_token(&path).unwrap();
        assert!(!created);
        assert_eq!(again, token);
        // Two generated tokens differ.
        let (other, _) = load_or_create_token(&temp_path("remote-token")).unwrap();
        assert_ne!(other, token);
    }

    #[test]
    fn token_files_written_on_windows_are_read() {
        let token = "0123456789abcdef0123456789abcdef";
        assert_eq!(parse_token(format!("{token}\r\n").as_bytes()).unwrap(), token);
        assert_eq!(parse_token(format!("\u{feff}{token}").as_bytes()).unwrap(), token);
        let mut utf16 = vec![0xFF, 0xFE];
        for u in format!("{token}\r\n").encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(parse_token(&utf16).unwrap(), token);
    }

    #[test]
    fn weak_or_malformed_tokens_are_refused_and_never_echoed() {
        for bad in ["", "   \n", "short"] {
            let err = parse_token(bad.as_bytes()).unwrap_err();
            assert!(err.contains("at least"), "{bad:?}: {err}");
        }
        let err = parse_token(b"0123456789abcdef 0123456789abcdef0").unwrap_err();
        assert!(err.contains("printable ASCII"), "{err}");
        assert!(!err.contains("0123456789abcdef"), "an error must never echo the token: {err}");
        let path = temp_path("remote-token");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "too-short").unwrap();
        let err = load_or_create_token(&path).unwrap_err();
        assert!(err.contains("at least"), "{err}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "too-short", "an invalid file is never overwritten");
    }

    #[test]
    fn bearer_header_must_match_exactly() {
        let cfg = RemoteConfig::for_test("100.123.118.113:8765", "0123456789abcdef0123456789abcdef");
        assert!(cfg.authorized(Some("Bearer 0123456789abcdef0123456789abcdef")));
        assert!(cfg.authorized(Some("bearer  0123456789abcdef0123456789abcdef ")));
        for bad in [
            None,
            Some(""),
            Some("Bearer"),
            Some("Bearer "),
            Some("0123456789abcdef0123456789abcdef"),
            Some("Basic 0123456789abcdef0123456789abcdef"),
            Some("Bearer 0123456789abcdef0123456789abcdeF"),
            Some("Bearer 0123456789abcdef0123456789abcde"),
            Some("Bearer 0123456789abcdef0123456789abcdef0"),
        ] {
            assert!(!cfg.authorized(bad), "{bad:?}");
        }
        assert_eq!(cfg.origin(), "http://100.123.118.113:8765");
    }
}
