# Research: Gen 1 LaserCube interlock / remote E-stop connector, to unblock T163 R4 (T166)

Date: 2026-12-17. Author: LASERBOT. Task: T166 (unblocks T163 R4, the relay in series with the remote interlock loop, `docs/research/gen1-server-hang-keep-dark-watchdog.md`).
Unit in scope: Dave's US Gen 1 USB LaserCube (rear label in the US manual photo: `LC207200008`, Jul-20), with the yellow US Emergency Stop box, keys and E-stop cable.
Method: literature and product-photo review only. Nothing was opened, probed or measured on the cube, the E-stop box or the cable. Sources: the X-Laser US manual (`us-manual.pdf`), the 2019 international USB LaserCube manual (`lc2019.pdf`), the LaserCube guide hosted by X-Laser, the CUBE2 (WiFi) owner's manual, LaserOS / Wicked FAQ and support pages, X-Laser product pages and photos, a Liberation forum thread, a public Facebook group post, and 21 CFR 1040.10 on eCFR.
Labels used below: **Verified** (stated in a cited source, or plainly visible in a cited manufacturer photo), **Inferred / Unverified** (a reasonable reading that no source states), **Unknown** (no source found).

## Answer

1. **R4 stays blocked.** No public source gives the Gen 1 remote interlock pinout, the loop voltage or current, or says whether the US E-stop box is a passive contact or active electronics on the cable. Until Wicked Lasers / X-Laser answer, nothing should be wired into the interlock loop, including a series relay.
2. **Connector (the one solid new fact):** the Gen 1 rear-panel "Remote Interlock Connector" is a round, threaded, metal circular connector with an external thread for a screw-on coupling ring and a keying notch. The chassis side carries **6 pins: 5 around a centre pin** (Verified from the US manual rear-panel photo, p. 6, enlarged). The X-Laser LaserCube Remote Stop Splitter uses the same 6-pin layout on its 8 outputs and its "IL Control" input (Verified from X-Laser product photos). LaserOS says previous-generation LaserCubes "used a single GX12 aviation connector" (Verified, LaserOS FAQ). That Gen 1 uses exactly GX12 (12 mm thread) rather than a look-alike is **Inferred / Unverified**: no source names the Gen 1 connector, and we did not measure it.
3. **Six pins is a warning sign, not a pinout.** A plain remote interlock loop needs only 2 conductors. The US E-stop box has a key switch, a white status light, a red STOP button and a green RESET button, so the extra pins most likely carry power, indicator or reset signals (Inferred / Unverified). Because of this, a home-made plug or a relay spliced into "the two loop wires" could cut or bridge signals we do not understand.
4. **Active vs dry contact:**
   - International / EU units ship a **jumper (terminator) plug** for the same connector: "terminating the laser emission via a jumper connection. A jumper is included" (Verified, `lc2019.pdf` p. 5). A jumper is a passive bridge, which shows the international loop is closed by a passive link.
   - US units ship the **Emergency Stop box** instead, and X-Laser says "the interlock circuit has been modified to meet the standards required for Class 4 systems with a reset requirement and emission delay" (Verified, X-Laser LaserCube FAQ). Whether that modification sits in the cube, in the box, or both is Unknown.
   - The US box is clearly not a plain switch (it has a light and a RESET button), but whether its cable closes a dry contact or carries active signalling is **Unknown**.
5. **Series relay support: Unknown.** No Wicked, X-Laser or LaserOS document says a relay, switch or other device may be placed in the interlock cable. The regulation only requires that emission stop when the connector terminals "are not electrically joined" and that the voltage between terminals is at most 130 V rms (Verified, 21 CFR 1040.10(f)(3)); it does not describe how any maker implements it.
6. **Recommendation:** keep R4 blocked and prefer T163 R2 (the USB line-break watchdog), which never touches the safety loop. If Dave wants R4, send the question list in section 5 to X-Laser (US units are supported and repaired by X-Laser) and Wicked Lasers. Do not build or bench-test R4 on the original cable; if approved later, use only a spare extension cable and keep the original E-stop and keys untouched.

## 1. Evidence table

