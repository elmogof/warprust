//! Configuración del usuario: `~/.config/warprust/config.toml`.
//!
//! Todo es opcional: un archivo vacío (o inexistente) usa los valores por
//! defecto. La primera vez se escribe un `config.toml` comentado como guía.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::Deserialize;
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Familia de la fuente (si no existe se usa la primera monoespaciada conocida).
    pub font_family: Option<String>,
    /// Tamaño en puntos lógicos.
    pub font_size: f32,
    /// "oscuro", "claro" o el nombre de un archivo en `themes/`.
    pub theme: String,
    /// Líneas de historial por sesión.
    pub scrollback: usize,
    /// Programa y argumentos del shell; vacío = el del sistema.
    pub shell: Vec<String>,
    /// Permite a PowerShell informar de su directorio para restaurarlo.
    pub shell_integration: bool,
    /// Restaurar grupos, pestañas y paneles al abrir.
    pub restore_session: bool,
    /// Mostrar la barra lateral de grupos al abrir.
    pub sidebar: bool,
    /// Barra inferior con carpeta, rama, Node y resultado del último comando.
    pub status_bar: bool,
    /// RAM de cada pestaña (su shell y todo lo que lanza) y de warprust.
    pub show_memory: bool,
    /// Pedir confirmación antes de cerrar grupos, pestañas y paneles.
    pub confirm_close: bool,
    /// Copiar al portapapeles el texto que se selecciona con el ratón.
    pub copy_on_select: bool,
    /// Clic derecho en un panel pega (en vez de abrir el menú).
    pub right_click_paste: bool,
    /// Preguntar antes de pegar varias líneas.
    pub warn_multiline_paste: bool,
    /// Segundos a partir de los que se avisa cuando termina un comando en
    /// una pestaña oculta (0 = nunca).
    pub notify_after: u64,
    /// Editor para Ctrl+clic en `archivo:línea`; `{file}`, `{line}` y `{col}`
    /// se sustituyen. Vacío = `code -g`, y si falla, el programa del sistema.
    pub editor: Option<String>,
    /// Selector en línea al escribir `cd `, `code `, `git switch `, `npm run `...
    pub picker: bool,
    /// Tamaño de letra de la interfaz; `None` = el de la terminal.
    pub ui_font_size: Option<f32>,
    /// Alto de línea de la terminal (1.0 = compacto; más = bloques más aireados).
    pub line_height: f32,
    /// Atajos: acción → tecla(s). Ver `ACTIONS`.
    pub keys: HashMap<String, KeySpec>,
    /// Fase 4: opcionales, todos desactivados por defecto.
    pub extras: crate::extras::Extras,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum KeySpec {
    One(String),
    Many(Vec<String>),
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font_family: None,
            font_size: 16.0,
            theme: "oscuro".into(),
            scrollback: 5_000,
            shell: Vec::new(),
            shell_integration: true,
            restore_session: true,
            sidebar: true,
            status_bar: true,
            show_memory: true,
            confirm_close: true,
            copy_on_select: true,
            right_click_paste: false,
            warn_multiline_paste: true,
            notify_after: 10,
            editor: None,
            picker: true,
            ui_font_size: None,
            line_height: 1.2,
            keys: HashMap::new(),
            extras: Default::default(),
        }
    }
}

/// Carpeta de configuración: `$XDG_CONFIG_HOME/warprust` o `~/.config/warprust`
/// (en Windows, `%USERPROFILE%\.config\warprust`).
pub fn config_dir() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(x).join("warprust");
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".config").join("warprust")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

pub fn themes_dir() -> PathBuf {
    config_dir().join("themes")
}

impl Config {
    /// Lee la configuración. Si hay un error se usan los valores por defecto
    /// y se devuelve el mensaje para mostrarlo en la interfaz.
    pub fn load() -> (Self, Option<String>) {
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<Config>(&text) {
                Ok(c) => (c, None),
                Err(e) => (
                    Self::default(),
                    Some(format!("config.toml: {}", e.message().trim())),
                ),
            },
            Err(_) => {
                // Primera vez: deja una plantilla comentada (si se puede).
                let _ = std::fs::create_dir_all(config_dir());
                let _ = std::fs::write(&path, DEFAULT_CONFIG);
                (Self::default(), None)
            }
        }
    }

    pub fn shell(&self) -> Option<(String, Vec<String>)> {
        let (prog, args) = self.shell.split_first()?;
        Some((prog.clone(), args.to_vec()))
    }
}

