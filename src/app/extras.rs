//! Fase 4 en la aplicación: puertos, Docker, flujos de trabajo,
//! autocompletado e IA. Todo desactivado por defecto (`[extras]`).

use std::path::PathBuf;

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::TermMode;

use super::{App, UserEvent};
use crate::blocks;
use crate::commands::{Command, Extra, Item, Overlay, PromptPurpose};
use crate::config::Action;
use crate::extras::{self, Done, ai, complete, docker, ports, workflows};
use crate::layout::PaneId;
use crate::workspace::PaneSpec;

/// Datos de la última lista abierta (se sueltan al abrir otra).
#[derive(Default)]
pub struct ExtraState {
    ports: Vec<ports::Port>,
    containers: Vec<docker::Container>,
    workflows: Vec<workflows::Workflow>,
    /// Flujo con parámetros a medio rellenar.
    fill: Option<Fill>,
}

struct Fill {
    command: String,
    params: Vec<String>,
    values: Vec<(String, String)>,
}

const OPS_RUNNING: &[docker::Op] = &[
    docker::Op::Logs,
    docker::Op::Shell,
    docker::Op::Restart,
    docker::Op::Stop,
];
const OPS_STOPPED: &[docker::Op] = &[docker::Op::Start, docker::Op::Logs];

impl App {
    /// ¿Está activado el extra que necesita la acción? (las demás, siempre).
    pub(super) fn extra_enabled(&self, a: Action) -> bool {
        let x = &self.config.extras;
        match a {
            Action::Ports => x.ports,
            Action::Docker => x.docker,
            Action::Workflows => x.workflows,
            Action::Complete => x.completion,
            Action::AiCommand | Action::AiExplain => x.ai.enabled,
            _ => true,
        }
    }

