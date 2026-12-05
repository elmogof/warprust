//! Integración con el shell: cómo se lanza cada uno para que anuncie su
//! directorio (OSC 7 / 9;9) y el ciclo de cada comando (OSC 133 A/B/C/D).
//!
//! No se toca ningún archivo del usuario: bash recibe `--rcfile` con un
//! script nuestro que primero carga `~/.bashrc`; zsh, un `ZDOTDIR` propio que
//! carga los archivos del usuario; fish, `--init-command`; y PowerShell, un
//! `-EncodedCommand` que envuelve su función `prompt` (también la de
//! oh-my-posh o starship). Los scripts se escriben en
//! `~/.config/warprust/shell/` solo si cambian.

use std::path::{Path, PathBuf};

use alacritty_terminal::tty;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bash,
    Zsh,
    Fish,
    PowerShell,
    Other,
}

pub fn kind_of(program: &str) -> Kind {
    // Se separa a mano para aceptar `\` y `/` en cualquier plataforma.
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let stem = file.split('.').next().unwrap_or(file).to_ascii_lowercase();
    match stem.as_str() {
        "bash" => Kind::Bash,
        "zsh" => Kind::Zsh,
        "fish" => Kind::Fish,
        "powershell" | "pwsh" => Kind::PowerShell,
        _ => Kind::Other,
    }
}

/// Programa, argumentos y variables de entorno extra para lanzar el shell.
pub struct Launch {
    pub shell: Option<tty::Shell>,
    pub env: Vec<(String, String)>,
    /// El shell anunciará su prompt (OSC 133).
    pub integrated: bool,
}

/// Decide cómo lanzar el programa. Sin programa se usa el shell del sistema
/// (`$SHELL` en Unix, PowerShell en Windows).
pub fn launch(program: Option<&(String, Vec<String>)>, integration: bool) -> Launch {
    let plain = |p: Option<&(String, Vec<String>)>| Launch {
        shell: p.map(|(prog, args)| tty::Shell::new(prog.clone(), args.clone())),
        env: Vec::new(),
        integrated: false,
    };
    if !integration {
        return plain(program);
    }
    let default;
    let (prog, args) = match program {
        Some(p) => p,
        None => {
            default = default_shell();
            &default
        }
    };
    // Con argumentos (p. ej. `bash -c ...`) no es una sesión interactiva nuestra.
    if !args.is_empty() {
        return plain(program);
    }
    let dir = crate::config::config_dir().join("shell");
    let with = |args: Vec<String>, env: Vec<(String, String)>| Launch {
        shell: Some(tty::Shell::new(prog.clone(), args)),
        env,
        integrated: true,
    };
    match kind_of(prog) {
        Kind::PowerShell => with(powershell_args(), Vec::new()),
        Kind::Bash => match write_script(&dir, "warprust.bash", BASH) {
            Some(rc) => with(
                vec!["--rcfile".into(), unix_path(&rc), "-i".into()],
                Vec::new(),
            ),
            None => plain(program),
        },
        Kind::Zsh => {
            let zdir = dir.join("zsh");
            match write_script(&zdir, ".zshenv", ZSHENV) {
                Some(_) => {
                    let mut env = vec![("ZDOTDIR".into(), unix_path(&zdir))];
                    if let Ok(user) = std::env::var("ZDOTDIR") {
                        env.push(("WARPRUST_ZDOTDIR".into(), user));
                    }
                    with(Vec::new(), env)
                }
                None => plain(program),
            }
        }
        Kind::Fish => match write_script(&dir, "warprust.fish", FISH) {
            Some(f) => with(
                vec![
                    "--init-command".into(),
                    format!("source '{}'", unix_path(&f)),
                ],
                Vec::new(),
            ),
            None => plain(program),
        },
        Kind::Other => plain(program),
    }
}

fn default_shell() -> (String, Vec<String>) {
    if cfg!(windows) {
        return ("powershell.exe".into(), Vec::new());
    }
    let sh = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    (sh, Vec::new())
}

