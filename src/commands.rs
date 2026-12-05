//! Paleta de comandos (`Ctrl+Shift+P`) y cuadro de texto para renombrar.
//!
//! La lista se construye al abrirla (grupos, pestañas y acciones) y se filtra
//! con una búsqueda difusa: "tiapi" encuentra «Tienda › api».

use crate::config::{ACTIONS, Action};
use std::path::PathBuf;

use crate::layout::PaneId;

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    GoTo(usize, usize),
    FocusPane(PaneId),
    Favorite(usize),
    Run(Action),
    GroupColor(usize),
    MoveTabToGroup(usize),
    MoveTabToNewGroup,
    MoveGroup(isize),
    CloseGroup,
    EditStartup,
    Theme(String),
    ReloadConfig,
    SaveSession,
    /// Comando del historial: Enter lo escribe, Mayús+Enter lo ejecuta.
    History(String),
    /// Configuración de lanzamiento de `warprust.toml`.
    Launch(usize),
    /// Fase 4.
    Extra(Extra),
    /// Varios comandos seguidos (los menús contextuales los usan para
    /// seleccionar primero el grupo, la pestaña o el panel).
    Seq(Vec<Command>),
    /// Pide confirmación antes de ejecutar el comando.
    Ask(String, Box<Command>),
    CloseGroupAt(usize),
    CloseTabAt(usize, usize),
    ClosePaneId(PaneId),
    RenameGroupAt(usize),
    RenameTabAt(usize, usize),
    SetGroupColor(usize, usize),
    ExplorerSelect(usize),
    /// Abre una pestaña (o divide) en esa carpeta.
    OpenDir(PathBuf, bool),
    /// Escribe `cd <carpeta>` en el panel con foco y lo ejecuta.
    CdTo(PathBuf),
    /// Muestra el archivo o carpeta en el explorador de archivos del sistema.
    Reveal(PathBuf),
    /// Abre el archivo con el programa predeterminado.
    OpenPath(PathBuf),
    CopyText(String),
    /// Pegar este texto (tras confirmar que tiene varias líneas).
    PasteText(PaneId, String),
    /// Guardar un ajuste en config.toml: clave y valor en TOML.
    Setting(String, String),
    /// Elegir tema desde los ajustes.
    ThemeMenu,
    /// Pedir el nombre de la fuente.
    FontPrompt,
    PinGroup(usize),
    /// Color propio de una pestaña: (grupo, pestaña, color).
    SetTabColor(usize, usize, usize),
    Ungroup(usize),
    CloseOtherGroups(usize),
    CloseGroupsBelow(usize),
    /// Pestaña nueva con este programa (PowerShell, bash, WSL…).
    NewShell(Vec<String>),
    DefaultShellMenu,
    SetDefaultShell(Vec<String>),
    /// Acción del menú «⋮» de un bloque.
    BlockOp(PaneId, u32, BlockOp),
}

/// Acciones del menú de un bloque.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BlockOp {
    Copy,
    CopyOutput,
    CopyFiltered,
    CopyCommand,
    CopyCwd,
    CopyBranch,
    Filter,
    Fold,
    Rerun,
    Top,
    Bottom,
}

/// Elecciones en las listas de los extras.
#[derive(Clone, Debug, PartialEq)]
pub enum Extra {
    Port(usize),
    KillPort(usize),
    OpenPort(usize),
    Container(usize),
    DockerOp(usize, usize),
    Workflow(usize),
    /// Escribir este texto en el panel (sin ejecutarlo).
    Insert(String),
    Noop,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    /// Texto secundario a la derecha (atajo, «grupo», ...).
    pub hint: String,
    pub command: Command,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptPurpose {
    RenameGroup(usize),
    RenameTab(usize, usize),
    StartupCommand(PaneId),
    WorkflowParam,
    AiRequest,
    FontFamily,
}

pub enum Overlay {
    Palette {
        query: String,
        items: Vec<Item>,
        /// Índices de `items` que encajan, ordenados por puntuación.
        filtered: Vec<usize>,
        selected: usize,
        /// Texto de ayuda con la búsqueda vacía.
        placeholder: String,
        /// `Some((x, y))`: menú contextual en esa posición, sin búsqueda.
        at: Option<(i32, i32)>,
    },
    /// Pregunta de sí o no; Enter confirma, Esc cancela.
    Confirm { message: String, command: Command },
    Prompt {
        title: String,
        text: String,
        purpose: PromptPurpose,
    },
}

/// Resultado de una tecla dentro del overlay.
pub enum Outcome {
    Keep,
    Command(Command),
    Submit(PromptPurpose, String),
}

impl Overlay {
    pub fn palette(items: Vec<Item>) -> Self {
        Self::list(items, "Busca un grupo, una pestaña o una acción")
    }

    /// Lista filtrable con su propio texto de ayuda (historial, lanzadores).
    pub fn list(items: Vec<Item>, placeholder: impl Into<String>) -> Self {
        let filtered = (0..items.len()).collect();
        Overlay::Palette {
            query: String::new(),
            items,
            filtered,
            selected: 0,
            placeholder: placeholder.into(),
            at: None,
        }
    }