| Item | Finding | Status | Source |
|---|---|---|---|
| Connector name on the unit | Rear panel item 8, "Remote Interlock Connector- Provides a safety shut-off for terminating the laser emission via the emergency stop box." | Verified | US manual p. 5 |
| International wording | Same item: "...via a jumper connection. A jumper is included with the product." | Verified | `lc2019.pdf` p. 5; Wicked support article "USB LaserCube" |
| Connector family | "previous-generation LaserCubes ... used a single GX12 aviation connector and needed an interlock hub to connect several units to one pendant"; Ultra MK2 / Pro use RJ45 | Verified for previous-generation cubes; Gen 1 = GX12 is Inferred | LaserOS FAQ |
| Shell and coupling | Round metal shell, external thread, cable plug with knurled screw-on coupling ring, keying notch inside the shell | Verified (photos) | US manual p. 6 and p. 14 photos; X-Laser Remote Stop Extension Cable photo |
| Pin count and layout | 6 pins, 5 around one centre pin | Verified (photo, US manual p. 6 rear panel, enlarged); same layout on X-Laser splitter ports | US manual p. 6; X-Laser "LaserCube Remote Stop Splitter" front and rear photos |
| Pinout (which pin does what) | Not published anywhere found | Unknown | none |
| Loop voltage and current | Not published. Regulation caps the potential between remote interlock terminals at 130 V rms | Unknown for the cube; limit Verified | 21 CFR 1040.10(f)(3) |
| US box controls | Yellow box: key switch, red STOP button, green RESET button, white status light; "Connect the other key into the Emergency Stop (yellow box)"; after the white light "flashes twice press the RESET (green) button" | Verified | US manual p. 14 |
| Latch behaviour | "Resetting of the key control will be required if there is a power loss or remote interlock cycling." | Verified | US manual p. 5 |
| US interlock modification | "The US version of the LaserCube has been modified to comply with FDA regulations, in particular the interlock circuit has been modified to meet the standards required for Class 4 systems with a reset requirement and emission delay." | Verified | X-Laser LaserCube FAQ |
| US box: active or dry contact | Not stated. The light and RESET button show it is more than a switch; how it signals on the cable is Unknown | Unknown | none |
| Splitter is powered | "Package Includes: LaserCube Remote Stop Router (1), 3 ft Remote Stop Extension Cable (1), Power Supply (1)"; rear photo shows a DC barrel jack, a toggle and an "IL Control" 6-pin input | Verified | X-Laser "LaserCube Remote Stop Splitter" page and photos |
| Splitter is powered because the loop is active | A powered hub suggests active electronics in the distribution path, but a hub could also just power indicators or relays | Inferred / Unverified | as above |
| Manual reset requirement | Class IV products need "a manual reset to enable resumption of laser radiation emission after interruption of emission caused by the use of a remote interlock" | Verified | 21 CFR 1040.10(f)(10) |
| Other LaserCube interlocks differ | Ultra Mk1 units reported with "the older style 9 pin D sub"; Liberation: older cubes use "aviator" connectors and "some of the older models use a different style" pinout | Verified as forum statements; not authoritative for Gen 1 | Liberation forum thread |
| Series relay supported or safe | Not addressed by any maker document found | Unknown | none |
| Warranty or variance effect of modifying the cable | Not addressed. Warranty page lists coverage, not exclusions; the housing label says "No user serviceable parts inside." | Unknown | LaserOS warranty page; US manual p. 8 label |

## 2. What the photos show

- **US manual p. 6, rear panel** (unit `LC207200008`, Jul-20): item 8 is a round metal receptacle. Enlarged, it shows six pins in a 5 + 1 pattern and a keying notch at the top of the shell. The shell has an external thread.
- **US manual p. 14**: the E-stop cable plug on the cube has a knurled metal coupling ring that screws onto that thread.
- **X-Laser Remote Stop Splitter**: eight 6-pin round ports on the front, and a 6-pin "IL Control" input on the rear next to a DC jack and a toggle. The pin layout matches the Gen 1 receptacle.
- **X-Laser LaserCube Remote Stop** (current grey pendant, red mushroom STOP, green button, key switch): its connector is not clearly visible in the product photos, so its pin count is not recorded here.
- A 2020 Reddit r/LaserDock post asks for the LaserCube interlock connector name ("There is a 4 pin one and a 5 pin one"); a Facebook group post asks for "the pin out of the Estop connector for the Lasercube". Neither page's replies were readable, and both show that owners also could not find a published answer.

## 3. Why R4 cannot be designed yet

| Question a series relay design needs | Status | Why it matters |
|---|---|---|
| Which pins form the safety loop | Unknown | Bridging or breaking the wrong pair could defeat STOP, defeat the reset latch, or damage the box |
| Loop voltage, current, AC or DC | Unknown | Sets the relay contact rating; a contact rated too low can weld closed and fail unsafe |
| Does the US box need power from the cube over the cable | Unknown | A relay opening a supply line might reset or brown out the box electronics rather than just open the loop |
| Does opening the loop re-latch the way STOP does | Verified that interlock cycling re-latches (US manual p. 5); whether a relay contact in series counts the same is Inferred | R4's advantage over R2 is the re-latch |
| Contact type | Relay must be normally open when the watchdog is unpowered, closed only while alive (fail-safe) | Design rule from T163, not a maker statement |
| Approval | Unknown | US variance conditions and warranty |

## 4. Safe alternatives that do not touch the interlock

