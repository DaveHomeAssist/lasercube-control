#!/usr/bin/env python3
"""
Generate a 10-clip Dubstep DJ Sample Pack (44.1 kHz, 16-bit stereo WAV)
for LaserCube operator walkthrough alerts on Nick's PC.

All clips are low-pass tamed, soft-limited to -6 dBFS, and fade-enveloped
so they sound warm and punchy on studio monitors without piercing highs.
"""

from __future__ import annotations

import math
import os
import random
import struct
import wave
from pathlib import Path

SR = 44100
TWO_PI = 2.0 * math.pi
OUT_DIR = Path(__file__).resolve().parent


def clamp(x: float, lo: float = -1.0, hi: float = 1.0) -> float:
    return lo if x < lo else (hi if x > hi else x)


def soft_clip(x: float, drive: float = 1.0) -> float:
    return math.tanh(x * drive)


def midi_to_hz(note: float) -> float:
    return 440.0 * (2.0 ** ((note - 69.0) / 12.0))


class SVF:
    """Chamberlin State-Variable Filter (2x oversampled for stability)."""

    def __init__(self) -> None:
        self.low = 0.0
        self.band = 0.0

    def process(self, x: float, cutoff_hz: float, res: float = 0.35) -> tuple[float, float, float]:
        # res in [0.0, 0.92]
        fc = clamp(cutoff_hz, 25.0, SR * 0.22)
        f = 2.0 * math.sin(math.pi * fc / (SR * 2.0))
        q = max(0.08, 1.0 - clamp(res, 0.0, 0.92))
        high = 0.0
        for _ in range(2):
            self.low += f * self.band
            high = x - self.low - q * self.band
            self.band += f * high
        return self.low, self.band, high


def stereo_delay(
    left: list[float],
    right: list[float],
    delay_l_ms: float = 160.0,
    delay_r_ms: float = 215.0,
    feedback: float = 0.32,
    mix: float = 0.28,
) -> tuple[list[float], list[float]]:
    n = len(left)
    dl = max(1, int(SR * delay_l_ms / 1000.0))
    dr = max(1, int(SR * delay_r_ms / 1000.0))
    buf_l = [0.0] * n
    buf_r = [0.0] * n
    out_l = [0.0] * n
    out_r = [0.0] * n
    for i in range(n):
        wl = buf_l[i - dl] if i >= dl else 0.0
        wr = buf_r[i - dr] if i >= dr else 0.0
        # Cross-feed slightly for stereo width
        buf_l[i] = left[i] + wr * feedback
        buf_r[i] = right[i] + wl * feedback
        out_l[i] = left[i] * (1.0 - mix) + wl * mix
        out_r[i] = right[i] * (1.0 - mix) + wr * mix
    return out_l, out_r


def apply_fade(buf: list[float], fade_in_ms: float = 10.0, fade_out_ms: float = 25.0) -> None:
    n = len(buf)
    fi = min(n, int(SR * fade_in_ms / 1000.0))
    fo = min(n, int(SR * fade_out_ms / 1000.0))
    for i in range(fi):
        buf[i] *= i / max(1, fi)
    for i in range(fo):
        buf[n - 1 - i] *= i / max(1, fo)


def master_and_write(filename: str, left: list[float], right: list[float], target_peak: float = 0.50) -> None:
    """Warm master tame (3.2 kHz gentle LPF), fade, soft limit, and write 16-bit stereo WAV."""
    n = min(len(left), len(right))
    lpf_l = SVF()
    lpf_r = SVF()
    ml = [0.0] * n
    mr = [0.0] * n
    for i in range(n):
        ll, _, _ = lpf_l.process(left[i], 3400.0, 0.08)
        rr, _, _ = lpf_r.process(right[i], 3400.0, 0.08)
        ml[i] = soft_clip(ll, 1.15)
        mr[i] = soft_clip(rr, 1.15)

    apply_fade(ml, 8.0, 35.0)
    apply_fade(mr, 8.0, 35.0)

    peak = max(max(abs(x) for x in ml), max(abs(x) for x in mr), 1e-6)
    gain = target_peak / peak
    frames = bytearray(n * 4)
    for i in range(n):
        il = int(clamp(ml[i] * gain, -0.98, 0.98) * 32767)
        ir = int(clamp(mr[i] * gain, -0.98, 0.98) * 32767)
        struct.pack_into("<hh", frames, i * 4, il, ir)

    path = OUT_DIR / filename
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(2)
        wf.setsampwidth(2)
        wf.setframerate(SR)
        wf.writeframes(frames)


