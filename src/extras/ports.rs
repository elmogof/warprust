//! Puertos TCP en escucha y el proceso que los ocupa.
//!
//! Linux: `/proc/net/tcp*` y los descriptores de `/proc/<pid>/fd` (sin
//! procesos). macOS: `lsof`. Windows: `netstat -ano` y `tasklist`.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    pub port: u16,
    pub pid: Option<u32>,
    pub process: String,
}

pub fn list() -> Result<Vec<Port>, String> {
    let mut v = imp::list()?;
    v.sort_by_key(|p| p.port);
    v.dedup_by_key(|p| p.port);
    Ok(v)
}

/// Termina un proceso.
pub fn kill(pid: u32) -> Result<(), String> {
    let pid = pid.to_string();
    if cfg!(windows) {
        super::output("taskkill", &["/PID", &pid, "/F"], None).map(|_| ())
    } else {
        super::output("kill", &[&pid], None).map(|_| ())
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Port;
    use std::collections::HashMap;

    pub fn list() -> Result<Vec<Port>, String> {
        let mut inodes: HashMap<u64, u16> = HashMap::new();
        for f in ["/proc/net/tcp", "/proc/net/tcp6"] {
            if let Ok(text) = std::fs::read_to_string(f) {
                for (port, inode) in parse_proc_net(&text) {
                    inodes.insert(inode, port);
                }
            }
        }
        let mut out: Vec<Port> = Vec::new();
        let mut found: HashMap<u64, (u32, String)> = HashMap::new();
        if let Ok(procs) = std::fs::read_dir("/proc") {
            for p in procs.flatten() {
                let Some(pid) = p.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                    continue;
                };
                let Ok(fds) = std::fs::read_dir(p.path().join("fd")) else {
                    continue;
                };
                for fd in fds.flatten() {
                    let Ok(link) = std::fs::read_link(fd.path()) else {
                        continue;
                    };
                    let l = link.to_string_lossy();
                    if let Some(n) = l.strip_prefix("socket:[").and_then(|r| r.strip_suffix(']'))
                        && let Ok(inode) = n.parse::<u64>()
                        && inodes.contains_key(&inode)
                    {
                        let name = std::fs::read_to_string(p.path().join("comm"))
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        found.insert(inode, (pid, name));
                    }
                }
            }
        }
        for (inode, port) in inodes {
            let (pid, process) = match found.remove(&inode) {
                Some((pid, name)) => (Some(pid), name),
                None => (None, "(otro usuario)".into()),
            };
            out.push(Port { port, pid, process });
        }
        Ok(out)
    }

    /// (puerto, inodo) de los sockets en LISTEN (estado 0A).
    pub fn parse_proc_net(text: &str) -> Vec<(u16, u64)> {
        text.lines()
            .skip(1)
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.len() < 10 || f[3] != "0A" {
                    return None;
                }
                let port = u16::from_str_radix(f[1].rsplit(':').next()?, 16).ok()?;
                Some((port, f[9].parse().ok()?))
            })
            .collect()
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Port;

    pub fn list() -> Result<Vec<Port>, String> {
        let text =
            super::super::output("lsof", &["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pcn"], None)?;
        let (mut pid, mut name) = (None, String::new());
        let mut out = Vec::new();
        for l in text.lines() {
            match l.split_at(1) {
                ("p", v) => pid = v.parse().ok(),
                ("c", v) => name = v.to_string(),
                ("n", v) => {
                    if let Some(port) = v.rsplit(':').next().and_then(|p| p.parse().ok()) {
                        out.push(Port {
                            port,
                            pid,
                            process: name.clone(),
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }
}

#[cfg(windows)]
mod imp {
    use super::Port;
    use std::collections::HashMap;

    pub fn list() -> Result<Vec<Port>, String> {
        let net = super::super::output("netstat", &["-ano", "-p", "TCP"], None)?;
        let mut names = HashMap::new();
        if let Ok(tl) = super::super::output("tasklist", &["/FO", "CSV", "/NH"], None) {
            for l in tl.lines() {
                let f: Vec<&str> = l.split("\",\"").collect();
                if f.len() > 1
                    && let Ok(pid) = f[1].trim_matches('"').parse::<u32>()
                {
                    names.insert(pid, f[0].trim_matches('"').to_string());
                }
            }
        }
        Ok(parse_netstat(&net)
            .into_iter()
            .map(|(port, pid)| Port {
                port,
                pid: Some(pid),
                process: names.get(&pid).cloned().unwrap_or_default(),
            })
            .collect())
    }

    /// Líneas «TCP 0.0.0.0:3000 0.0.0.0:0 LISTENING 1234» (el estado puede estar traducido).
    fn parse_netstat(text: &str) -> Vec<(u16, u32)> {
        text.lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.len() != 5 || !f[0].eq_ignore_ascii_case("tcp") {
                    return None;
                }
                // En escucha: la dirección remota es 0.0.0.0:0 o [::]:0.
                if !f[2].ends_with(":0") {
                    return None;
                }
                let port = f[1].rsplit(':').next()?.parse().ok()?;
                Some((port, f[4].parse().ok()?))
            })
            .collect()
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod imp {
    pub fn list() -> Result<Vec<super::Port>, String> {
        Err("no disponible en este sistema".into())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn parses_listening_sockets() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 00000000:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0\n   1: 0100007F:1F90 0100007F:D2F0 01 00000000:00000000 00:00000000 00000000  1000        0 99 1 0\n";
        assert_eq!(super::imp::parse_proc_net(t), vec![(3000, 4242)]);
    }

    #[test]
    fn finds_our_own_listener() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let all = super::list().unwrap();
        let me = all.iter().find(|p| p.port == port).expect("puerto propio");
        assert_eq!(me.pid, Some(std::process::id()));
    }
}
