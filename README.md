# FreeCam Phone

*Made by [Abdulkareem](https://www.linkedin.com/in/abdulkareem-alsaou/).*

Turn an Android phone into a webcam and microphone for Windows. Open source (MIT), with no accounts, no cloud and no telemetry. Video stays on your LAN or USB cable.

- **FreeCam Phone Camera** shows up as a webcam in the Windows Camera app, browsers, Zoom/Teams and OBS.
  - Windows 11: native Media Foundation virtual camera.
  - Windows 10 / legacy apps: DirectShow filter (built on [softcam](https://github.com/tshino/softcam), MIT).
- Connect over **Wi-Fi** with automatic discovery (mDNS), or over **USB** via `adb`. USB is preferred when both work, and the app reconnects automatically.
- Remote controls from the PC: switch camera, 480p/720p/1080p, 30/60 fps, torch, tap-to-focus, exposure, zoom, mic on/off, plus mirror.
- **Phone microphone** on the PC through a virtual audio cable (see below).
- Latency and fps are shown live in the Windows app.
- **No app needed:** scan a QR code and use the phone's browser as the camera (see below).

## Install

1. **Phone:** install `FreeCamPhone-x.y.z.apk` from the [Releases](../../releases) page and allow camera and microphone access. Keep the app open in the foreground. Hold the phone in landscape.
2. **PC:** run `FreeCamPhone-Setup-x.y.z.exe`. It needs admin rights because it registers the virtual camera DLLs. Then start **FreeCam Phone**.
3. **Wi-Fi:** keep the phone and PC on the same network. The phone appears in the device list within a few seconds.
4. **USB (optional, lower latency):** enable *Developer options → USB debugging* on the phone and install Google's [platform-tools](https://developer.android.com/tools/releases/platform-tools) (`adb`) on the PC. The app finds `adb` on `PATH`, in `%ANDROID_HOME%` or `%LOCALAPPDATA%\Android\Sdk`, or at the path you set in Settings.

Choose **FreeCam Phone Camera** as the camera in your app. While no phone is connected, the camera shows a "FreeCam Phone — waiting for phone" card instead of failing.

### Phone browser (no app install)

The Windows app shows a QR code under **Phone browser (no app)**. Scan it with the phone (same Wi-Fi network) and the page starts the camera and streams to the PC by itself. It takes over from any connected phone app.

- **First time only:** the browser warns that the connection isn't private. Browsers only allow camera access on HTTPS pages, and the PC uses its own self-signed certificate because no certificate authority can vouch for a LAN address. Tap *Advanced, then Proceed*, then allow camera access.
- Works with Chrome on Android and Safari 17+ on iPhone. Keep the page open with the screen on.
- Supports switching cameras, resolution, frame rate, flashlight, brightness, zoom and the phone's microphone (where the phone's browser exposes them). On the front camera, the flashlight button lights the phone screen white instead. Tap-to-focus needs the app.
- **Pause camera** shows a "Be right back" card in your call without disconnecting the phone.
- **Buttons on the phone:** Pause, Switch camera and Light work from the phone page too.
- **Sound check:** the app's microphone card shows a live level meter and switches the phone browser's noise suppression.
- **Effects:** background blur, virtual backgrounds (Dark, Purple, Sunset, Lights, a Green screen for keying in OBS, or your own picture: *Choose picture…* or drop one on the app window, up to 6 MB) and auto-framing (keeps your face centred) run on the phone with MediaPipe (Apache-2.0, copied into `docs/mp/`, loaded the first time you turn one on). Colour filters (Warm, Cool, Vivid, B&W, Soft skin, Brighten) run on the PC and work with every phone.
- **Presets:** save up to three looks (zoom, filter, background, auto-framing, mirror) in the app and switch between them.
- **Auto quality:** if the phone can't keep up, the page drops to 30 fps, then 720p, then 480p by itself; the app says so and offers to try again.
- **Battery:** the page keeps the phone awake and blacks out its screen after 30 s untouched (tap to show the camera).
- **Shortcuts that work in any app:** Ctrl+Alt+P pause, Ctrl+Alt+L flashlight / screen light, Ctrl+Alt+S switch camera, Ctrl+Alt+1/2/3 zoom, Ctrl+Alt+B background blur, Ctrl+Alt+F1/F2/F3 presets.
- The URL contains a secret token, so other devices on the network can't stream into your camera. The installer opens TCP port 47810 for private networks only.
- **Allow this phone?** The first time a phone browser connects, the PC asks before using it (the code in brackets matches the one on the phone's screen). A leaked link alone isn't enough. **New link** makes a fresh QR code, stops the old links working, and forgets every allowed phone.
- The page runs only its own inline script (a content security policy blocks anything else) and uses no outside libraries: it speaks the few MQTT messages it needs itself.

**Anywhere (internet):** switch the QR code to *Anywhere (internet)* to use a phone that isn't on the PC's Wi-Fi (another network or mobile data). The page then loads from GitHub Pages (no certificate warning), and the phone and PC swap a WebRTC offer/answer through public MQTT brokers (`broker.emqx.io`, `broker.hivemq.com`, and `public.cloud.shiftr.io` on port 443 for networks that block other ports). Those messages are encrypted with a key from the secret after `#` in the link, which browsers never send to any server; the video itself goes straight from phone to PC. There is no relay server yet, so networks that block direct connections (some mobile carriers) won't connect.

### Microphone

Windows only lets kernel drivers create microphone devices. FreeCam Phone therefore plays the phone mic into a virtual audio cable:

1. Install [VB-CABLE](https://vb-audio.com/Cable/) (free; it's a separate driver, not part of this project).
2. In FreeCam Phone → Settings → **Phone audio to**, pick **CABLE Input** (the default).
3. In Zoom/Teams/Discord, select **CABLE Output** as the microphone.

A native "FreeCam Phone Microphone" device would need our own signed audio driver. That is possible future work and is not part of v1.

## Settings

Settings are saved in `%APPDATA%\FreeCamPhone\settings.toml`.

| Setting | Meaning |
|---|---|
| Virtual camera | `Auto` (MF on Win 11, DirectShow otherwise), `Media Foundation`, `DirectShow`, or `Both` |
| Mirror video | Flips the image horizontally for every app |
| Start with Windows | Starts minimised to the tray (HKCU Run key) |
| adb path | Leave empty to auto-detect |

Closing the window hides it to the tray. Use the tray's **Quit** to exit.

## Troubleshooting

**Settings › Connection doctor › Check** tests the network, firewall, internet servers, virtual camera and microphone output, and says what to fix.

| Symptom | Fix |
|---|---|
| Phone not listed on Wi-Fi | Same subnet? Some routers block multicast ("AP/client isolation"); use USB instead. Allow `freecam-phone.exe` through Windows Firewall (private networks). |
| USB device not listed | Run `adb devices`. The phone must show `device`, not `unauthorized` (accept the prompt on the phone). Set the adb path in Settings if it isn't found. |
| Camera missing in apps | Reinstall (registers the DLLs) or run `scripts\register-dev.ps1` as admin. Restart the app that uses the camera. On Windows 11 the MF camera only exists while FreeCam Phone is running. |
| "DirectShow camera busy" | Another softcam-based app is running. Close it and restart FreeCam Phone. |
| Black or placeholder image | Make sure the phone app is in the foreground with the screen on. |
| Image upside-down | Rotate the phone 180° (the app streams in landscape). |
| High latency | Use USB, 720p, or 30 fps. The phone's 5 GHz Wi-Fi helps. |
| QR page won't load | Phone and PC on the same network? The network must be set to *Private* in Windows, or allow `freecam-phone.exe` through the firewall. |
| No mic audio | Is VB-CABLE installed? Check **Phone audio to** and the mic toggle, and select *CABLE Output* in your app. |

## How it works

```
Android (Kotlin)                          Windows (Rust)
Camera2 ─► MediaCodec H.264 ─┐            freecam-phone.exe
AudioRecord 48k mono ────────┤  TCP       ├─ mDNS browse / adb forward, auto-reconnect
                             ▼  (LAN/USB) ├─ MF H.264 decoder MFT → NV12
              libphone_core.so (Rust) ───►├─ preview (egui) + tray
              TCP server, mDNS, protocol  ├─ framebus (shared memory) ─► freecam_vcam_mf.dll (Frame Server, Win 11)
                                          ├─ softcam sender ──────────► freecam_dshow.dll (DirectShow apps)
                                          └─ WASAPI ─► CABLE Input
```

A phone browser speaks the same protocol over a WebSocket: the receiver serves an HTTPS page (port 47810) that encodes H.264 with WebCodecs, and bridges each browser to a loopback port the connection manager treats like any phone. In internet mode the same page (docs/index.html, also on GitHub Pages) streams a WebRTC video track instead, with the protocol packets on a data channel; `remote.rs` answers through the brokers with str0m and feeds the same loopback bridge.

The wire protocol (`crates/protocol`) is one TCP connection carrying `[u8 type][u32 len][payload]` packets: Hello, VideoConfig, VideoFrame, AudioConfig, AudioFrame, Control, Stats, Ping/Pong. The phone is the server on port 47800 and advertises `_freecamphone._tcp`.

| Path | What |
|---|---|
| `crates/protocol` | Wire format plus the `freecam-dump` debug tool (writes `out.h264` / `out.pcm`) |
| `crates/phone-core` | Android cdylib: JNI, tokio TCP server, mDNS |
| `crates/receiver` | Windows app (`freecam-phone.exe`) |
| `crates/framebus` | Cross-process NV12 ring buffer, readable by the Frame Server (LOCAL SERVICE) |
| `crates/vcam-mf` | Media Foundation virtual camera media source (COM DLL) |
| `crates/vcam-dshow` | DirectShow filter + sender via softcam (git submodule) |
| `android/` | Kotlin app |

## Building from source

Requirements:
- Rust (stable, MSVC)
- Visual Studio Build Tools with the C++ workload and Windows SDK
- Android SDK + NDK and JDK 17+
- `cargo install cargo-ndk`
- `rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android`
- Inno Setup (for the installer)

```powershell
git clone --recursive https://github.com/IamAbood/FreeCam-Phone
cargo test --workspace                     # unit tests
cd android; .\gradlew assembleDebug        # APK (builds the Rust core via cargo-ndk)
.\scripts\build-release.ps1 -Version 0.1.0 # APK + installer into .\dist
```

For local testing without the installer, build release binaries and run `scripts\register-dev.ps1` from an elevated PowerShell. Use `-Unregister` to undo.

Debug the phone stream without the GUI:

```
adb forward tcp:47801 tcp:47800
cargo run -p protocol --bin freecam-dump -- 127.0.0.1 47801 10
ffplay out.h264
```

CI (`.github/workflows/ci.yml`) runs fmt, clippy and tests on Windows and builds the APK on every push. Pushing a `v*` tag runs `release.yml`, which builds the installer and APK and attaches both to a GitHub Release.

## Known limitations (v1)

- The phone app must stay in the foreground (Android blocks background camera use).
- The microphone goes through a third-party virtual cable, not a native device.
- Video decodes on the CPU (Media Foundation's software path, multi-threaded).
- The release APK is signed with the debug key. Add your own keystore before publishing to a store.

## License

MIT. Bundles softcam (MIT, © tshino) for the DirectShow filter.
