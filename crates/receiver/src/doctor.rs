//! Connection doctor: checks what phones need to reach this PC and says, in plain
//! words, what to fix.

use crate::conn::{lock, Shared};
use std::net::UdpSocket;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Check {
    pub ok: bool,
    pub title: &'static str,
    pub detail: String,
}

fn check(ok: bool, title: &'static str, detail: impl Into<String>) -> Check {
    Check {
        ok,
        title,
        detail: detail.into(),
    }
}

/// Output of a console tool, without flashing a window.
fn run(cmd: &str, args: &[&str]) -> Option<String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = Command::new(cmd)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Runs the checks on a thread; results land in State::doctor.
pub fn spawn(shared: Arc<Shared>) {
    {
        let mut st = lock(&shared.state);
        if st.doctor_running {
            return;
        }
        st.doctor_running = true;
    }
    shared.repaint();
    std::thread::spawn(move || {
        let checks = checks(&shared);
        let mut st = lock(&shared.state);
        st.doctor = Some(checks);
        st.doctor_running = false;
        drop(st);
        shared.repaint();
    });
}

fn checks(shared: &Shared) -> Vec<Check> {
    // Right after start the internet servers may still be connecting: give them a moment.
    for _ in 0..20 {
        let st = lock(&shared.state);
        if st.remote_ready || st.remote_error.is_some() {
            break;
        }
        drop(st);
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let st = lock(&shared.state).clone();
    let audio_device = lock(&shared.settings).audio_device.clone();
    let mut v = Vec::new();

    v.push(match crate::web::lan_ip() {
        Some(ip) => check(true, "Network", format!("This PC is at {ip}.")),
        None => check(
            false,
            "Network",
            "This PC isn't on a network. Connect it to Wi-Fi or a cable.",
        ),
    });

    // Windows blocks incoming connections on networks it calls Public.
    let category = run(
        "powershell",
        &[
            "-NoProfile",
            "-Command",
            "(Get-NetConnectionProfile).NetworkCategory -join ','",
        ],
    )
    .unwrap_or_default();
    if category.contains("Public") {
        v.push(check(
            false,
            "Network type",
            "Windows calls this network Public, which blocks phones on Wi-Fi. Open Windows Settings › Network & internet › your network, and choose Private.",
        ));
    } else if category.contains("Private") || category.contains("Domain") {
        v.push(check(
            true,
            "Network type",
            "Private, so phones on this Wi-Fi can connect.",
        ));
    }

    let rule = |name: &str| {
        run(
            "netsh",
            &[
                "advfirewall",
                "firewall",
                "show",
                "rule",
                &format!("name={name}"),
            ],
        )
        .is_some_and(|o| o.contains(name))
    };
    v.push(
        if rule("FreeCam Phone browser camera") && rule("FreeCam Phone internet camera") {
            check(true, "Firewall", "FreeCam Phone is allowed through Windows Firewall.")
        } else {
            check(
                false,
                "Firewall",
                "FreeCam Phone's firewall rules are missing. Run the installer again, or allow freecam-phone.exe in Windows Firewall.",
            )
        },
    );

    v.push(match (&st.web_error, st.web_url.is_empty()) {
        (Some(e), _) => check(false, "Phone page (Wi-Fi)", e.clone()),
        (None, true) => check(
            false,
            "Phone page (Wi-Fi)",
            "Not running: this PC has no network address.",
        ),
        (None, false) => check(
            true,
            "Phone page (Wi-Fi)",
            "Running. Scan the QR code on the same Wi-Fi.",
        ),
    });

    v.push(match (&st.remote_error, st.remote_ready) {
        (Some(e), _) => check(false, "Internet servers", e.clone()),
        (None, true) => check(
            true,
            "Internet servers",
            "Reachable, so internet mode can find this PC.",
        ),
        (None, false) => check(
            false,
            "Internet servers",
            "Still connecting. If this stays, a firewall or proxy may block them.",
        ),
    });

    let public = UdpSocket::bind(("0.0.0.0", 0))
        .ok()
        .and_then(|s| crate::remote::stun(&s));
    v.push(match public {
        Some(_) => check(true, "Direct connections", "This network lets the phone's video reach the PC over the internet."),
        None => check(
            false,
            "Direct connections",
            "The address servers didn't answer. This network may block the video in internet mode; use Wi-Fi mode or another network.",
        ),
    });

    let cam = lock(&shared.outputs).status.clone();
    v.push(if cam.contains("active") && !cam.contains("unavailable") {
        check(
            true,
            "Virtual camera",
            "Ready: pick FreeCam Phone Camera in your app.",
        )
    } else {
        check(
            false,
            "Virtual camera",
            format!("{cam}. Reinstalling FreeCam Phone registers it again."),
        )
    });

    v.push(if audio_device.is_empty() {
        check(true, "Phone microphone", "Off. Choose where its sound goes under Phone audio to.")
    } else if crate::audio::render_devices().contains(&audio_device) {
        check(true, "Phone microphone", format!("Plays into {audio_device}."))
    } else {
        check(
            false,
            "Phone microphone",
            format!("{audio_device} isn't installed. Install VB-CABLE (vb-audio.com/Cable), then restart FreeCam Phone."),
        )
    });
    v
}