    fn deliver(&self) -> impl FnOnce(Done) + Send + 'static {
        let proxy = self.proxy.clone();
        move |d| {
            let _ = proxy.send_event(UserEvent::Extra(Box::new(d)));
        }
    }

    pub(super) fn perform_extra(&mut self, action: Action) {
        if !self.extra_enabled(action) {
            let key = match action {
                Action::Ports => "ports = true",
                Action::Docker => "docker = true",
                Action::Workflows => "workflows = true",
                Action::Complete => "completion = true",
                _ => "[extras.ai] enabled = true",
            };
            self.notice = Some(format!(
                "Desactivado: actívalo en config.toml ([extras] {key})"
            ));
            return;
        }
        match action {
            Action::Ports => {
                self.notice = Some("Buscando puertos en uso…".into());
                extras::background(|| Done::Ports(ports::list()), self.deliver());
            }
            Action::Docker => {
                self.notice = Some("Consultando Docker…".into());
                extras::background(|| Done::Docker(docker::list()), self.deliver());
            }
            Action::Workflows => self.open_workflows(),
            Action::Complete => self.complete(),
            Action::AiCommand => {
                self.overlay = Some(Overlay::prompt(
                    "IA: describe lo que quieres hacer (el comando se escribe, no se ejecuta)",
                    "",
                    PromptPurpose::AiRequest,
                ));
            }
            Action::AiExplain => self.ai_explain(),
            _ => {}
        }
    }

    pub(super) fn on_extra(&mut self, done: Done) {
        if self.notice.as_deref().is_some_and(|n| n.ends_with('…')) {
            self.notice = None;
        }
        match done {
            Done::Ports(Ok(list)) => {
                if list.is_empty() {
                    self.notice = Some("No hay puertos TCP en escucha".into());
                } else {
                    let items = list
                        .iter()
                        .enumerate()
                        .map(|(i, p)| Item {
                            label: format!(":{:<6} {}", p.port, p.process),
                            hint: p.pid.map(|pid| format!("pid {pid}")).unwrap_or_default(),
                            command: Command::Extra(Extra::Port(i)),
                        })
                        .collect();
                    self.x.ports = list;
                    self.overlay = Some(Overlay::list(items, "Puertos en escucha"));
                }
            }
            Done::Docker(Ok(list)) => {
                if list.is_empty() {
                    self.notice = Some("No hay contenedores".into());
                } else {
                    let items = list
                        .iter()
                        .enumerate()
                        .map(|(i, c)| Item {
                            label: format!("{} {}", if c.running() { "●" } else { "○" }, c.name),
                            hint: format!("{} · {}", c.image, c.status),
                            command: Command::Extra(Extra::Container(i)),
                        })
                        .collect();
                    self.x.containers = list;
                    self.overlay = Some(Overlay::list(items, "Contenedores de Docker"));
                }
            }
            Done::Ports(Err(e)) => self.notice = Some(format!("Puertos: {e}")),
            Done::Docker(Err(e)) => self.notice = Some(format!("Docker: {e}")),
            Done::Message(m) => self.notice = Some(m),
            Done::Ai(ask, Ok(text)) => match ask {
                ai::Ask::Command { .. } => {
                    self.insert_text(&text);
                    self.notice = Some("Revisa el comando y pulsa Enter para ejecutarlo".into());
                }
                ai::Ask::Explain { .. } => {
                    let items = wrap(&text, 66)
                        .into_iter()
                        .map(|line| Item {
                            label: line,
                            hint: String::new(),
                            command: Command::Extra(Extra::Noop),
                        })
                        .collect();
                    self.overlay = Some(Overlay::list(items, "Explicación de la IA · Esc cierra"));
                }
            },
            Done::Ai(_, Err(e)) => self.notice = Some(format!("IA: {e}")),
        }
        self.request_redraw();
    }

    pub(super) fn run_extra(&mut self, e: Extra) {
        match e {
            Extra::Port(i) => {
                let Some(p) = self.x.ports.get(i) else { return };
                let mut items = vec![Item {
                    label: format!("Abrir http://localhost:{}", p.port),
                    hint: String::new(),
                    command: Command::Extra(Extra::OpenPort(i)),
                }];
                if let Some(pid) = p.pid {
                    items.push(Item {
                        label: format!("Terminar {} (pid {pid})", p.process),
                        hint: "Enter confirma".into(),
                        command: Command::Extra(Extra::KillPort(i)),
                    });
                }
                self.overlay = Some(Overlay::list(items, format!("Puerto {}", p.port)));
            }
            Extra::OpenPort(i) => {
                if let Some(p) = self.x.ports.get(i)
                    && let Err(e) =
                        crate::context::open_url(&format!("http://localhost:{}", p.port))
                {
                    self.notice = Some(format!("No se pudo abrir el navegador: {e}"));
                }
            }
            Extra::KillPort(i) => {
                let Some(p) = self.x.ports.get(i).cloned() else {
                    return;
                };
                let Some(pid) = p.pid else { return };
                extras::background(
                    move || {
                        Done::Message(match ports::kill(pid) {
                            Ok(()) => format!("Terminado {} (puerto {})", p.process, p.port),
                            Err(e) => format!("No se pudo terminar: {e}"),
                        })
                    },
                    self.deliver(),
                );
            }
            Extra::Container(i) => {
                let Some(c) = self.x.containers.get(i) else {
                    return;
                };
                let ops = if c.running() {
                    OPS_RUNNING
                } else {
                    OPS_STOPPED
                };
                let items = ops
                    .iter()
                    .enumerate()
                    .map(|(k, op)| Item {
                        label: op.label().into(),
                        hint: String::new(),
                        command: Command::Extra(Extra::DockerOp(i, k)),
                    })
                    .collect();
                self.overlay = Some(Overlay::list(items, format!("{} ({})", c.name, c.image)));
            }
            Extra::DockerOp(i, k) => {
                let Some(c) = self.x.containers.get(i).cloned() else {
                    return;
                };
                let ops = if c.running() {
                    OPS_RUNNING
                } else {
                    OPS_STOPPED
                };
                let Some(&op) = ops.get(k) else { return };
                if let Some(cmd) = op.terminal_command(&c.name) {
                    self.open_command_tab(&cmd, &c.name);
                } else {
                    self.notice = Some(format!("{}: {}…", op.label(), c.name));
                    extras::background(
                        move || {
                            Done::Message(match op.run(&c.name) {
                                Ok(()) => format!("{}: {} hecho", op.label(), c.name),
                                Err(e) => format!("Docker: {e}"),
                            })
                        },
                        self.deliver(),
                    );
                }
            }
            Extra::Workflow(i) => {
                let Some(w) = self.x.workflows.get(i).cloned() else {
                    return;
                };
                let params = workflows::params(&w.command);
                if params.is_empty() {
                    self.insert_text(&w.command);
                } else {
                    self.x.fill = Some(Fill {
                        command: w.command,
                        params,
                        values: Vec::new(),
                    });
                    self.ask_next_param();
                }
            }
            Extra::Insert(text) => self.insert_text(&text),
            Extra::Noop => {}
        }
    }

    /// Pestaña nueva que ejecuta `cmd` en la carpeta del panel actual.
    fn open_command_tab(&mut self, cmd: &str, name: &str) {
        let spec = PaneSpec {
            cwd: self.focused_dir(),
            program: Vec::new(),
            run: Some(cmd.to_string()),
        };
        if let Some(id) = self.spawn_pane(spec) {
            self.ws.add_tab(id);
            if let Some(t) = self.ws.tab_mut() {
                t.name = Some(name.to_string());
            }
            self.dirty = true;
        }
    }

    /// Escribe texto en el panel con foco, sin ejecutarlo.
    pub(super) fn insert_text(&mut self, text: &str) {
        let Some(id) = self.ws.focused() else { return };
        self.on_typed(id);
        if let Some(p) = self.panes.get(&id) {
            p.session.term.lock().scroll_display(Scroll::Bottom);
            p.session.write(text.replace('\n', " ").into_bytes());
        }
    }

    // -------------------------------------------------------------------
    // Flujos de trabajo
    // -------------------------------------------------------------------

    fn open_workflows(&mut self) {
        let mut list = Vec::new();
        let mut errors = Vec::new();
        let project = self.focused_dir().and_then(|d| crate::launch::find(&d));
        for f in [Some(workflows::user_file()), project]
            .into_iter()
            .flatten()
        {
            match workflows::load(&f) {
                Ok(v) => list.extend(v),
                Err(e) => errors.push(e),
            }
        }
        if let Some(e) = errors.into_iter().next() {
            self.notice = Some(e);
        }
        if list.is_empty() {
            if self.notice.is_none() {
                self.notice = Some(format!(
                    "No hay flujos: añade [[workflow]] en {} o en warprust.toml",
                    workflows::user_file().display()
                ));
            }
            return;
        }
        let items = list
            .iter()
            .enumerate()
            .map(|(i, w)| Item {
                label: w.name.clone(),
                hint: w.description.clone().unwrap_or_else(|| w.command.clone()),
                command: Command::Extra(Extra::Workflow(i)),
            })
            .collect();
        self.x.workflows = list;
        self.overlay = Some(Overlay::list(items, "Flujos de trabajo"));
    }

    fn ask_next_param(&mut self) {
        let Some(f) = &self.x.fill else { return };
        let n = f.values.len();
        let Some(name) = f.params.get(n) else { return };
        self.overlay = Some(Overlay::prompt(
            format!("{} · «{name}» ({}/{})", f.command, n + 1, f.params.len()),
            "",
            PromptPurpose::WorkflowParam,
        ));
    }

    /// Respuesta a uno de los cuadros de texto de los extras.
    pub(super) fn submit_extra(&mut self, purpose: PromptPurpose, text: String) {
        match purpose {
            PromptPurpose::WorkflowParam => {
                let Some(f) = self.x.fill.as_mut() else {
                    return;
                };
                let name = f.params[f.values.len()].clone();
                f.values.push((name, text));
                if f.values.len() == f.params.len() {
                    let f = self.x.fill.take().expect("hay un flujo");
                    let cmd = workflows::fill(&f.command, &f.values);
                    self.insert_text(&cmd);
                } else {
                    self.ask_next_param();
                }
            }
            PromptPurpose::AiRequest => {
                if text.is_empty() {
                    return;
                }
                let shell = self
                    .config
                    .shell()
                    .map(|(p, _)| p)
                    .or_else(|| std::env::var("SHELL").ok())
                    .unwrap_or_else(|| {
                        if cfg!(windows) {
                            "powershell".into()
                        } else {
                            "sh".into()
                        }
                    });
                let cwd = self
                    .focused_dir()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default();
                self.ask_ai(ai::Ask::Command {
                    request: text,
                    shell,
                    cwd,
                });
            }
            _ => {}
        }
    }

    fn ask_ai(&mut self, ask: ai::Ask) {
        let cfg = self.config.extras.ai.clone();
        self.notice = Some("Preguntando a la IA…".into());
        extras::background(
            move || {
                let r = ai::ask(&cfg, &ask);
                Done::Ai(ask, r)
            },
            self.deliver(),
        );
    }

    fn ai_explain(&mut self) {
        match self.failed_block() {
            Some(ask) => self.ask_ai(ask),
            None => {
                self.notice =
                    Some("No hay ningún bloque con error (selecciona uno con Ctrl+↑)".into())
            }
        }
    }

    /// El bloque seleccionado o, si no, el último que falló.
    fn failed_block(&self) -> Option<ai::Ask> {
        let p = self.panes.get(&self.ws.focused()?)?;
        let term = p.session.term.lock();
        let log = p.session.blocks.lock().ok()?;
        let b = match p.view.selected {
            Some(s) => log.get(s),
            None => log
                .blocks
                .iter()
                .rev()
                .find(|b| b.exit.is_some_and(|c| c != 0)),
        }?;
        Some(ai::Ask::Explain {
            command: b.command.clone(),
            exit: b.exit.unwrap_or(0),
            output: blocks::block_output(&*term, b.id).unwrap_or_default(),
        })
    }

    // -------------------------------------------------------------------
    // Autocompletado
    // -------------------------------------------------------------------

    fn complete(&mut self) {
        let Some(id) = self.ws.focused() else { return };
        let Some((line, cwd)) = self.input_line(id) else {
            self.notice =
                Some("Autocompletar necesita la integración de shell y estar en el prompt".into());
            return;
        };
        let cwd = cwd.unwrap_or_else(|| PathBuf::from("."));
        let history: Vec<String> = crate::history::load(
            &crate::history::path(),
            &crate::history::project_of(&cwd),
            300,
        )
        .into_iter()
        .map(|e| e.command)
        .collect();
        let found = complete::candidates(&line, &cwd, &history);
        match found.len() {
            0 => self.notice = Some("Sin sugerencias".into()),
            1 => self.insert_raw(id, &found[0].insert),
            _ => {
                let items = found
                    .into_iter()
                    .map(|c| Item {
                        label: c.word,
                        hint: c.kind.into(),
                        command: Command::Extra(Extra::Insert(c.insert)),
                    })
                    .collect();
                self.overlay = Some(Overlay::list(items, "Autocompletar"));
            }
        }
    }

    fn insert_raw(&mut self, id: PaneId, text: &str) {
        if let Some(p) = self.panes.get(&id) {
            p.session.write(text.to_string().into_bytes());
        }
    }

    /// Lo escrito en el prompt hasta el cursor y la carpeta del panel.
    pub(super) fn input_line(&self, id: PaneId) -> Option<(String, Option<PathBuf>)> {
        let p = self.panes.get(&id)?;
        let report = p.session.report();
        let (line, col, hist) = report.input_start?;
        let term = p.session.term.lock();
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let now = term.grid().history_size();
        let line = line - (now - hist.min(now)) as i32;
        if line < -(now as i32) {
            return None;
        }
        let text = blocks::text_to_cursor(&*term, (line, col));
        drop(term);
        Some((text, p.session.current_dir()))
    }
}

/// Parte un texto en líneas de como mucho `width` caracteres.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.lines() {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > width {
                out.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn wraps_by_words() {
        assert_eq!(
            super::wrap("uno dos tres cuatro\n\ncinco", 9),
            vec!["uno dos", "tres", "cuatro", "", "cinco"]
        );
    }
}
