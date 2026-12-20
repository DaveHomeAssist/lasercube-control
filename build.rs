use std::process::Command;
fn main() {
    println!("cargo:rerun-if-env-changed=LASER_LIVE_REVISION");
    let revision = std::env::var("LASER_LIVE_REVISION").unwrap_or_else(|_| {
        let git = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        };
        for name in ["HEAD", "index"] {
            if let Some(p) = git(&["rev-parse", "--git-path", name]) {
                println!("cargo:rerun-if-changed={p}");
            }
        }
        for p in ["src", "shell/src", "Cargo.toml", "Cargo.lock", "build.rs"] {
            println!("cargo:rerun-if-changed={p}");
        }
        let id = git(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_else(|| "unversioned".into());
        let status = git(&[
            "status",
            "--porcelain",
            "--",
            "src",
            "shell/src",
            "Cargo.toml",
            "Cargo.lock",
            "build.rs",
        ]);
        if status.as_deref() == Some("") {
            id
        } else {
            format!("{id}-dev")
        }
    });
    println!("cargo:rustc-env=LL_BUILD={revision}");
}