def add_808_kick(left: list[float], right: list[float], start_s: float, dur_s: float = 0.38, amp: float = 0.95, base_hz: float = 46.0) -> None:
    start = int(start_s * SR)
    length = int(dur_s * SR)
    phase = 0.0
    for i in range(length):
        idx = start + i
        if idx >= len(left):
            break
        t = i / SR
        freq = base_hz + 130.0 * math.exp(-t * 36.0)
        phase += TWO_PI * freq / SR
        env = math.exp(-t * 6.5) * min(1.0, t / 0.003)
        click = math.sin(TWO_PI * 1100.0 * t) * math.exp(-t * 180.0) * 0.25
        sig = soft_clip((math.sin(phase) + click) * 1.4) * env * amp
        left[idx] += sig
        right[idx] += sig


def add_dubstep_snare(left: list[float], right: list[float], start_s: float, amp: float = 0.75, pitch_scale: float = 1.0) -> None:
    start = int(start_s * SR)
    length = int(0.24 * SR)
    rng = random.Random(int(start_s * 10000) + 7)
    bp = SVF()
    phase = 0.0
    for i in range(length):
        idx = start + i
        if idx >= len(left):
            break
        t = i / SR
        body_f = (175.0 + 90.0 * math.exp(-t * 50.0)) * pitch_scale
        phase += TWO_PI * body_f / SR
        body = math.sin(phase) * math.exp(-t * 22.0) * 0.75
        noise_raw = rng.uniform(-1.0, 1.0)
        _, band, _ = bp.process(noise_raw, 1750.0 * pitch_scale, 0.25)
        noise = band * math.exp(-t * 15.0) * 1.3
        env = min(1.0, t / 0.002)
        sig = soft_clip((body + noise) * 1.3) * env * amp
        left[idx] += sig
        right[idx] += sig * 0.96


def add_hihat(left: list[float], right: list[float], start_s: float, amp: float = 0.22, open_hat: bool = False) -> None:
    start = int(start_s * SR)
    dur = 0.16 if open_hat else 0.05
    decay = 16.0 if open_hat else 65.0
    length = int(dur * SR)
    rng = random.Random(int(start_s * 10000) + 99)
    flt = SVF()
    for i in range(length):
        idx = start + i
        if idx >= len(left):
            break
        t = i / SR
        _, _, hi = flt.process(rng.uniform(-1.0, 1.0), 3200.0, 0.2)
        sig = hi * math.exp(-t * decay) * amp
        left[idx] += sig * 0.85
        right[idx] += sig * 1.15


def saw(phase: float) -> float:
    return 2.0 * ((phase / TWO_PI) % 1.0) - 1.0


def add_wobble_bass(
    left: list[float],
    right: list[float],
    start_s: float,
    dur_s: float,
    note_hz: float,
    lfo_hz_fn,
    amp: float = 0.85,
) -> None:
    start = int(start_s * SR)
    length = int(dur_s * SR)
    p1 = p2 = p3 = p_sub = lfo_p = 0.0
    flt_l = SVF()
    flt_r = SVF()
    for i in range(length):
        idx = start + i
        if idx >= len(left):
            break
        t = i / SR
        lfo_rate = lfo_hz_fn(t)
        lfo_p += TWO_PI * lfo_rate / SR
        wob = 0.5 - 0.5 * math.cos(lfo_p)  # starts low, swells up

        p_sub += TWO_PI * note_hz / SR
        p1 += TWO_PI * (note_hz * 2.0 * 0.994) / SR
        p2 += TWO_PI * (note_hz * 2.0 * 1.006) / SR
        p3 += TWO_PI * (note_hz * 1.0) / SR

        sub = math.sin(p_sub) * 0.65
        # FM growl + detuned saws
        fm_mod = math.sin(p3 * 3.0) * (0.4 + 1.1 * wob)
        osc_l = saw(p1 + fm_mod) * 0.55 + saw(p3) * 0.35
        osc_r = saw(p2 + fm_mod) * 0.55 + saw(p3 + 0.3) * 0.35

        cutoff = 130.0 + (1550.0 * (wob ** 1.4))
        fl, _, _ = flt_l.process(osc_l, cutoff, 0.58)
        fr, _, _ = flt_r.process(osc_r, cutoff, 0.58)

        env = min(1.0, t / 0.015) * min(1.0, (dur_s - t) / 0.06)
        left[idx] += (sub + soft_clip(fl, 1.8) * 0.65) * env * amp
        right[idx] += (sub + soft_clip(fr, 1.8) * 0.65) * env * amp