/// Cambia `theme = ...` en config.toml conservando el resto del archivo.
pub fn save_theme(name: &str) -> std::io::Result<()> {
    save_key("theme", &format!("\"{name}\""))
}

/// Escribe `key = value` (valor ya en TOML) en config.toml sin tocar el resto:
/// reemplaza la línea existente o la añade antes de cualquier tabla.
pub fn save_key(key: &str, value: &str) -> std::io::Result<()> {
    let path = config_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let line = format!("{key} = {value}");
    let mut replaced = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            let t = l.trim_start();
            if !replaced && t.starts_with(key) && t[key.len()..].trim_start().starts_with('=') {
                replaced = true;
                line.clone()
            } else {
                l.to_string()
            }
        })
        .collect();
    if !replaced {
        // Las claves sueltas deben ir antes de cualquier tabla ([keys]).
        out.insert(0, line);
    }
    std::fs::create_dir_all(config_dir())?;
    std::fs::write(path, out.join("\n") + "\n")
}

const DEFAULT_CONFIG: &str = r#"# Configuración de warprust. Todas las claves son opcionales.
# Los cambios se aplican al volver a abrir (o con «Recargar configuración» en Ctrl+Shift+P).

# font_family = "Cascadia Mono"
# font_size = 16.0
# ui_font_size = 16.0   # letra de la interfaz (grupos, explorador, menús); vacío = font_size
# line_height = 1.2     # espacio entre líneas de la terminal (1.0 = compacto)

# "oscuro", "claro" o el nombre de un archivo en la carpeta themes/ (p. ej. themes/mio.toml).
# theme = "oscuro"

# Líneas de historial por sesión: es lo que más RAM gasta con muchas terminales.
# scrollback = 5000

# Shell y argumentos. Vacío = el del sistema ($SHELL o PowerShell).
# shell = ["pwsh.exe", "-NoLogo"]

# Deja que PowerShell informe de su carpeta actual para restaurarla al abrir.
# shell_integration = true

# restore_session = true
# sidebar = true
# status_bar = true
# show_memory = true    # RAM de cada pestaña (shell + node, java…) y de warprust
# confirm_close = true   # preguntar antes de cerrar grupos, pestañas y paneles
# copy_on_select = true  # seleccionar con el ratón copia al portapapeles
# right_click_paste = false   # true: clic derecho en un panel pega en lugar de abrir el menú
# warn_multiline_paste = true
# notify_after = 10      # avisar si un comando de una pestaña oculta tarda más (segundos, 0 = nunca)
# editor = "code -g {file}:{line}:{col}"   # para Ctrl+clic en rutas archivo:línea
# picker = true          # selector de carpetas/archivos/ramas al escribir cd, code, git switch, npm run

# Opcionales (fase 4). Desactivados no gastan nada; activados solo trabajan al usarlos.
# [extras]
# docker = false       # contenedores: logs, shell, reiniciar, parar (usa el programa docker)
# ports = false        # puertos en escucha y su proceso
# completion = false   # Ctrl+Espacio: subcomandos, flags, rutas y scripts de npm
# workflows = false    # Ctrl+Shift+J: comandos con {{parámetros}} (workflows.toml, warprust.toml)
#
# [extras.ai]          # Ctrl+Shift+I: de descripción a comando; explicar un error
# enabled = false
# provider = "anthropic"            # o "openai" (o una API compatible con url = "...")
# model = "claude-opus-5-5"
# api_key_env = "ANTHROPIC_API_KEY" # la clave se lee de esta variable de entorno

# Atajos: acción = "tecla" o ["tecla", "otra"]. "none" desactiva un atajo.
# Modificadores: ctrl, shift, alt. Teclas: letras, números, f1..f12, tab, enter,
# escape, space, left, right, up, down, pageup, pagedown, home, end, plus, minus...
[keys]
# command_palette = "ctrl+shift+p"
# split_right = "ctrl+shift+d"
"#;

