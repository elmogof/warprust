//! RAM por pestaña: suma la memoria del shell de cada panel y de todo lo que
//! cuelga de él (node/webpack, java, cargo…), y la de warprust mismo.
//!
//! El Administrador de tareas agrupa todo bajo «warprust (N)»; aquí se separa
//! por pestaña para saber cuál es la que pesa.
//!
//! Coste: un único hilo que duerme casi siempre. Cada pocos segundos toma una
//! instantánea de la lista de procesos (una llamada en Windows, `/proc` en
//! Linux), recorre el árbol desde cada shell y pregunta la memoria solo a los
//! procesos de esos árboles. La UI solo se despierta si cambia algo visible.
//!
//! Qué se mide: el **conjunto de trabajo privado** en Windows (la columna
//! «Memoria» del Administrador de tareas) y `RssAnon` en Linux. En otros
//! sistemas el monitor no arranca.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::layout::PaneId;

/// Cada cuánto se mide.
pub const INTERVAL: Duration = Duration::from_secs(3);
/// Procesos que se listan por pestaña en el desglose.
const TOP: usize = 6;

/// Memoria del árbol de un shell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Suma de todos los procesos del árbol, en bytes.
    pub total: u64,
    /// Desglose por nombre de ejecutable: (nombre, cuántos, bytes), de mayor a menor.
    pub procs: Vec<(String, u32, u64)>,
}

