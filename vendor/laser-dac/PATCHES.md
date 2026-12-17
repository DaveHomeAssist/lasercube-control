# Local patch of `laser-dac` 0.14.2 (T159)

This directory is the crates.io package `laser-dac` 0.14.2 (MIT, upstream
<https://github.com/ModulaserApp/laser-dac-rs>, package commit in
`.cargo_vcs_info.json`), used through `[patch.crates-io]` in our `Cargo.toml`.
Only what the library build needs is kept: `src/`, `Cargo.toml`,
`Cargo.toml.orig`, `README.md`, `.cargo_vcs_info.json`. The package's examples,
tests, benches and udev rules are left out; their target entries are still in
`Cargo.toml` and are never built for a dependency.

## Why

Stock 0.14.2 writes LaserCube USB sample data with
`write_bulk(ENDPOINT_DATA_OUT, data, DATA_TIMEOUT)` and
`DATA_TIMEOUT = Duration::ZERO`, which libusb treats as "wait forever". A cube
that stops accepting data (NAKs without leaving the bus) wedges the writer
thread for good: our fault handling never runs and the session is never classed
as faulted (T153 watch item). The code that sets the bound cannot be reached
from outside the crate (`Stream`'s handle is private, and `Stream::open` only
builds the concrete `rusb` handle), so this needs a patch, not a wrapper.

## What changed

Only `src/protocols/lasercube_usb/dac/stream.rs`, plus a `[lints]` table at the
end of `Cargo.toml`:

1. `Stream::set_data_timeout(Duration)` / `Stream::data_timeout()`: a bound on
   every data-endpoint transfer. The default stays `Duration::ZERO` (upstream
   behaviour); `src/usb_output.rs` sets it on open and before every write.
2. A transfer that libusb timed out after part of it was accepted (rusb returns
   it as a short count) is reported as `Usb(Timeout)`, not `Usb(Io)`, so a
   stalled cube is not read as a pulled cable. Same change as upstream PR #50.
3. Two unit tests in that file cover 1 and 2 (the short-write test is renamed
   as upstream did).
4. `[lints.rust] warnings = "allow"`: a path dependency is not lint-capped like
   a registry crate, and upstream's own `dead_code` warning would break our
   zero-warning build.

The policy (500 ms floor, `4 x (ring + packet) / rate`, slowest rate since the
last ring clear) lives in our code, `usb_output::data_write_timeout` and
`DataWriteBound`, from LASERBOT's T160 note
(`docs/research/gen1-host-stop-midstream-and-write-timeout.md`).

Check the patch is still only this:

```
diff -ru ~/.cargo/registry/src/index.crates.io-*/laser-dac-0.14.2/src vendor/laser-dac/src
```

## When to drop it

Upstream fixed the same bug in PR #50 (merged 2026-12-16, `1a3eaf8`, not yet
released after 0.14.2). It computes the bound inside the crate as
`2 x (ring + transfer) / slowest rate + 1 s` (about 1.07 s at 25 kpps, 2.66 s
at 1 kpps) and has no setter. When a release with PR #50 ships:

- Moving to it as-is (drop the `[patch]` and this directory) stops compiling at
  our `set_data_timeout` calls in `src/usb_output.rs`. That is on purpose: the
  choice is then explicit. Removing those calls keeps every guarantee except
  the 500 ms detection at show rates, which becomes about 1.07 s (T160 explains
  why it prefers 500 ms: it leaves room in the 1.5 s budget for the
  `SET_OUTPUT(0)` round trip).
- Keeping 500 ms means re-vendoring the new release with the same setter (or
  upstream's constants changed) and offering the setter upstream as an opt-in
  PR, as T90 Route A plans for the network patch.

Either way, rerun `cargo test` (the T159 tests in `src/usb_output.rs`) and
`python3 -I tools/licenses/check_notices.py --check`.

## Licence

MIT, see `LICENSE` in this directory.