/// Git Bash y compañía aceptan `C:/...` pero no `C:\...` dentro de scripts.
fn unix_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn write_script(dir: &Path, name: &str, body: &str) -> Option<PathBuf> {
    let path = dir.join(name);
    if std::fs::read_to_string(&path).ok().as_deref() == Some(body) {
        return Some(path);
    }
    std::fs::create_dir_all(dir).ok()?;
    std::fs::write(&path, body).ok()?;
    Some(path)
}

// ---------------------------------------------------------------------------
// Scripts
// ---------------------------------------------------------------------------

/// bash: `D` y `OSC 7` antes que cualquier otra cosa del PROMPT_COMMAND (para
/// ver el `$?` real), `A`/`B` alrededor del PS1 al final, y `C` en PS0.
const BASH: &str = r#"# Generado por warprust: integración del shell. Se regenera al arrancar.
[ -f /etc/bash.bashrc ] && . /etc/bash.bashrc
[ -f ~/.bashrc ] && . ~/.bashrc
__warprust_pre() {
  local c=$?
  builtin printf '\e]133;D;%s\a\e]7;file://%s%s\a' "$c" "${HOSTNAME:-localhost}" "$PWD"
  return $c
}
__warprust_post() {
  local c=$?
  [[ $PS1 == *'133;B'* ]] || PS1='\[\e]133;A\a\]'"$PS1"'\[\e]133;B\a\]'
  return $c
}
if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
  PROMPT_COMMAND=(__warprust_pre "${PROMPT_COMMAND[@]}" __warprust_post)
else
  PROMPT_COMMAND="__warprust_pre${PROMPT_COMMAND:+;$PROMPT_COMMAND};__warprust_post"
fi
PS0="${PS0}"$'\e]133;C\a'
"#;

/// zsh: se carga con `ZDOTDIR` apuntando aquí. Se restaura el `ZDOTDIR` del
/// usuario, se carga su `.zshenv` y los ganchos quedan antes que los suyos.
const ZSHENV: &str = r#"# Generado por warprust: integración del shell. Se regenera al arrancar.
if [[ -n "$WARPRUST_ZDOTDIR" ]]; then
  ZDOTDIR="$WARPRUST_ZDOTDIR"
else
  ZDOTDIR="$HOME"