impl Usage {
    /// «node ×3 1.4 GB · java 300 MB · pwsh 80 MB»
    pub fn breakdown(&self) -> String {
        self.procs
            .iter()
            .map(|(name, n, b)| {
                if *n > 1 {
                    format!("{name} ×{n} {}", format_bytes(*b))
                } else {
                    format!("{name} {}", format_bytes(*b))
                }
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// Resultado de una medición.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Por panel: su shell y descendientes.
    pub panes: HashMap<PaneId, Usage>,
    /// warprust solo (el proceso de la interfaz).
    pub own: u64,
    /// warprust y todo lo que ha lanzado (lo que suma el Administrador de tareas).
    pub all: u64,
}

impl Snapshot {
    /// Lo que se ve en pantalla: si no cambia, no hace falta redibujar.
    fn signature(&self) -> Vec<String> {
        let mut ids: Vec<&PaneId> = self.panes.keys().collect();
        ids.sort();
        let mut s = vec![format_bytes(self.own), format_bytes(self.all)];
        for id in ids {
            let u = &self.panes[id];
            s.push(format!("{id}:{}:{}", format_bytes(u.total), u.breakdown()));
        }
        s
    }
}

type Roots = Arc<Mutex<Vec<(PaneId, u32)>>>;

/// Hilo de medición. Se detiene solo cuando la UI deja de aceptar resultados.
pub struct Monitor {
    roots: Roots,
    active: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    /// Arranca el hilo. `deliver` recibe cada medición que cambia algo
    /// visible; si devuelve `false` (la ventana se cerró) el hilo termina.
    pub fn spawn(deliver: impl Fn(Snapshot) -> bool + Send + 'static) -> Self {
        let roots = Roots::default();
        let active = Arc::new(AtomicBool::new(true));
        if !SUPPORTED {
            return Self {
                roots,
                active,
                thread: None,
            };
        }
        let shared = Arc::clone(&roots);
        let on = Arc::clone(&active);
        let thread = thread::Builder::new()
            .name("warprust-mem".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                let mut last = Vec::new();
                loop {
                    // Desactivado en los ajustes: no se mide nada.
                    if !on.load(Ordering::Relaxed) {
                        last.clear();
                        thread::park();
                        continue;
                    }
                    let list = shared.lock().map(|r| r.clone()).unwrap_or_default();
                    let snap = sample(&list);
                    let sig = snap.signature();
                    if sig != last {
                        last = sig;
                        if !deliver(snap) {
                            return;
                        }
                    }
                    thread::park_timeout(INTERVAL);
                }
            })
            .ok();
        Self {
            roots,
            active,
            thread,
        }
    }

    /// Activa o pausa las mediciones (ajuste `show_memory`).
    pub fn set_active(&self, on: bool) {
        if self.active.swap(on, Ordering::Relaxed) != on
            && let Some(t) = &self.thread
        {
            t.thread().unpark();
        }
    }

    /// Paneles vivos y el PID de su shell. Despierta al hilo para que una
    /// pestaña nueva tenga cifra enseguida.
    pub fn set_roots(&self, roots: Vec<(PaneId, u32)>) {
        if let Ok(mut r) = self.roots.lock() {
            if *r == roots {
                return;
            }
            *r = roots;
        }
        if let Some(t) = &self.thread {
            t.thread().unpark();
        }
    }

    /// ¿Hay mediciones en este sistema?
    pub fn supported(&self) -> bool {
        self.thread.is_some()
    }
}

/// «22 MB», «1.4 GB». Como el Administrador de tareas, en múltiplos de 1024.
pub fn format_bytes(b: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = b as f64 / MB;
    if mb >= 1000.0 {
        let gb = mb / 1024.0;
        if gb >= 10.0 {
            format!("{gb:.0} GB")
        } else {
            format!("{gb:.1} GB")
        }
    } else if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

/// Un proceso de la instantánea.
struct Proc {
    pid: u32,
    ppid: u32,
    name: String,
}

/// Memoria de un proceso y cuándo nació (para descartar PIDs reutilizados).
#[derive(Clone, Copy)]
struct Info {
    bytes: u64,
    start: u64,
}

fn sample(roots: &[(PaneId, u32)]) -> Snapshot {
    let procs = os::list();
    let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, p) in procs.iter().enumerate() {
        // El proceso «inactivo» de Windows (PID 0) se tiene por padre a sí mismo.
        if p.pid != p.ppid {
            children.entry(p.ppid).or_default().push(i);
        }
    }
    let by_pid: HashMap<u32, usize> = procs.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    let mut cache: HashMap<u32, Option<Info>> = HashMap::new();
    let mut info = |pid: u32| *cache.entry(pid).or_insert_with(|| os::info(pid));

    // Recorre el árbol desde `root` y devuelve (índice, bytes) de cada proceso vivo.
    let mut tree = |root: u32| -> Vec<(usize, u64)> {
        let mut out = Vec::new();
        let Some(&ri) = by_pid.get(&root) else {
            return out;
        };
        let Some(ri_info) = info(root) else {
            return out;
        };
        let mut stack = vec![(ri, ri_info)];
        while let Some((i, inf)) = stack.pop() {
            out.push((i, inf.bytes));
            for &c in children
                .get(&procs[i].pid)
                .map(Vec::as_slice)
                .unwrap_or(&[])
            {
                if let Some(ci) = info(procs[c].pid)
                    // Un hijo no puede ser más viejo que su padre: si lo es,
                    // el PID del padre se reutilizó y no es de este árbol.
                    && (ci.start == 0 || inf.start == 0 || ci.start >= inf.start)
                {
                    stack.push((c, ci));
                }
            }
        }
        out
    };

    let mut snap = Snapshot::default();
    for &(id, pid) in roots {
        if pid == 0 {
            continue;
        }
        let nodes = tree(pid);
        let mut by_name: HashMap<&str, (u32, u64)> = HashMap::new();
        for &(i, b) in &nodes {
            let e = by_name.entry(procs[i].name.as_str()).or_default();
            e.0 += 1;
            e.1 += b;
        }
        let mut list: Vec<(String, u32, u64)> = by_name
            .into_iter()
            .map(|(n, (c, b))| (n.to_string(), c, b))
            .collect();
        list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        list.truncate(TOP);
        let total = nodes.iter().map(|(_, b)| b).sum();
        snap.panes.insert(id, Usage { total, procs: list });
    }
    let me = std::process::id();
    snap.own = os::info(me).map_or(0, |i| i.bytes);
    snap.all = tree(me).iter().map(|(_, b)| b).sum::<u64>().max(snap.own);
    snap
}

/// Nombre sin ruta ni «.exe».
#[allow(dead_code)]
fn short_name(s: &str) -> String {
    let base = s.rsplit(['\\', '/']).next().unwrap_or(s);
    let base = base
        .strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".EXE"))
        .unwrap_or(base);
    base.to_string()
}

#[cfg(any(windows, target_os = "linux"))]
const SUPPORTED: bool = true;
#[cfg(not(any(windows, target_os = "linux")))]
const SUPPORTED: bool = false;

