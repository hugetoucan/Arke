//! Use the installed client's peer list. Never probe a peer or resolve its name.
use std::collections::BTreeMap;
use std::io::Read as _;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) type Peers = Vec<(PathBuf, String, bool)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Issue {
    Missing,
    Disconnected,
    Unavailable,
}

pub(crate) fn computers() -> Result<Peers, Issue> {
    // Never search the currently browsed directory for an executable.
    let exe = PathBuf::from(std::env::var_os("ProgramFiles").ok_or(Issue::Missing)?)
        .join(r"Tailscale\tailscale.exe");
    if !exe.is_absolute() || !exe.is_file() {
        return Err(Issue::Missing);
    }
    peers(&status(exe).ok_or(Issue::Unavailable)?)
}

fn status(exe: PathBuf) -> Option<Vec<u8>> {
    let mut command = Command::new(exe);
    command
        .args(["status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = crate::platform::sys::without_console(&mut command)
        .spawn()
        .ok()?;
    // Drain stdout while waiting, since even a small network can fill the pipe.
    let pipe = child.stdout.take()?;
    let reader = std::thread::Builder::new()
        .name("tailscale-json".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            pipe.take(16 * 1024 * 1024).read_to_end(&mut bytes).ok()?;
            Some(bytes)
        });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(exit)) if exit.success() => return reader.ok()?.join().ok()?,
            Ok(Some(_)) => return None,
            Ok(None) if reader.is_ok() && start.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(40));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn peers(json: &[u8]) -> Result<Peers, Issue> {
    let data: serde_json::Value = serde_json::from_slice(json).map_err(|_| Issue::Unavailable)?;
    match data["BackendState"].as_str() {
        Some("Running") => {}
        Some("Stopped" | "NeedsLogin" | "NeedsMachineAuth" | "Starting") => {
            return Err(Issue::Disconnected);
        }
        _ => return Err(Issue::Unavailable),
    }
    let nodes = data["Peer"].as_object().ok_or(Issue::Unavailable)?;
    let mut by_ip = BTreeMap::new();
    for node in nodes.values() {
        let Some(online) = node["Online"].as_bool() else {
            continue;
        };
        if !matches!(
            node["OS"].as_str(),
            Some("windows" | "linux" | "macOS" | "freebsd" | "openbsd")
        ) {
            continue;
        }
        let Some(ip) = node["TailscaleIPs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str()?.parse::<Ipv4Addr>().ok())
            .find(|ip| matches!(ip.octets(), [100, 64..=127, _, _]))
        else {
            continue;
        };
        let name = node["HostName"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains(char::is_control))
            .map_or_else(|| ip.to_string(), str::to_owned);
        by_ip.insert(ip, (name, online));
    }
    let mut rows: Vec<_> = by_ip
        .into_iter()
        .map(|(ip, (name, online))| (PathBuf::from(format!(r"\\{ip}")), name, online))
        .collect();
    rows.sort_by_cached_key(|(_, name, online)| (!online, name.to_lowercase()));
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an active Tailscale client and an online desktop peer"]
    fn installed_client_lists_computers() {
        let rows = computers().unwrap();
        assert!(rows.iter().any(|row| row.2));
        assert!(
            rows.iter()
                .all(|(path, ..)| arke_core::net::share_server(path).is_some())
        );
    }

    #[test]
    fn online_computers_before_offline_with_tailnet_addresses() {
        let mut data = serde_json::json!({"BackendState":"Running","Peer":{
            "a":{"HostName":"NAS","OS":"linux","Online":true,"TailscaleIPs":["::1","100.65.1.2"]},
            "b":{"HostName":"Phone","OS":"iOS","Online":true,"TailscaleIPs":["100.65.1.3"]},
            "c":{"HostName":"PC","OS":"windows","Online":false,"TailscaleIPs":["100.65.1.4"]},
            "d":{"HostName":"Test","OS":"windows","Online":true,"TailscaleIPs":["192.168.0.5"]},
            "e":{"HostName":"Desktop","OS":"windows","Online":true,"TailscaleIPs":["100.65.1.5"]}
        }});
        assert_eq!(
            peers(data.to_string().as_bytes()).unwrap(),
            vec![
                (PathBuf::from(r"\\100.65.1.5"), "Desktop".into(), true),
                (PathBuf::from(r"\\100.65.1.2"), "NAS".into(), true),
                (PathBuf::from(r"\\100.65.1.4"), "PC".into(), false)
            ]
        );
        data["Peer"] = serde_json::json!({});
        assert_eq!(peers(data.to_string().as_bytes()), Ok(Vec::new()));
        data["BackendState"] = "Stopped".into();
        assert_eq!(peers(data.to_string().as_bytes()), Err(Issue::Disconnected));
        assert_eq!(peers(b"invalid"), Err(Issue::Unavailable));
    }
}