def add_chord_stab(
    left: list[float],
    right: list[float],
    start_s: float,
    dur_s: float,
    midi_notes: list[int],
    amp: float = 0.55,
    cutoff_start: float = 1900.0,
    cutoff_end: float = 260.0,
) -> None:
    start = int(start_s * SR)
    length = int(dur_s * SR)
    phases_l = [0.0] * len(midi_notes)
    phases_r = [0.0] * len(midi_notes)
    freqs = [midi_to_hz(m) for m in midi_notes]
    flt_l = SVF()
    flt_r = SVF()
    for i in range(length):
        idx = start + i
        if idx >= len(left):
            break
        t = i / SR
        frac = t / max(1e-6, dur_s)
        sig_l = 0.0
        sig_r = 0.0
        for k, f in enumerate(freqs):
            phases_l[k] += TWO_PI * (f * 0.996) / SR
            phases_r[k] += TWO_PI * (f * 1.004) / SR
            sig_l += saw(phases_l[k]) + 0.4 * math.sin(phases_l[k])
            sig_r += saw(phases_r[k]) + 0.4 * math.sin(phases_r[k])
        sig_l /= len(freqs)
        sig_r /= len(freqs)
        cutoff = cutoff_end + (cutoff_start - cutoff_end) * math.exp(-frac * 4.5)
        fl, _, _ = flt_l.process(sig_l, cutoff, 0.32)
        fr, _, _ = flt_r.process(sig_r, cutoff, 0.32)
        env = min(1.0, t / 0.008) * math.exp(-frac * 2.8)
        left[idx] += fl * env * amp
        right[idx] += fr * env * amp


# ---------------------------------------------------------------------------
# 10 Sample Pack Clips
# ---------------------------------------------------------------------------

def gen_01_riser_wobble() -> None:
    dur = 3.5
    n = int(dur * SR)
    l, r = [0.0] * n, [0.0] * n
    beat = 60.0 / 140.0  # 0.4286 s

    # Snare buildup: quarters -> eighths -> 16ths
    snare_times = [
        0.0, beat,
        beat * 2.0, beat * 2.5,
        beat * 3.0, beat * 3.25, beat * 3.5, beat * 3.75,
    ]
    for k, st in enumerate(snare_times):
        add_dubstep_snare(l, r, st, amp=0.35 + 0.06 * k, pitch_scale=0.92 + 0.04 * k)

    # Pitch riser during first 4 beats
    riser_end = int(beat * 3.9 * SR)
    p = 0.0
    rng = random.Random(42)
    flt = SVF()
    for i in range(riser_end):
        t = i / SR
        frac = i / max(1, riser_end)
        freq = 140.0 * (2.0 ** (frac * 2.2))
        p += TWO_PI * freq / SR
        noise_lp, _, _ = flt.process(rng.uniform(-1.0, 1.0), 300.0 + 1800.0 * frac, 0.45)
        sig = (saw(p) * 0.22 + noise_lp * 0.35) * (frac ** 1.3)
        l[i] += sig
        r[i] += sig

    # 150 ms dead-air gap, then DROP!
    drop_t = beat * 4.0 + 0.14
    add_808_kick(l, r, drop_t, dur_s=0.45, amp=1.0, base_hz=43.65)
    add_dubstep_snare(l, r, drop_t + beat * 2.0, amp=0.85)
    # Wobble F1 (43.65 Hz) -> switches rate from 1/4 -> 1/8 -> triplet
    add_wobble_bass(
        l, r, drop_t, dur - drop_t - 0.05, 43.65,
        lambda t: (140.0 / 60.0) * (1.0 if t < beat * 1.0 else (2.0 if t < beat * 2.0 else 3.0)),
        amp=0.95,
    )
    l, r = stereo_delay(l, r, 150.0, 210.0, 0.25, 0.16)
    master_and_write("01_get_nick_riser_wobble.wav", l, r)