// ---------------------------------------------------------------------------
// Acciones y atajos
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    CommandPalette,
    NewTab,
    NewGroup,
    ClosePane,
    CloseTab,
    SplitRight,
    SplitDown,
    NextTab,
    PrevTab,
    NextGroup,
    PrevGroup,
    FocusLeft,
    FocusRight,
    FocusUp,
    FocusDown,
    ResizeLeft,
    ResizeRight,
    ResizeUp,
    ResizeDown,
    ToggleSidebar,
    RenameTab,
    RenameGroup,
    ToggleGroup,
    NextGroupColor,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ScrollPageUp,
    ScrollPageDown,
    GoToTab(u8),
    ToggleExplorer,
    ToggleStatusBar,
    RefreshGit,
    OpenRemote,
    OpenReview,
    ToggleFavorite,
    Find,
    Paste,
    CopyOutput,
    CopyCommand,
    PrevBlock,
    NextBlock,
    ToggleFold,
    FoldAll,
    UnfoldAll,
    RerunBlock,
    History,
    Launch,
    Workflows,
    Ports,
    Docker,
    Complete,
    AiCommand,
    AiExplain,
    Shortcuts,
    Settings,
    ReopenTab,
    PaneZoomIn,
    PaneZoomOut,
    PaneZoomReset,
    CopySelection,
}

