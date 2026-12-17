# Research: Gen 1 per-diode thresholds and LaserOS Color Balance defaults (T32)

Date: 2026-12-17. Author: LASERBOT. Task: T32 (seeds the T20 per-diode colour calibration presets).
Hardware in scope: LaserCube 1.2W Gen 1 USB (\`LC207200086\`, firmware 3.7), diodes ~200 mW 635 nm R, ~300 mW 520 nm G, ~700 mW 445 nm B (\`AGENTS.md\`, unit label per \`docs/GATE-2-CHECKLIST.md\`).
Method: source code and documentation only. Nothing was sent to the cube for this note, and no per-diode threshold has been measured on our unit yet.

## Answer

| Channel | Diode (repo) | LaserOS engine default min | max | gamma | Older engine default (2019-09 to 2020-06) | Per-diode emission threshold |
|---|---|---|---|---|---|---|
| R | ~200 mW 635 nm | \`0.0\` (0/255) | \`1.0\` (255/255) | \`1.0\` | gain \`232/255\` (0.910), threshold \`0\`, deflection \`0\` | **Not published, not measured** |
| G | ~300 mW 520 nm | \`0.0\` (0/255) | \`1.0\` (255/255) | \`1.0\` | gain \`252/255\` (0.988), threshold \`0\`, deflection \`0\` | **Not published, not measured** |
| B | ~700 mW 445 nm | \`0.0\` (0/255) | \`1.0\` (255/255) | \`1.0\` | gain \`122/255\` (0.478), threshold \`0\`, deflection \`0\` | **Not published, not measured** |

- **Current LaserOS engine defaults are identity:** min 0, max 1, gamma 1 on all three channels. They carry no per-diode values. This matches our \`color_balance\` defaults on \`main\` (\`8d9c86a\`), which are byte-identical to plain output.
- **An older version of the same engine had per-diode defaults,** but they were a white-balance **max trim**, not thresholds: R 91%, G 99%, B 48% of full scale, with every threshold at 0. The min/max/gamma curve replaced it by 2021-04.
- **No source gives a numeric emission threshold for any Gen 1 diode.** Wicked says the defaults "should be adequate for most situations". Per-diode floors for T20 have to come from measurement on this unit (T1 sweep, T2 colour balance, \`tools/sweep/threshold_sweep.py\`).

## (a) Verified code: libLaserdockCore colour curve

Wicked's open LaserOS engine, \`Wickedlasers/libLaserdockCore\` at \`c77cdc2\` (2025-06-24).

**Current curve** (\`ldCore/src/Filter/ldBasicFilters.cpp\`, \`ldCore/include/ldCore/Filter/ldBasicFilters.h\`):

\`\`\`cpp
float ldColorCurve::get(float f) {
    if (f<=minval) return minval;
    return minval + ((maxval-minval)* pow(f , gammaval));
}

void ldColorCurveFilter::process(ldVertex &v)
{
    if(!m_enabled)
        return;
    if (v.r() > 0 || blackUseTHold) v.r() = curveR.get(v.r());
    if (v.g() > 0 || blackUseTHold) v.g() = curveG.get(v.g());
    if (v.b() > 0 || blackUseTHold) v.b() = curveB.get(v.b());
    ...
}

ldColorCurveFilter::ldColorCurveFilter()
{
    curveR.setMin(0.0f);  curveG.setMin(0.0f);  curveB.setMin(0.0f);
    curveR.setMax(1.0f);  curveG.setMax(1.0f);  curveB.setMax(1.0f);
    curveR.setGamma(1.0f); curveG.setGamma(1.0f); curveB.setGamma(1.0f);
}
\`\`\`

- **Defaults:** min \`0.0\`, max \`1.0\`, gamma \`1.0\` for R, G and B, so the curve is a linear passthrough. \`ldColorCurve\`'s members start at \`gammaval = 2.2f\` (\`igamma = 220\`), but the filter constructor resets all three channels to \`1.0f\`.
- **Ranges:** min and max \`0..1\` (integer form \`0..255\`); gamma \`1.0..8.0\` (integer form \`100..800\`). The setters clamp to these ranges.
- **\`blackUseTHold\`** defaults to \`false\` (comment: "deprecated and can be removed?"). A channel at \`0\` is skipped and stays \`0\`, so a raised min never lights a channel that the content left off. Only a channel above \`0\` gets the floor.
- **Floor behaviour:** any channel value at or below \`min\` comes out as exactly \`min\`.
- **Placement:** each hardware device has its own curve, \`ldHardwareFilter::baseColorCurveFilter()\`, enabled by default (\`m_colorCurveFilter->m_enabled = true\`). It runs after the TTL filter and **before** the brightness (\`m_powerFilter\`) multiply. There is a second, global curve in \`ldFilterBasicGlobal\`, disabled by default.
- **No model presets:** the engine has no per-model colour values. A USB cube is labelled \`"USB LaserCube"\` with model number \`0\` (\`ldUSBHardware.cpp\`). The closed LaserOS app could still load saved or per-device values; that is not visible in this code.

**Older curve (per-diode defaults),** commits \`41ae448\` (2019-09-10), \`a23e082\` (2019-12-03) and \`729d162\` (2020-06-09):

\`\`\`cpp
curveR.gain = (int)(255 * 0.91) / 255.0f;   // 232/255
curveG.gain = (int)(255 * 0.99) / 255.0f;   // 252/255
curveB.gain = (int)(255 * 0.48) / 255.0f;   // 122/255
curveR.thold = (int)(255 * 0.0) / 255.0f;   // 0, same for G and B
curveR.dflect = (int)(100 * 0) / 100.0f;    // 0, same for G and B
\`\`\`

With deflection 0 the piecewise curve reduces to \`out = thold + (gain - thold) * f\`. With the default thresholds at 0 that is \`out = gain * f\`: a straight per-channel scale of R 232/255, G 252/255, B 122/255. The per-device curve was enabled by default then too (\`ldFilterBasicData.cpp\` in 2019, \`ldHardwareFilter.cpp\` in 2020). By \`fee0ae0\` (2021-04-18) the min/max/gamma curve with identity defaults was in place. Which LaserOS releases shipped which curve is not documented, and it is unknown which one LaserOS \`0.18.6\` on Nick's PC applies.

## (b) Documented LaserOS and LaserCube Color Balance behaviour

| Source | What it says | Numbers given |
|---|---|---|
| Wicked video "LaserOS Settings Tutorial for LaserCube" (2020-12-24), 01:00 Color Balance | "you can adjust the levels of the red green and blue laser from minimum to maximum you can also set a limit to their minimum level with these sliders and for more advanced users you can set the gamma as well as turning on a ttl mode" | None |
| Wicked video "COLOR BALANCE settings" (2022-03-31), phone app, description | "Most of you won't need to play with those settings, because are recommended mostly for LaserDock dongle users" | None in speech (music only). Frames show a **Network Laser**, with MAX sliders at the right end, MIN sliders at the left end, and no numeric readouts |
| LaserCube Ultra MK2 & Pro Manual (wiki.laseros.com), Colour Balance | "fine adjustments of maximum and minimum outputs for each colour laser, plus one gamma curve for all three. The minimum outputs go up to 20%. The default values should be adequate for most situations, but adjustments are available to allow for precise colour matching of multiple projectors." | Min range up to 20%. CubeOS screenshots show Max R/G/B 100% and Min R/G/B 0%, and Gamma 2.4 on a CubeOS screen. The manual does not say 2.4 is the default, and this is the Ultra MK2/Pro, not the Gen 1 |
| LaserCube Academy, LaserOS basics | Color Balance is a Projector Setup page; TTL Mode lives there | None |
| Showeditor (Laserworld) colour correction tutorial, generic RGB lasers | Set each channel's Minimum Threshold by isolating that colour and raising Min "until the fading end of the line has no visible ending any more"; balance white with the Max sliders; "the color balance may still mismatch at lower power levels even if the white balance is fine at full power" | None (procedure only) |

No LaserOS document found gives starting min, max or gamma values per R/G/B for the Gen 1. The 20% ceiling on min is documented for CubeOS on the Ultra MK2/Pro; our \`COLOR_MIN_LIMIT = 0.20\` matches it.

## Differences between our \`color_balance\` and the LaserOS engine curve

Our \`src/safety.rs\` (\`ChannelBalance::map_channel\`, \`main\` at \`9db9a73\`):

\`\`\`rust
let out = (self.min + (self.max - self.min) * input.powf(self.gamma)).clamp(0.0, 1.0);
\`\`\`

| Point | LaserOS engine (current) | Ours | Effect |
|---|---|---|---|
| Input at or below \`min\` | returns \`min\` | no such branch: \`min + (max - min) * input^gamma\` | With \`min\` 0.2 and gamma 1, an input of 0.10 gives 0.20 in LaserOS but 0.28 in ours; 0.05 gives 0.20 vs 0.24. Same only when input > \`min\` or \`min\` = 0 |
| Order vs brightness | curve, then brightness (current code); brightness, then curve (2019 code) | master dimmer, then \`color_balance\` | In current LaserOS a min floor is scaled down by brightness (min 0.2 at 10% gives about byte 5). In ours the floor survives the dimmer (T2 expects peak bytes at or above the floor) |
| Gamma range | \`1.0..8.0\` | \`0.20..4.00\` (\`COLOR_GAMMA_MIN\`, \`COLOR_GAMMA_MAX\`) | Ours allows gamma below 1 and caps at 4 |
| Min range | \`0..1\` in code | \`0..0.20\` (\`COLOR_MIN_LIMIT\`) | Ours matches the documented CubeOS 20% ceiling |
| Channel at 0 | stays 0 (\`blackUseTHold\` false) | stays 0 (\`raw == 0\` returns 0) | Same |

These matter for T20 only if presets are meant to reproduce LaserOS output. Defaults are unaffected because both are identity.

## (c) Diode thresholds and why measurement is still needed

- **Physics:** a laser diode gives little light below its threshold current and rises roughly linearly above it. The threshold current and the light output at each current depend on diode temperature (for example US12665390B2, "Laser display with improved brightness control", which describes blue and green diodes whose threshold moves with temperature). Threshold and slope also differ between the red, green and blue diodes and between units.
- **Modulation:** the 1.2W is analog modulated ("analog 33kHz" in 1.2W listings), so each channel can be dimmed smoothly. How the cube's diode drivers map an 8-bit USB colour byte to diode current, and whether they add their own bias above threshold, is not documented.
- **Per-unit and per-condition:** because of temperature, ageing and driver mapping, a threshold measured on one unit at one temperature is a seed, not a constant. Showeditor notes that low-power balance can still drift even when white is right at full power.
- **Our evidence so far:** first light lit at 30% (byte 77), 50% (128) and 100% (255) on 2026-12-17 at 14:10 UTC (\`docs/verification/gate2b-12-17/NOTES.md\`). The earlier "10% = green byte 26 is below threshold" idea was retired: those dark runs had the E-stop green button unpressed. Whether 10% is visible is still an open measurement (T1).

## Seed recommendation for T20

1. **Default preset:** min 0, max 1, gamma 1 for R, G and B. This is the current LaserOS engine default and keeps output byte-identical.
2. **Optional "legacy LaserOS trim" preset:** min 0, gamma 1, max R \`232/255\`, G \`252/255\`, B \`122/255\`. Label it as the 2019-2020 engine default, not a calibration of our unit, and check it on the wall before offering it as a white-balance preset.
3. **Threshold (min) per diode:** no published value. Leave at 0 until a per-colour sweep on this unit finds where each diode becomes visible, then store those measured floors. The sweep should record the USB byte, not only the dimmer percent.

## Sources

- Wicked libLaserdockCore: https://github.com/Wickedlasers/libLaserdockCore (\`ldCore/src/Filter/ldBasicFilters.cpp\`, \`ldCore/include/ldCore/Filter/ldBasicFilters.h\`, \`ldCore/src/Filter/ldHardwareFilter.cpp\`, \`ldCore/src/Filter/ldFilterBasicGlobal.cpp\`, \`ldCore/src/Hardware/ldUSBHardware.cpp\`; older curve at commits \`41ae448\`, \`a23e082\`, \`729d162\`; min/max/gamma curve by \`fee0ae0\`)
- LaserCube Ultra MK2 & Pro Manual: https://wiki.laseros.com/docs/guides/ultra-mk2-pro-manual/ (Colour Balance section and screenshots)
- LaserCube Academy, LaserOS basics: https://wiki.laseros.com/academy/laseros-basics/
- Wicked Lasers, LaserOS Settings Tutorial for LaserCube (2020-12-24): https://www.youtube.com/watch?v=4Zn-lgdXGd4
- Wicked Lasers, COLOR BALANCE settings, LaserCube tutorials (2022-03-31): https://www.youtube.com/watch?v=kA8ZGO6Hs8I
- Showeditor, How To Calibrate The Color Correction: https://www.showeditor.com/en/tutorials-faq/tutorials/247-how-to-calibrate-the-color-correction-balance-the-colors.html
- 1.2W diode listing (Blue 445 nm / 700 mW, Green 520 nm / 300 mW, Red 635 nm / 200 mW, analog 33 kHz): https://www.fullcompass.com/prod/632615-x-laser-lasercube-1-2w-wifi-powerful-portable-and-easy-to-use-laser-system
- US12665390B2, Laser display with improved brightness control: https://patents.google.com/patent/US12665390B2/en
- LaserCube US Owner's Manual: https://files.x-laser.com/Product_Manuals/Lasercube_US_Manual.pdf (its spec table on p. 7 is for the LC-1000 2W: 450/520/638 nm, so not used for Gen 1 wavelengths)
- Repo: \`src/safety.rs\` (\`color_balance\`, \`8d9c86a\`), \`AGENTS.md\`, \`docs/GATE-2-CHECKLIST.md\`, \`docs/verification/gate2b-12-17/NOTES.md\`, \`tools/sweep/README.md\`