    /// Menú contextual en la posición del ratón.
    pub fn menu(items: Vec<Item>, x: i32, y: i32) -> Self {
        let filtered = (0..items.len()).collect();
        Overlay::Palette {
            query: String::new(),
            items,
            filtered,
            selected: 0,
            placeholder: String::new(),
            at: Some((x, y)),
        }
    }

    pub fn confirm(message: impl Into<String>, command: Command) -> Self {
        Overlay::Confirm {
            message: message.into(),
            command,
        }
    }

    pub fn prompt(
        title: impl Into<String>,
        text: impl Into<String>,
        purpose: PromptPurpose,
    ) -> Self {
        Overlay::Prompt {
            title: title.into(),
            text: text.into(),
            purpose,
        }
    }

    pub fn type_text(&mut self, s: &str) {
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        match self {
            Overlay::Palette { at: Some(_), .. } | Overlay::Confirm { .. } => {}
            Overlay::Palette { query, .. } => {
                query.push_str(&s);
                self.refilter();
            }
            Overlay::Prompt { text, .. } => text.push_str(&s),
        }
    }

    pub fn backspace(&mut self) {
        match self {
            Overlay::Palette { at: Some(_), .. } | Overlay::Confirm { .. } => {}
            Overlay::Palette { query, .. } => {
                query.pop();
                self.refilter();
            }
            Overlay::Prompt { text, .. } => {
                text.pop();
            }
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        if let Overlay::Palette {
            filtered, selected, ..
        } = self
            && !filtered.is_empty()
        {
            let n = filtered.len() as isize;
            *selected = (*selected as isize + delta).rem_euclid(n) as usize;
        }
    }

    pub fn select_index(&mut self, i: usize) {
        if let Overlay::Palette { selected, .. } = self {
            *selected = i;
        }
    }

    pub fn accept(&self) -> Outcome {
        match self {
            Overlay::Palette {
                items,
                filtered,
                selected,
                ..
            } => filtered.get(*selected).map_or(Outcome::Keep, |&i| {
                Outcome::Command(items[i].command.clone())
            }),
            Overlay::Prompt { text, purpose, .. } => {
                Outcome::Submit(*purpose, text.trim().to_string())
            }
            Overlay::Confirm { command, .. } => Outcome::Command(command.clone()),
        }
    }

    fn refilter(&mut self) {
        if let Overlay::Palette {
            query,
            items,
            filtered,
            selected,
            ..
        } = self
        {
            let mut scored: Vec<(i32, usize)> = items
                .iter()
                .enumerate()
                .filter_map(|(i, it)| fuzzy_score(query, &it.label).map(|s| (s, i)))
                .collect();
            scored.sort_by_key(|&(s, i)| (-s, i));
            *filtered = scored.into_iter().map(|(_, i)| i).collect();
            *selected = 0;
        }
    }
}

/// Puntuación de coincidencia difusa (subsecuencia, sin distinguir mayúsculas
/// ni acentos comunes). `None` si no coincide.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(fold)
        .collect();
    if q.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.chars().map(fold).collect();
    let mut score = 0;
    let mut qi = 0;
    let mut prev_match: Option<usize> = None;
    for (ti, &c) in t.iter().enumerate() {
        if qi < q.len() && c == q[qi] {
            let word_start = ti == 0 || !t[ti - 1].is_alphanumeric();
            score += 10;
            if word_start {
                score += 8;
            }
            if prev_match == Some(ti.wrapping_sub(1)) {
                score += 6;
            }
            prev_match = Some(ti);
            qi += 1;
        }
    }
    (qi == q.len()).then(|| score - t.len() as i32 / 4)
}

fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'á' | 'à' | 'ä' | 'â' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        c => c,
    }
}

/// Acciones que tiene sentido ofrecer en la paleta (las de ir a la pestaña N no).
pub fn action_items(hint: impl Fn(Action) -> Option<String>) -> Vec<Item> {
    ACTIONS
        .iter()
        .filter(|(_, a, ..)| !matches!(a, Action::GoToTab(_) | Action::CommandPalette))
        .map(|(_, action, label, _)| Item {
            label: label.to_string(),
            hint: hint(*action).unwrap_or_default(),
            command: Command::Run(*action),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_prefers_word_starts_and_ignores_accents() {
        assert!(fuzzy_score("tiapi", "Tienda › api").is_some());
        assert!(fuzzy_score("xyz", "Tienda › api").is_none());
        assert!(fuzzy_score("pestana", "Nueva pestaña").is_some());
        let a = fuzzy_score("np", "Nueva pestaña").unwrap();
        let b = fuzzy_score("np", "Renombrar pestaña").unwrap();
        assert!(a > b);
    }

    #[test]
    fn palette_filters_and_accepts() {
        let items = vec![
            Item {
                label: "Tienda › api".into(),
                hint: String::new(),
                command: Command::GoTo(0, 1),
            },
            Item {
                label: "Blog › front".into(),
                hint: String::new(),
                command: Command::GoTo(1, 0),
            },
        ];
        let mut o = Overlay::palette(items);
        o.type_text("blog");
        assert!(matches!(o.accept(), Outcome::Command(Command::GoTo(1, 0))));
        o.backspace();
        o.backspace();
        o.backspace();
        o.backspace();
        o.move_selection(1);
        assert!(matches!(o.accept(), Outcome::Command(Command::GoTo(1, 0))));
    }
}