#[cfg(windows)]
mod os {
    use super::{Info, Proc, short_name};
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub(super) fn list() -> Vec<Proc> {
        let mut out = Vec::new();
        // SAFETY: llamadas Win32 documentadas; el handle se cierra al final y
        // `PROCESSENTRY32W` se inicializa con su tamaño como exige la API.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return out;
            }
            let mut e: PROCESSENTRY32W = zeroed();
            e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e) != 0;
            while ok {
                let len = e
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..len]);
                out.push(Proc {
                    pid: e.th32ProcessID,
                    ppid: e.th32ParentProcessID,
                    name: short_name(&name),
                });
                ok = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
        }
        out
    }

    pub(super) fn info(pid: u32) -> Option<Info> {
        // SAFETY: el handle se comprueba y se cierra; las estructuras se
        // pasan con su tamaño real.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            // Conjunto de trabajo privado (Windows 10 1809+); si no, el total.
            let mut ex2: PROCESS_MEMORY_COUNTERS_EX2 = zeroed();
            ex2.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
            let bytes = if K32GetProcessMemoryInfo(h, (&raw mut ex2).cast(), ex2.cb) != 0 {
                Some(ex2.PrivateWorkingSetSize as u64)
            } else {
                let mut pmc: PROCESS_MEMORY_COUNTERS = zeroed();
                pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                (K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb) != 0)
                    .then_some(pmc.WorkingSetSize as u64)
            };
            let mut t: [FILETIME; 4] = zeroed();
            let start = if GetProcessTimes(h, &mut t[0], &mut t[1], &mut t[2], &mut t[3]) != 0 {
                ((t[0].dwHighDateTime as u64) << 32) | t[0].dwLowDateTime as u64
            } else {
                0
            };
            CloseHandle(h);
            bytes.map(|bytes| Info { bytes, start })
        }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use super::{Info, Proc};

    pub(super) fn list() -> Vec<Proc> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        dir.flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter_map(|pid| {
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                let (name, ppid, _) = parse_stat(&stat)?;
                Some(Proc { pid, ppid, name })
            })
            .collect()
    }

    pub(super) fn info(pid: u32) -> Option<Info> {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        let kb = status
            .lines()
            .find_map(|l| l.strip_prefix("RssAnon:"))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0);
        let start = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|s| parse_stat(&s))
            .map_or(0, |(_, _, start)| start);
        Some(Info {
            bytes: kb * 1024,
            start,
        })
    }

    /// (nombre, ppid, momento de inicio) de `/proc/<pid>/stat`. El nombre va
    /// entre paréntesis y puede contener espacios, así que se corta en el último `)`.
    pub(super) fn parse_stat(s: &str) -> Option<(String, u32, u64)> {
        let open = s.find('(')?;
        let close = s.rfind(')')?;
        let name = s.get(open + 1..close)?.to_string();
        let rest: Vec<&str> = s.get(close + 1..)?.split_whitespace().collect();
        // Tras el nombre: estado(0) ppid(1) … starttime(19).
        let ppid = rest.get(1)?.parse().ok()?;
        let start = rest.get(19).and_then(|v| v.parse().ok()).unwrap_or(0);
        Some((name, ppid, start))
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod os {
    use super::{Info, Proc};
    pub(super) fn list() -> Vec<Proc> {
        Vec::new()
    }
    pub(super) fn info(_pid: u32) -> Option<Info> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_task_manager() {
        assert_eq!(format_bytes(22 * 1024 * 1024), "22 MB");
        assert_eq!(format_bytes(5 * 1024 * 1024 + 512 * 1024), "5.5 MB");
        assert_eq!(format_bytes(383 * 1024 * 1024), "383 MB");
        assert_eq!(format_bytes(1434 * 1024 * 1024), "1.4 GB");
        assert_eq!(format_bytes(21 * 1024 * 1024 * 1024), "21 GB");
    }

    #[test]
    fn short_names() {
        assert_eq!(short_name("node.exe"), "node");
        assert_eq!(short_name(r"C:\Program Files\Java\bin\java.exe"), "java");
        assert_eq!(short_name("pwsh"), "pwsh");
    }

    #[test]
    fn breakdown_groups_by_name() {
        let u = Usage {
            total: 0,
            procs: vec![
                ("node".into(), 3, 1500 * 1024 * 1024),
                ("java".into(), 1, 300 * 1024 * 1024),
            ],
        };
        assert_eq!(u.breakdown(), "node ×3 1.5 GB · java 300 MB");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parses_stat_with_spaces_in_name() {
        let s = "1234 (my (odd) proc) S 42 1 1 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 98765 0 0";
        let (name, ppid, start) = os::parse_stat(s).unwrap();
        assert_eq!(name, "my (odd) proc");
        assert_eq!(ppid, 42);
        assert_eq!(start, 98765);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn measures_a_child_tree() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let snap = sample(&[(7, std::process::id())]);
        let _ = child.kill();
        let _ = child.wait();
        let u = &snap.panes[&7];
        assert!(u.total > 0);
        assert!(u.procs.iter().any(|(n, ..)| n == "sleep"));
        assert!(snap.own > 0 && snap.all >= snap.own);
    }
}