def gen_02_halftime_groove() -> None:
    beat = 60.0 / 140.0
    dur = beat * 8.0 + 0.25  # 2 full bars at 140 BPM
    n = int(dur * SR)
    l, r = [0.0] * n, [0.0] * n

    for bar in range(2):
        base = bar * beat * 4.0
        add_808_kick(l, r, base, dur_s=0.42, amp=0.95, base_hz=43.65)
        add_808_kick(l, r, base + beat * 1.5, dur_s=0.30, amp=0.65, base_hz=43.65)
        add_dubstep_snare(l, r, base + beat * 2.0, amp=0.82)
        if bar == 1:
            add_808_kick(l, r, base + beat * 3.5, dur_s=0.28, amp=0.70, base_hz=48.99)
        for step in range(8):
            add_hihat(l, r, base + step * beat * 0.5, amp=0.18 if step % 2 == 0 else 0.11, open_hat=(step == 6))
        # Subtle warm Fm9 chord on beat 1 of each bar
        add_chord_stab(l, r, base, beat * 1.8, [53, 56, 60, 63, 67], amp=0.45, cutoff_start=1500.0)
        # Rolling sub wobble on second half of bar
        add_wobble_bass(l, r, base + beat * 2.0, beat * 1.9, 43.65 if bar == 0 else 51.91, lambda _t: 4.66, amp=0.62)

    l, r = stereo_delay(l, r, 160.0, 214.0, 0.28, 0.18)
    master_and_write("02_get_nick_halftime_groove.wav", l, r)


def gen_03_bass_cannon() -> None:
    dur = 2.9
    n = int(dur * SR)
    l, r = [0.0] * n, [0.0] * n

    # 3 descending sci-fi laser sweeps
    for k, st in enumerate([0.0, 0.28, 0.56]):
        start = int(st * SR)
        length = int(0.26 * SR)
        p = 0.0
        for i in range(length):
            idx = start + i
            if idx >= n:
                break
            t = i / SR
            f = 1350.0 * math.exp(-t * 14.0) + 110.0
            p += TWO_PI * f / SR
            env = min(1.0, t / 0.005) * math.exp(-t * 9.0)
            sig = soft_clip(math.sin(p) + 0.35 * saw(p), 1.3) * env * (0.45 + 0.1 * k)
            l[idx] += sig * (1.0 if k % 2 == 0 else 0.75)
            r[idx] += sig * (0.75 if k % 2 == 0 else 1.0)

    # Heavy kick + Reese bass growl
    drop = 0.88
    add_808_kick(l, r, drop, dur_s=0.5, amp=1.0, base_hz=43.65)
    start = int(drop * SR)
    length = int((dur - drop - 0.05) * SR)
    p1 = p2 = p3 = p_sub = 0.0
    flt_l, flt_r = SVF(), SVF()
    for i in range(length):
        idx = start + i
        if idx >= n:
            break
        t = i / SR
        f = 43.65 if t < 1.1 else 41.20  # F1 -> E1 dark drop
        p_sub += TWO_PI * f / SR
        p1 += TWO_PI * (f * 2.0 * 0.988) / SR
        p2 += TWO_PI * (f * 2.0 * 1.012) / SR
        p3 += TWO_PI * (f * 2.0 * 1.000) / SR
        cutoff = 240.0 + 950.0 * math.exp(-t * 1.2) + 250.0 * math.sin(TWO_PI * 2.2 * t)
        fl, _, _ = flt_l.process(saw(p1) + 0.5 * saw(p3), cutoff, 0.52)
        fr, _, _ = flt_r.process(saw(p2) + 0.5 * saw(p3), cutoff, 0.52)
        env = min(1.0, t / 0.02) * min(1.0, (length - i) / (0.12 * SR))
        sub = math.sin(p_sub) * 0.7
        l[idx] += (sub + soft_clip(fl, 1.7) * 0.6) * env * 0.9
        r[idx] += (sub + soft_clip(fr, 1.7) * 0.6) * env * 0.9

    l, r = stereo_delay(l, r, 140.0, 195.0, 0.30, 0.22)
    master_and_write("03_get_nick_bass_cannon.wav", l, r)