/// (nombre en config.toml, acción, descripción, atajos por defecto)
pub const ACTIONS: &[(&str, Action, &str, &[&str])] = &[
    (
        "command_palette",
        Action::CommandPalette,
        "Paleta de comandos",
        &["ctrl+shift+p"],
    ),
    (
        "new_tab",
        Action::NewTab,
        "Nueva pestaña",
        &["ctrl+shift+t"],
    ),
    (
        "new_group",
        Action::NewGroup,
        "Nuevo grupo",
        &["ctrl+shift+n"],
    ),
    (
        "close_pane",
        Action::ClosePane,
        "Cerrar panel",
        &["ctrl+shift+w"],
    ),
    ("close_tab", Action::CloseTab, "Cerrar pestaña", &[]),
    (
        "split_right",
        Action::SplitRight,
        "Dividir a la derecha",
        &["ctrl+shift+d"],
    ),
    (
        "split_down",
        Action::SplitDown,
        "Dividir hacia abajo",
        &["ctrl+shift+e"],
    ),
    (
        "next_tab",
        Action::NextTab,
        "Pestaña siguiente",
        &["ctrl+tab"],
    ),
    (
        "prev_tab",
        Action::PrevTab,
        "Pestaña anterior",
        &["ctrl+shift+tab"],
    ),
    (
        "next_group",
        Action::NextGroup,
        "Grupo siguiente",
        &["ctrl+shift+pagedown"],
    ),
    (
        "prev_group",
        Action::PrevGroup,
        "Grupo anterior",
        &["ctrl+shift+pageup"],
    ),
    (
        "focus_left",
        Action::FocusLeft,
        "Foco al panel de la izquierda",
        &["alt+left"],
    ),
    (
        "focus_right",
        Action::FocusRight,
        "Foco al panel de la derecha",
        &["alt+right"],
    ),
    (
        "focus_up",
        Action::FocusUp,
        "Foco al panel de arriba",
        &["alt+up"],
    ),
    (
        "focus_down",
        Action::FocusDown,
        "Foco al panel de abajo",
        &["alt+down"],
    ),
    (
        "resize_left",
        Action::ResizeLeft,
        "Mover divisor a la izquierda",
        &["alt+shift+left"],
    ),
    (
        "resize_right",
        Action::ResizeRight,
        "Mover divisor a la derecha",
        &["alt+shift+right"],
    ),
    (
        "resize_up",
        Action::ResizeUp,
        "Mover divisor arriba",
        &["alt+shift+up"],
    ),
    (
        "resize_down",
        Action::ResizeDown,
        "Mover divisor abajo",
        &["alt+shift+down"],
    ),
    (
        "toggle_sidebar",
        Action::ToggleSidebar,
        "Mostrar/ocultar grupos",
        &["ctrl+shift+b"],
    ),
    (
        "rename_tab",
        Action::RenameTab,
        "Renombrar pestaña",
        &["ctrl+shift+r"],
    ),
    (
        "rename_group",
        Action::RenameGroup,
        "Renombrar grupo",
        &["ctrl+shift+g"],
    ),
    (
        "toggle_explorer",
        Action::ToggleExplorer,
        "Explorador de archivos",
        &["ctrl+shift+x"],
    ),
    (
        "toggle_status_bar",
        Action::ToggleStatusBar,
        "Mostrar/ocultar barra de contexto",
        &[],
    ),
    ("refresh_git", Action::RefreshGit, "Refrescar git", &[]),
    (
        "open_remote",
        Action::OpenRemote,
        "Abrir la rama en GitHub/GitLab",
        &[],
    ),
    (
        "open_review",
        Action::OpenReview,
        "Abrir PR/MR de la rama",
        &[],
    ),
    (
        "toggle_favorite",
        Action::ToggleFavorite,
        "Carpeta actual en favoritos (sí/no)",
        &[],
    ),
    (
        "find",
        Action::Find,
        "Buscar y filtrar la salida",
        &["ctrl+shift+f"],
    ),
    (
        "paste",
        Action::Paste,
        "Pegar",
        &["ctrl+shift+v", "shift+insert"],
    ),
    (
        "copy_output",
        Action::CopyOutput,
        "Bloque: copiar la salida",
        &["ctrl+shift+c"],
    ),
    (
        "copy_command",
        Action::CopyCommand,
        "Bloque: copiar el comando",
        &[],
    ),
    (
        "prev_block",
        Action::PrevBlock,
        "Bloque anterior",
        &["ctrl+up"],
    ),
    (
        "next_block",
        Action::NextBlock,
        "Bloque siguiente",
        &["ctrl+down"],
    ),
    (
        "toggle_fold",
        Action::ToggleFold,
        "Bloque: plegar/desplegar la salida",
        &["ctrl+shift+k"],
    ),
    ("fold_all", Action::FoldAll, "Plegar todos los bloques", &[]),
    (
        "unfold_all",
        Action::UnfoldAll,
        "Desplegar todos los bloques",
        &[],
    ),
    (
        "rerun_block",
        Action::RerunBlock,
        "Bloque: volver a ejecutar",
        &["ctrl+shift+enter"],
    ),
    (
        "history",
        Action::History,
        "Historial de comandos del proyecto",
        &["ctrl+shift+h"],
    ),
    (
        "launch",
        Action::Launch,
        "Lanzar una configuración (warprust.toml)",
        &["ctrl+shift+l"],
    ),
    (
        "workflows",
        Action::Workflows,
        "Flujos de trabajo (comandos con parámetros)",
        &["ctrl+shift+j"],
    ),
    ("ports", Action::Ports, "Puertos en uso", &[]),
    ("docker", Action::Docker, "Contenedores de Docker", &[]),
    (
        "complete",
        Action::Complete,
        "Autocompletar la palabra actual",
        &["ctrl+space"],
    ),
    (
        "ai_command",
        Action::AiCommand,
        "IA: escribir un comando a partir de una descripción",
        &["ctrl+shift+i"],
    ),
    (
        "shortcuts",
        Action::Shortcuts,
        "Atajos de teclado",
        &["ctrl+shift+/", "ctrl+shift+?", "f1"],
    ),
    ("settings", Action::Settings, "Ajustes", &["ctrl+comma"]),
    (
        "reopen_tab",
        Action::ReopenTab,
        "Reabrir la última pestaña cerrada",
        &["ctrl+shift+z"],
    ),
    (
        "pane_zoom_in",
        Action::PaneZoomIn,
        "Aumentar fuente de este panel",
        &["ctrl+alt+=", "ctrl+alt+plus"],
    ),
    (
        "pane_zoom_out",
        Action::PaneZoomOut,
        "Reducir fuente de este panel",
        &["ctrl+alt+minus"],
    ),
    (
        "pane_zoom_reset",
        Action::PaneZoomReset,
        "Fuente normal en este panel",
        &["ctrl+alt+0"],
    ),
    (
        "copy_selection",
        Action::CopySelection,
        "Copiar el texto seleccionado",
        &[],
    ),
    (
        "ai_explain",
        Action::AiExplain,
        "IA: explicar por qué falló el bloque",
        &[],
    ),
    (
        "toggle_group",
        Action::ToggleGroup,
        "Plegar/desplegar grupo",
        &[],
    ),
    (
        "next_group_color",
        Action::NextGroupColor,
        "Siguiente color del grupo",
        &[],
    ),
    (
        "zoom_in",
        Action::ZoomIn,
        "Aumentar fuente",
        &["ctrl+=", "ctrl+plus", "ctrl+shift+="],
    ),
    (
        "zoom_out",
        Action::ZoomOut,
        "Reducir fuente",
        &["ctrl+minus"],
    ),
    (
        "zoom_reset",
        Action::ZoomReset,
        "Tamaño de fuente original",
        &["ctrl+0"],
    ),
    (
        "scroll_page_up",
        Action::ScrollPageUp,
        "Historial: página arriba",
        &["shift+pageup"],
    ),
    (
        "scroll_page_down",
        Action::ScrollPageDown,
        "Historial: página abajo",
        &["shift+pagedown"],
    ),
    (
        "goto_tab_1",
        Action::GoToTab(1),
        "Ir a la pestaña 1",
        &["alt+1"],
    ),
    (
        "goto_tab_2",
        Action::GoToTab(2),
        "Ir a la pestaña 2",
        &["alt+2"],
    ),
    (
        "goto_tab_3",
        Action::GoToTab(3),
        "Ir a la pestaña 3",
        &["alt+3"],
    ),
    (
        "goto_tab_4",
        Action::GoToTab(4),
        "Ir a la pestaña 4",
        &["alt+4"],
    ),
    (
        "goto_tab_5",
        Action::GoToTab(5),
        "Ir a la pestaña 5",
        &["alt+5"],
    ),
    (
        "goto_tab_6",
        Action::GoToTab(6),
        "Ir a la pestaña 6",
        &["alt+6"],
    ),
    (
        "goto_tab_7",
        Action::GoToTab(7),
        "Ir a la pestaña 7",
        &["alt+7"],
    ),
    (
        "goto_tab_8",
        Action::GoToTab(8),
        "Ir a la pestaña 8",
        &["alt+8"],
    ),
    (
        "goto_tab_9",
        Action::GoToTab(9),
        "Ir a la última pestaña",
        &["alt+9"],
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
enum KeyName {
    Char(char),
    Named(NamedKey),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    ctrl: bool,
    shift: bool,
    alt: bool,
    key: KeyName,
}

impl Binding {
    pub fn parse(spec: &str) -> Result<Self, String> {
        let spec = spec.trim().to_ascii_lowercase();
        let mut b = Binding {
            ctrl: false,
            shift: false,
            alt: false,
            key: KeyName::Char('\0'),
        };
        let mut key = None;
        for part in spec.split('+') {
            match part.trim() {
                "ctrl" | "control" => b.ctrl = true,
                "shift" => b.shift = true,
                "alt" => b.alt = true,
                "" => return Err(format!("atajo «{spec}»: usa «plus» para la tecla +")),
                k => {
                    if key.is_some() {
                        return Err(format!("atajo «{spec}»: más de una tecla"));
                    }
                    key = Some(parse_key(k).ok_or_else(|| format!("tecla desconocida «{k}»"))?);
                }
            }
        }
        b.key = key.ok_or_else(|| format!("atajo «{spec}» sin tecla"))?;
        Ok(b)
    }

    /// `key` debe ser la tecla sin modificadores aplicados (para que Shift+T sea «t»).
    fn matches(&self, key: &Key, mods: ModifiersState) -> bool {
        if self.ctrl != mods.control_key()
            || self.shift != mods.shift_key()
            || self.alt != mods.alt_key()
        {
            return false;
        }
        match (&self.key, key) {
            (KeyName::Named(a), Key::Named(b)) => a == b,
            (KeyName::Char(c), Key::Character(s)) => {
                let mut chars = s.chars();
                matches!((chars.next(), chars.next()), (Some(k), None) if k.to_lowercase().eq([*c]))
            }
            (KeyName::Named(NamedKey::Space), Key::Character(s)) => s == " ",
            _ => false,
        }
    }
}

fn parse_key(k: &str) -> Option<KeyName> {
    let named = match k {
        "tab" => NamedKey::Tab,
        "enter" | "return" => NamedKey::Enter,
        "escape" | "esc" => NamedKey::Escape,
        "space" => NamedKey::Space,
        "backspace" => NamedKey::Backspace,
        "delete" | "del" => NamedKey::Delete,
        "insert" => NamedKey::Insert,
        "left" => NamedKey::ArrowLeft,
        "right" => NamedKey::ArrowRight,
        "up" => NamedKey::ArrowUp,
        "down" => NamedKey::ArrowDown,
        "pageup" => NamedKey::PageUp,
        "pagedown" => NamedKey::PageDown,
        "home" => NamedKey::Home,
        "end" => NamedKey::End,
        "plus" => return Some(KeyName::Char('+')),
        "minus" => return Some(KeyName::Char('-')),
        "comma" => return Some(KeyName::Char(',')),
        f if f.starts_with('f') && f.len() > 1 => {
            let n: u8 = f[1..].parse().ok()?;
            const F: [NamedKey; 12] = [
                NamedKey::F1,
                NamedKey::F2,
                NamedKey::F3,
                NamedKey::F4,
                NamedKey::F5,
                NamedKey::F6,
                NamedKey::F7,
                NamedKey::F8,
                NamedKey::F9,
                NamedKey::F10,
                NamedKey::F11,
                NamedKey::F12,
            ];
            *F.get(n.checked_sub(1)? as usize)?
        }
        c => {
            let mut chars = c.chars();
            let ch = chars.next()?;
            return chars.next().is_none().then_some(KeyName::Char(ch));
        }
    };
    Some(KeyName::Named(named))
}

/// Tabla de atajos resuelta (por defecto + config.toml).
pub struct Keymap(Vec<(Binding, Action)>);

impl Keymap {
    /// Devuelve el mapa y los errores encontrados en `[keys]`.
    pub fn new(overrides: &HashMap<String, KeySpec>) -> (Self, Vec<String>) {
        let mut errors = Vec::new();
        for name in overrides.keys() {
            if !ACTIONS.iter().any(|(n, ..)| n == name) {
                errors.push(format!("[keys]: acción desconocida «{name}»"));
            }
        }
        let mut map = Vec::new();
        for (name, action, _, defaults) in ACTIONS {
            let specs: Vec<&str> = match overrides.get(*name) {
                Some(KeySpec::One(s)) => vec![s.as_str()],
                Some(KeySpec::Many(v)) => v.iter().map(String::as_str).collect(),
                None => defaults.to_vec(),
            };
            for spec in specs {
                if spec.eq_ignore_ascii_case("none") {
                    continue;
                }
                match Binding::parse(spec) {
                    Ok(b) => map.push((b, *action)),
                    Err(e) => errors.push(format!("[keys] {name}: {e}")),
                }
            }
        }
        (Self(map), errors)
    }

    pub fn lookup(&self, key: &Key, mods: ModifiersState) -> Option<Action> {
        self.0
            .iter()
            .find(|(b, _)| b.matches(key, mods))
            .map(|(_, a)| *a)
    }

    /// Primer atajo de una acción, en formato legible ("Ctrl+Shift+D").
    pub fn hint(&self, action: Action) -> Option<String> {
        let (b, _) = self.0.iter().find(|(_, a)| *a == action)?;
        let mut s = String::new();
        if b.ctrl {
            s.push_str("Ctrl+");
        }
        if b.shift {
            s.push_str("Shift+");
        }
        if b.alt {
            s.push_str("Alt+");
        }
        match &b.key {
            KeyName::Char(c) => s.extend(c.to_uppercase()),
            KeyName::Named(n) => s.push_str(&format!("{n:?}").replace("Arrow", "")),
        }
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_parse_and_match_without_modifiers_applied() {
        let b = Binding::parse("Ctrl+Shift+T").unwrap();
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert!(b.matches(&Key::Character("t".into()), ctrl_shift));
        assert!(!b.matches(&Key::Character("t".into()), ModifiersState::CONTROL));
        let b = Binding::parse("alt+left").unwrap();
        assert!(b.matches(&Key::Named(NamedKey::ArrowLeft), ModifiersState::ALT));
        assert!(Binding::parse("ctrl+").is_err());
        assert!(Binding::parse("ctrl+banana").is_err());
        assert_eq!(
            Binding::parse("f12").unwrap().key,
            KeyName::Named(NamedKey::F12)
        );
    }

    #[test]
    fn overrides_replace_defaults_and_report_errors() {
        let mut o = HashMap::new();
        o.insert("split_right".into(), KeySpec::One("alt+d".into()));
        o.insert("close_pane".into(), KeySpec::One("none".into()));
        o.insert("volar".into(), KeySpec::One("ctrl+v".into()));
        let (km, errors) = Keymap::new(&o);
        assert_eq!(errors.len(), 1);
        assert_eq!(
            km.lookup(&Key::Character("d".into()), ModifiersState::ALT),
            Some(Action::SplitRight)
        );
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert_eq!(km.lookup(&Key::Character("w".into()), ctrl_shift), None);
        assert_eq!(km.hint(Action::FocusLeft).as_deref(), Some("Alt+Left"));
    }

    #[test]
    fn default_config_template_parses() {
        let c: Config = toml::from_str(DEFAULT_CONFIG).unwrap();
        assert_eq!(c.theme, "oscuro");
        assert!(c.keys.is_empty());
    }
}