fi
unset WARPRUST_ZDOTDIR
[[ -f "$ZDOTDIR/.zshenv" ]] && builtin source "$ZDOTDIR/.zshenv"
if [[ -o interactive ]]; then
  __warprust_precmd() {
    local c=$?
    builtin printf '\e]133;D;%s\a\e]7;file://%s%s\a' "$c" "${HOST:-localhost}" "$PWD"
    # Tras los temas (que reescriben PS1), A y B rodean el prompt.
    precmd_functions=(${precmd_functions:#__warprust_wrap} __warprust_wrap)
    return $c
  }
  __warprust_wrap() {
    [[ $PS1 == *'133;B'* ]] || PS1=$'%{\e]133;A\a%}'"$PS1"$'%{\e]133;B\a%}'
  }
  __warprust_preexec() { builtin printf '\e]133;C\a' }
  typeset -ga precmd_functions preexec_functions
  precmd_functions=(__warprust_precmd $precmd_functions __warprust_wrap)
  preexec_functions=(__warprust_preexec $preexec_functions)
fi
"#;

/// fish: corre después de `config.fish`.
const FISH: &str = r#"# Generado por warprust: integración del shell. Se regenera al arrancar.
function __warprust_postexec --on-event fish_postexec
    printf '\e]133;D;%s\a' $status
end
function __warprust_preexec --on-event fish_preexec
    printf '\e]133;C\a'
end
function __warprust_pwd --on-variable PWD
    printf '\e]7;file://%s%s\a' (hostname) $PWD
end
__warprust_pwd
if functions -q fish_prompt
    functions -c fish_prompt __warprust_prompt
    function fish_prompt
        printf '\e]133;A\a'
        __warprust_prompt
        printf '\e]133;B\a'
    end
end
"#;

/// PowerShell: envuelve `prompt` (el del perfil del usuario, oh-my-posh
/// incluido) para emitir D con el código del último comando, el directorio
/// (9;9) y A/B alrededor del prompt. Antes de llamar al prompt original se
/// restaura `$?` para que siga viendo si el comando falló. PowerShell no
/// tiene un «antes de ejecutar» sencillo, así que no hay C: el bloque se
/// reconstruye desde la línea de B. Funciona en 5.1 y en 7.
const PWSH_INTEGRATION: &str = r#"$global:__warprust_prompt = $function:prompt
function global:prompt {
  $ok = $?
  $code = if ($ok) { 0 } elseif ($global:LASTEXITCODE) { $global:LASTEXITCODE } else { 1 }
  $e = [char]27
  $loc = $executionContext.SessionState.Path.CurrentLocation
  $osc = "$e]133;D;$code$e\"
  if ($loc.Provider.Name -eq 'FileSystem') { $osc += "$e]9;9;`"$($loc.ProviderPath)`"$e\" }
  $osc += "$e]133;A$e\"
  if (-not $ok) { Write-Error '' -ErrorAction Ignore }
  "$osc$(& $global:__warprust_prompt)$e]133;B$e\"
}"#;

fn powershell_args() -> Vec<String> {
    vec![
        "-NoLogo".into(),
        "-NoExit".into(),
        "-EncodedCommand".into(),
        encode_utf16_base64(PWSH_INTEGRATION),
    ]
}

/// `-EncodedCommand` espera UTF-16LE en base64: evita cualquier problema de comillas.
fn encode_utf16_base64(script: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Terminales instaladas, para el menú «+»: (nombre, programa y argumentos).
pub fn available() -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    #[cfg(windows)]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let ps = format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe");
        if Path::new(&ps).exists() {
            out.push((
                "Windows PowerShell".into(),
                vec!["powershell.exe".into(), "-NoLogo".into()],
            ));
        }
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
        let pwsh = format!(r"{pf}\PowerShell\7\pwsh.exe");
        if Path::new(&pwsh).exists() {
            out.push(("PowerShell 7".into(), vec![pwsh, "-NoLogo".into()]));
        }
        out.push(("Símbolo del sistema (cmd)".into(), vec!["cmd.exe".into()]));
        for git in [
            format!(r"{pf}\Git\bin\bash.exe"),
            r"C:\Program Files (x86)\Git\bin\bash.exe".to_string(),
        ] {
            if Path::new(&git).exists() {
                out.push(("Git Bash".into(), vec![git, "--login".into(), "-i".into()]));
                break;
            }
        }
        // Distribuciones de WSL (la lista sale en UTF-16).
        let wsl = format!(r"{root}\System32\wsl.exe");
        if Path::new(&wsl).exists()
            && let Ok(list) = crate::extras::output("wsl.exe", &["-l", "-q"], None)
        {
            for name in list.split(['\r', '\n']) {
                let name: String = name
                    .chars()
                    .filter(|c| !c.is_control() && !matches!(c, '\u{FEFF}' | '\u{FFFD}'))
                    .collect();
                let name = name.trim();
                if !name.is_empty() && !name.starts_with("docker-desktop") {
                    out.push((
                        name.to_string(),
                        vec!["wsl.exe".into(), "-d".into(), name.to_string()],
                    ));
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let text = std::fs::read_to_string("/etc/shells").unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') || !Path::new(line).exists() {
                continue;
            }
            let name = Path::new(line)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if matches!(name.as_str(), "sh" | "dash" | "rbash" | "nologin" | "false")
                || !seen.insert(name.clone())
            {
                continue;
            }
            out.push((name, vec![line.to_string()]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_reference() {
        // "ab" en UTF-16LE = 61 00 62 00
        assert_eq!(encode_utf16_base64("ab"), "YQBiAA==");
        assert_eq!(encode_utf16_base64("a"), "YQA=");
    }

    #[test]
    fn recognises_shells() {
        assert_eq!(
            kind_of("C:\\Program Files\\PowerShell\\7\\pwsh.exe"),
            Kind::PowerShell
        );
        assert_eq!(kind_of("/usr/bin/zsh"), Kind::Zsh);
        assert_eq!(kind_of("C:/Program Files/Git/bin/bash.exe"), Kind::Bash);
        assert_eq!(kind_of("nu"), Kind::Other);
    }

    #[test]
    fn programs_with_args_are_left_alone() {
        let p = ("bash".to_string(), vec!["-c".to_string(), "ls".to_string()]);
        let l = launch(Some(&p), true);
        assert!(l.env.is_empty());
    }
}