def gen_04_airhorn_sub() -> None:
    dur = 2.5
    n = int(dur * SR)
    l, r = [0.0] * n, [0.0] * n

    # Warm filtered selector airhorn: short, short, long
    hits = [(0.0, 0.16), (0.24, 0.16), (0.50, 0.85)]
    horn_notes = [65, 69, 72]  # F4, A4, C5 (warm register, not shrill)
    for st, hdur in hits:
        start = int(st * SR)
        length = int(hdur * SR)
        phases = [0.0] * len(horn_notes)
        flt = SVF()
        for i in range(length):
            idx = start + i
            if idx >= n:
                break
            t = i / SR
            # Slight pitch bend up at attack like a real horn
            bend = 1.0 - 0.06 * math.exp(-t * 28.0)
            vib = 1.0 + 0.008 * math.sin(TWO_PI * 18.0 * t)
            s = 0.0
            for k, m in enumerate(horn_notes):
                f = midi_to_hz(m) * bend * vib * (1.0 + 0.004 * (k - 1))
                phases[k] += TWO_PI * f / SR
                s += saw(phases[k])
            s /= len(horn_notes)
            lp, _, _ = flt.process(s, 1450.0, 0.35)
            env = min(1.0, t / 0.012) * min(1.0, (hdur - t) / 0.03)
            l[idx] += soft_clip(lp, 1.4) * env * 0.65
            r[idx] += soft_clip(lp, 1.4) * env * 0.65

    # Sub-bass boom right on the third stab
    add_808_kick(l, r, 0.50, dur_s=1.1, amp=0.95, base_hz=43.65)
    l, r = stereo_delay(l, r, 180.0, 240.0, 0.36, 0.28)
    master_and_write("04_get_nick_airhorn_sub.wav", l, r)


def gen_05_arming_tension_riser() -> None:
    dur = 2.1
    n = int(dur * SR)
    l, r = [0.0] * n, [0.0] * n
    p1 = p2 = p_sub = 0.0
    flt_l, flt_r = SVF(), SVF()
    for i in range(n):
        t = i / SR
        frac = i / n
        f = 110.0 * (2.0 ** (frac * 1.5))
        p1 += TWO_PI * (f * 0.995) / SR
        p2 += TWO_PI * (f * 1.005) / SR
        p_sub += TWO_PI * (55.0 + 18.0 * frac) / SR
        pulse = 0.65 + 0.35 * math.sin(TWO_PI * (3.0 + 7.0 * frac) * t)
        fl, _, _ = flt_l.process(saw(p1), 220.0 + 1400.0 * frac, 0.45)
        fr, _, _ = flt_r.process(saw(p2), 220.0 + 1400.0 * frac, 0.45)
        env = (frac ** 0.8) * min(1.0, (dur - t) / 0.08)
        sub = math.sin(p_sub) * 0.45 * pulse
        l[i] = (sub + fl * 0.5 * pulse) * env
        r[i] = (sub + fr * 0.5 * pulse) * env
    l, r = stereo_delay(l, r, 130.0, 175.0, 0.28, 0.22)
    master_and_write("05_arming_tension_riser.wav", l, r)


def gen_06_step_pass_chord_stab() -> None:
    dur = 1.6
    n = int(dur * SR)
    l, r = [0.0] * n, [0.0] * n
    add_808_kick(l, r, 0.0, dur_s=0.35, amp=0.72, base_hz=43.65)
    # Lush F minor 9 chord stab
    add_chord_stab(l, r, 0.0, 1.2, [53, 56, 60, 63, 67], amp=0.68, cutoff_start=2100.0, cutoff_end=320.0)
    l, r = stereo_delay(l, r, 145.0, 205.0, 0.38, 0.32)
    master_and_write("06_step_pass_chord_stab.wav", l, r)


def gen_07_step_pass_laser_chime() -> None:
    dur = 1.4
    n = int(dur * SR)
    l, r = [0.0] * n, [0.0] * n
    notes = [60, 63, 67, 72]  # C4, Eb4, G4, C5
    for k, m in enumerate(notes):
        st = k * 0.075
        start = int(st * SR)
        length = int(0.45 * SR)
        f = midi_to_hz(m)
        p = 0.0
        for i in range(length):
            idx = start + i
            if idx >= n:
                break
            t = i / SR
            p += TWO_PI * f / SR
            env = min(1.0, t / 0.005) * math.exp(-t * 7.0)
            sig = (math.sin(p) * 0.75 + math.sin(p * 2.0) * 0.2) * env * 0.45
            pan = k / max(1, len(notes) - 1)
            l[idx] += sig * (1.1 - 0.5 * pan)
            r[idx] += sig * (0.6 + 0.5 * pan)
    add_808_kick(l, r, 0.0, dur_s=0.4, amp=0.55, base_hz=48.99)
    l, r = stereo_delay(l, r, 120.0, 165.0, 0.35, 0.28)
    master_and_write("07_step_pass_laser_chime.wav", l, r)