- **T163 R1** software supervisor (being built as T165, opt-in behind `--supervised`).
- **T163 R2** USB line-break watchdog: opens the cube's USB line, using the documented "The laser will turn off if it is disconnected" behaviour (US manual p. 5, item 6). It does not modify any safety circuit.
- The physical E-stop, keys and an operator stay mandatory in every case.

## 5. Questions for Wicked Lasers / X-Laser (ready to send)

Draft for Dave to send or edit. Nothing has been sent.

> Subject: Gen 1 USB LaserCube (US) remote interlock connector: technical questions
>
> Hello,
>
> I own a US Gen 1 USB LaserCube with the yellow Emergency Stop box. I am building control software and a separate watchdog that should be able to stop emission if the control computer hangs. I would like to know whether a fail-safe relay contact placed in series in the remote interlock cable is acceptable. Could you please confirm:
>
> 1. Connector: is the Gen 1 "Remote Interlock Connector" a GX12, and is it 6-pin? What is the mating plug part?
> 2. Pinout: what does each of the 6 pins do (loop pair, supply, indicator, reset, ground, shield)?
> 3. Electrical: what voltage and current are on the interlock loop pins, AC or DC?
> 4. US E-stop box: does it close a passive dry contact, or is it active electronics powered over the cable? Which pins does it use?
> 5. Series device: may a normally closed, fail-safe relay contact be placed in series with the loop (for example in a spare extension cable), so that opening it acts exactly like pressing STOP, including the manual RESET requirement?
> 6. Are there limits on added resistance, cable length or extra connectors in the loop?
> 7. Would such a modification affect the warranty, and would it affect compliance with the FDA variance conditions for US units? If it is not acceptable, is there an approved X-Laser accessory that lets an external device trigger the remote stop?
> 8. If a series relay is not supported, do you recommend any other external way to force the cube dark when the host computer hangs?
>
> Thank you.

## 6. Bench checks that need no wiring (optional, Nick's hands)

These only observe, with the laser dark or at low level on the target and a hand on the E-stop:

1. Photograph the Gen 1 interlock receptacle, the cable plugs at both ends and the E-stop box socket, straight on, to confirm pin count and read any markings.
2. Note whether the international jumper plug came with the unit (it should not, on a US unit).
3. Do not open plugs, measure pins, or fit adapters.

## Sources

- X-Laser US LaserCube manual, `/workspace/lasercube-tasks/us-manual.pdf`: p. 5 parts list (items 6, 7, 8), p. 6 rear-panel photo, p. 8 labels ("No user serviceable parts inside", certification 2013-V-0075), p. 13 to 14 setup (yellow Emergency Stop box, white light, green RESET).
- International USB LaserCube manual (2019), `/workspace/lasercube-import-research/lc2019.pdf`: p. 5 (jumper included), p. 6 photos.
- LaserCube guide (X-Laser copy): https://files.x-laser.com/Product_Manuals/Lasercube_Wifi_Manual.pdf ("safety jumper"; USB LaserCube hardware page, p. 7 of the PDF).
- CUBE2 (WiFi) owner's manual: https://www.laseros.com/wp-content/uploads/2021/05/CUBE2.manual-20210511-LD.pdf (same round interlock connector on the WiFi cube).
- LaserOS FAQ, GX12 on previous-generation cubes: https://www.laseros.com/faq/
- Wicked support, USB LaserCube parts list: https://wl.zendesk.com/hc/en-us/articles/4403314726169-USB-LaserCube
- X-Laser LaserCube FAQ (US interlock modification): https://www.xlaser.com/pages/lasercube-faq
- X-Laser LaserCube Remote Stop: https://www.xlaser.com/products/lasercube-remote-stop-e-stop
- X-Laser LaserCube Remote Stop Extension Cable: https://www.xlaser.com/products/lasercube-remote-stop-extension-cable-10m-30ft
- X-Laser LaserCube Remote Stop Splitter (powered, 6-pin ports): https://www.xlaser.com/products/lasercube-8-port-remote-stop-router
- LaserOS E-Stop Cable Kit: https://www.laseros.com/item/e-stop-extension-cable/
- LaserOS warranty page: https://www.laseros.com/warranty/
- Liberation forum, mixed interlocks: https://forum.liberationlaser.com/t/e-stop-for-mixed-interlocks-on-lasercube-ultras/2180
- Reddit r/LaserDock, connector type question: https://www.reddit.com/r/LaserDock/comments/hglzqu/lasercube_connector_type/
- Facebook group post, E-stop pinout question: https://www.facebook.com/groups/lasercube/posts/1582510859022930/
- 21 CFR 1040.10 (f)(3) remote interlock connector, (f)(10) manual reset: https://www.ecfr.gov/current/title-21/chapter-I/subchapter-J/part-1040/section-1040.10
- Repo: `docs/research/gen1-server-hang-keep-dark-watchdog.md` (T163), `docs/research/dark-output-and-estop-latch.md`