def gen_08_blackout_vinyl_brake() -> None:
    dur = 1.05
    n = int(dur * SR)
    l, r = [0.0] * n, [0.0] * n
    chord = [midi_to_hz(m) for m in [53, 56, 60, 65]]
    phases = [0.0] * len(chord)
    flt = SVF()
    for i in range(n):
        t = i / SR
        frac = i / n
        # Turntable speed drops smoothly from 1.0 -> 0.03
        speed = max(0.02, (1.0 - frac) ** 2.4)
        s = 0.0
        for k, base_f in enumerate(chord):
            phases[k] += TWO_PI * (base_f * speed) / SR
            s += saw(phases[k]) * 0.5 + math.sin(phases[k]) * 0.5
        s /= len(chord)
        lp, _, _ = flt.process(s, 140.0 + 1600.0 * speed, 0.42)
        env = min(1.0, t / 0.006) * (1.0 - frac ** 3.0)
        sig = soft_clip(lp, 1.5) * env * 0.85
        l[i] = sig
        r[i] = sig
    master_and_write("08_blackout_vinyl_brake.wav", l, r)


def gen_09_blackout_reactor_down() -> None:
    dur = 1.25
    n = int(dur * SR)
    l, r = [0.0] * n, [0.0] * n
    p1 = p2 = 0.0
    flt = SVF()
    for i in range(n):
        t = i / SR
        frac = i / n
        f = 220.0 * math.exp(-frac * 2.5) + 28.0
        p1 += TWO_PI * f / SR
        p2 += TWO_PI * (f * 1.505) / SR
        raw = saw(p1) * 0.6 + math.sin(p2) * 0.5
        lp, _, _ = flt.process(raw, 1200.0 * math.exp(-frac * 3.0) + 70.0, 0.55)
        env = min(1.0, t / 0.01) * (1.0 - frac ** 2.2)
        l[i] = soft_clip(lp, 1.6) * env * 0.8
        r[i] = soft_clip(lp, 1.6) * env * 0.8
    master_and_write("09_blackout_reactor_down.wav", l, r)


def gen_10_complete_first_light_drop() -> None:
    beat = 60.0 / 140.0
    dur = beat * 8.0 + 0.6
    n = int(dur * SR)
    l, r = [0.0] * n, [0.0] * n

    # Quick 2-beat mini-riser
    for k in range(4):
        add_dubstep_snare(l, r, k * beat * 0.5, amp=0.35 + 0.1 * k, pitch_scale=0.95 + 0.05 * k)

    # Celebratory drop at beat 2
    d = beat * 2.0
    add_808_kick(l, r, d, dur_s=0.45, amp=0.95, base_hz=43.65)
    add_dubstep_snare(l, r, d + beat * 2.0, amp=0.85)
    add_808_kick(l, r, d + beat * 3.5, dur_s=0.35, amp=0.80, base_hz=51.91)
    add_808_kick(l, r, d + beat * 4.0, dur_s=0.65, amp=0.95, base_hz=43.65)

    # Euphoric chord progression: Fm9 -> AbMaj7 -> Fm9
    add_chord_stab(l, r, d, beat * 2.0, [53, 56, 60, 63, 67], amp=0.58, cutoff_start=2200.0)
    add_chord_stab(l, r, d + beat * 2.0, beat * 2.0, [56, 60, 63, 67, 72], amp=0.58, cutoff_start=2300.0)
    add_chord_stab(l, r, d + beat * 4.0, beat * 2.5, [53, 60, 65, 67, 72], amp=0.65, cutoff_start=2500.0)

    # Warm wobble underneath
    add_wobble_bass(l, r, d, beat * 4.0, 43.65, lambda t: 4.66 if t < beat * 2.0 else 7.0, amp=0.72)

    for step in range(12):
        add_hihat(l, r, d + step * beat * 0.5, amp=0.16, open_hat=(step in (3, 7, 11)))

    l, r = stereo_delay(l, r, 155.0, 215.0, 0.36, 0.25)
    master_and_write("10_complete_first_light_drop.wav", l, r)


def main() -> None:
    generators = [
        gen_01_riser_wobble,
        gen_02_halftime_groove,
        gen_03_bass_cannon,
        gen_04_airhorn_sub,
        gen_05_arming_tension_riser,
        gen_06_step_pass_chord_stab,
        gen_07_step_pass_laser_chime,
        gen_08_blackout_vinyl_brake,
        gen_09_blackout_reactor_down,
        gen_10_complete_first_light_drop,
    ]
    for fn in generators:
        fn()
    wavs = sorted(OUT_DIR.glob("*.wav"))
    print(f"Generated {len(wavs)} WAV files in {OUT_DIR}:")
    for w in wavs:
        kb = w.stat().st_size / 1024.0
        print(f"  - {w.name} ({kb:.1f} KB)")


if __name__ == "__main__":
    main()
