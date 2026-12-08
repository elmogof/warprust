<p align="center"><img src="src/resources/warprust-icon.png" width="128" alt="warprust"></p>

# warprust

Un controlador de entornos de consola que toma las mejores ideas de [Warp](https://www.warp.dev/),
escrito en Rust y con una regla por encima de todas: **consumir la menor RAM posible**, para que
funcione bien en equipos de desarrollo que ya cargan Docker, Node, navegadores e IDEs.

> Estado: fase 4. Grupos por proyecto, pestañas, paneles divididos, sesión que se restaura,
> explorador, git en vivo, **bloques de comando**, búsqueda con filtro, historial por proyecto,
> lanzadores y extras opcionales (Docker, puertos, autocompletado, flujos de trabajo e IA). Ver el
> [ROADMAP](ROADMAP.md) y la [arquitectura](ARCHITECTURE.md).

## Qué hace ya

- **Grupos por proyecto** en una barra lateral: un grupo «Tienda» con `front`, `api` y `docker`.
  Se pliegan (clic en el triángulo), se renombran (doble clic) y tienen un menú como el de Warp
  (fijar, desagrupar, pestaña nueva en el grupo, subir/bajar, cerrar otros grupos o los de abajo y
  colores). Cada grupo es un bloque teñido de su color y cada pestaña una tarjeta `>_` con la rama
  git o la carpeta debajo; una pestaña puede tener color propio. Las pestañas ocultas con salida
  nueva muestran un punto.
- **Barra superior** con botones para mostrar u ocultar los grupos y el explorador y abrir los
  ajustes. Arriba de los grupos hay un buscador de pestañas y un `+` para abrir otra terminal
  (PowerShell, pwsh, cmd, Git Bash, WSL…), crear un grupo o reabrir una pestaña cerrada.
- **Pestañas y paneles divididos** a la derecha o hacia abajo, con foco por teclado o ratón y
  divisores que se arrastran.
- **Sesión que se restaura**: al cerrar (y al cambiar de ventana) se guardan grupos, pestañas,
  tamaños de los paneles, el directorio de cada shell y un comando de inicio opcional por panel
  (`npm run dev`, `docker compose up`...).
- **Paleta de comandos** (`Ctrl+Shift+P`) con búsqueda difusa: saltar a cualquier grupo, pestaña
  o panel y lanzar cualquier acción.
- **Configuración** en `~/.config/warprust/config.toml` (fuente, tamaño, tema, historial, shell y
  atajos) y **temas** claro/oscuro o propios en `~/.config/warprust/themes/*.toml`.
- **Menús contextuales** con clic derecho en grupos, pestañas, paneles, carpetas y archivos
  (abrir en pestaña, `cd`, mostrar en el Explorador, copiar ruta o ruta relativa, dividir, cerrar…).
  Grupos y pestañas se cierran con su `×`, con confirmación (`confirm_close = false` la quita).
- **Iconos de Nerd Font** (oh-my-posh, starship): si la fuente principal no tiene un símbolo se
  busca en una Nerd Font instalada o en Segoe UI Symbol; solo se carga si hace falta.
- **Explorador del proyecto** (`Ctrl+Shift+X`) a la izquierda, junto a los grupos, como en Warp: árbol de carpetas que se actualiza
  solo, con iconos de Material Design (con una Nerd Font), favoritos por proyecto y abrir una
  terminal en cualquier carpeta con doble clic o `Enter`. El resumen de git queda al pie.
- **Git en vivo sin procesos** (`gix`): rama, ahead/behind, cambios, stash, último commit y enlace
  a la rama o para abrir el PR (GitHub) o MR (GitLab). Los archivos cambiados se colorean.
- **Barra de contexto** abajo: carpeta, rama y cambios, versión de Node del proyecto y si el último
  comando falló.
- **Bloques de comando** al estilo Warp: cada comando con su salida queda marcado con una barra
  (verde si fue bien, roja si falló) y una insignia con el código y la duración. Se seleccionan
  (`Ctrl+↑/↓` o clic), se pliegan (`Ctrl+Shift+K`, doble clic o clic en la insignia), se copia la
  salida (`Ctrl+Shift+C`) o el comando, y se vuelven a ejecutar (`Ctrl+Shift+Enter`). Al pasar
  el ratón por un bloque aparecen un embudo, que filtra solo su salida, y un menú `⋮` para copiar
  (todo, la salida, la salida filtrada, el comando, la carpeta o la rama), plegar, repetir o ir al
  inicio o al final del bloque. `line_height` (1.2 por defecto) da más aire entre líneas.
- **Búsqueda con filtro** (`Ctrl+Shift+F`): solo quedan las líneas que coinciden, resaltadas. Útil
  con los logs de Docker o Metro. `Esc` vuelve a la vista normal.
- **Historial por proyecto** (`Ctrl+Shift+H`): los comandos de cada repositorio, del más reciente
  al más antiguo. `Enter` lo escribe, `Mayús+Enter` lo ejecuta.
- **Lanzadores** (`Ctrl+Shift+L` o «Lanzar…» en el explorador): un `warprust.toml` en el repo
  describe las sesiones del proyecto y «Todo el entorno» las levanta todas de una vez.
- **Pegar** con `Ctrl+Shift+V` o `Mayús+Insert`, con «bracketed paste» para que un pegado de
  varias líneas no se ejecute solo.
- Ventana nativa con un shell real: PowerShell en Windows (ConPTY), `$SHELL` en Linux/macOS.
- Emulación VT completa (colores 256/truecolor, negrita, subrayado, pantalla alternativa para
  `vim`, `htop`, `less`...), gracias a `alacritty_terminal`.
- Renderizado por CPU, sin GPU: **~26 MB de RAM con 6 shells** en 3 grupos, **~30 MB** con git
  y el explorador abiertos y **~22 MB con 2 paneles con bloques** (36 MB con el historial de ambos
  lleno). Medido en Linux, release; límites del roadmap: 40, 50 y 60 MB.
- **Comodidades**: seleccionar con el ratón copia (doble clic = palabra, triple = línea),
  `Ctrl+clic` abre URLs y rutas `archivo.ts:42` en el editor (`editor` en config.toml, por defecto
  VS Code), arrastrar pestañas entre grupos o sobre un panel y reordenar grupos, bordes de los
  paneles laterales arrastrables, avisos breves (toasts) y tooltips, aviso al terminar un comando
  largo en una pestaña oculta (y punto rojo si falló), aviso al pegar varias líneas, reabrir la
  última pestaña cerrada (`Ctrl+Shift+Z`), zoom por panel (`Ctrl+Alt+=` / `-` / `0`), ajustes sin
  editar TOML (`Ctrl+,`) con recarga en vivo de config.toml y panel de atajos (`F1`).
- Recuerda tamaño, posición y anchos de los paneles de la ventana.
- **RAM por pestaña**: cada tarjeta de la barra lateral muestra lo que consume su shell **y todo lo
  que lanzó** (servidores `node`/webpack, `java`, `cargo`…), resaltado a partir de 1 GB. Al pasar el
  ratón por la pestaña sale el desglose por proceso, y la barra de estado enseña el de la pestaña
  con foco junto a la RAM de warprust solo y el total (lo que el Administrador de tareas agrupa bajo
  «warprust (N)»). En Windows se mide el conjunto de trabajo privado (la columna «Memoria» del
  Administrador de tareas); en Linux, `RssAnon`. Un hilo que mira cada 3 s y solo redibuja si cambia
  la cifra; se desactiva con `show_memory = false`.
- **Selector en línea** como el de Warp: al escribir `cd ` aparece la lista de carpetas (con `..` y
  las usadas hace poco) que se filtra mientras escribes; `↑↓` elige, `Tab` completa y entra en la
  carpeta, `Enter` hace el `cd`. También con archivos (`code`, `vim`, `cat`, `rm`, `git add`…), ramas
  (`git switch`, `git checkout`, `git merge`) y scripts (`npm run`, `yarn`, `pnpm`). `Ctrl+rueda`
  cambia el tamaño de letra (con `Alt`, solo el del panel).
- Historial de 5 000 líneas (configurable) con scroll (rueda del ratón o `Shift+RePág/AvPág`).
- Cero CPU en reposo: solo redibuja cuando un panel visible tiene salida nueva.

## Atajos

| Acción | Atajo |
| --- | --- |
| Paleta de comandos | `Ctrl+Shift+P` |
| Nueva pestaña / nuevo grupo | `Ctrl+Shift+T` / `Ctrl+Shift+N` |
| Dividir a la derecha / hacia abajo | `Ctrl+Shift+D` / `Ctrl+Shift+E` |
| Cerrar panel | `Ctrl+Shift+W` |
| Pestaña siguiente / anterior | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| Ir a la pestaña 1..9 | `Alt+1` .. `Alt+9` |
| Grupo siguiente / anterior | `Ctrl+Shift+AvPág` / `Ctrl+Shift+RePág` |
| Mover el foco entre paneles | `Alt+flechas` |
| Mover el divisor | `Alt+Shift+flechas` |
| Renombrar pestaña / grupo | `Ctrl+Shift+R` / `Ctrl+Shift+G` |
| Mostrar u ocultar los grupos | `Ctrl+Shift+B` |
| Explorador: abrir, enfocar, cerrar | `Ctrl+Shift+X` |
| Bloque anterior / siguiente | `Ctrl+↑` / `Ctrl+↓` (`Esc` quita la selección) |
| Plegar el bloque / repetirlo | `Ctrl+Shift+K` / `Ctrl+Shift+Enter` |
| Copiar la salida del bloque | `Ctrl+Shift+C` |
| Marcar texto con el teclado | `Ctrl+Shift+←/→` (carácter), `Ctrl+Shift+↑/↓` (línea) |
| Copiar el texto marcado | `Ctrl+C` o `Ctrl+Shift+C` (`Esc` lo desmarca) |
| Borrar lo marcado en el comando | `Retroceso` o `Supr` |
| Buscar y filtrar | `Ctrl+Shift+F` |
| Pegar | `Ctrl+Shift+V`, `Mayús+Insert` |
| Historial del proyecto | `Ctrl+Shift+H` |
| Lanzadores del proyecto | `Ctrl+Shift+L` |
| Flujos de trabajo · autocompletar · IA (si están activados) | `Ctrl+Shift+J` · `Ctrl+Espacio` · `Ctrl+Shift+I` |
| Zoom | `Ctrl +`, `Ctrl -`, `Ctrl 0` |

Todos se cambian en la sección `[keys]` de `config.toml` (la primera vez se crea una plantilla
comentada). Con el ratón: clic en un grupo o pestaña para ir, doble clic para renombrar, clic
derecho en un grupo para cambiar su color, clic central o `×` para cerrar una pestaña.

En el explorador (con foco): flechas para moverse y abrir/cerrar carpetas, `Enter` abre una
pestaña en la carpeta, `Shift+Enter` la abre dividiendo, `f` añade/quita favorito, `h` muestra los
ocultos, `r` recarga y `Esc` vuelve a la terminal. Más acciones (abrir la rama en GitHub, abrir PR,
refrescar git, ocultar la barra de contexto) en la paleta.

## Integración con el shell

Los bloques, la carpeta de cada sesión y el historial necesitan que el shell avise de cuándo
empieza el prompt, cuándo se ejecuta un comando y cómo terminó (secuencias OSC 133 y OSC 7/9;9).
warprust lo configura solo, **sin tocar tus archivos**:

- **PowerShell** (5.1 y 7): envuelve la función `prompt` de tu perfil (oh-my-posh y starship
  incluidos, que siguen viendo si el comando falló).
- **bash** (también Git Bash): `--rcfile` con un script que primero carga tu `~/.bashrc`.
- **zsh**: un `ZDOTDIR` propio que carga tus archivos de siempre.
- **fish**: `--init-command`, después de tu `config.fish`.

Los scripts se escriben en `~/.config/warprust/shell/`. Cualquier otro shell que emita OSC 133 y
OSC 7 también funciona. Se desactiva con `shell_integration = false` (entonces no hay bloques).

## Lanzadores, flujos de trabajo y extras

Un `warprust.toml` en la raíz del repo:

```toml
[[launch]]
name = "Docker"
command = "docker compose up"

[[launch]]
name = "Metro"
command = "npx react-native start"
cwd = "app"          # relativo al proyecto
split = true         # divide la pestaña anterior en vez de abrir otra

[[workflow]]         # con [extras] workflows = true
name = "Logs de un contenedor"
command = "docker logs -f --tail {{líneas}} {{contenedor}}"
```

Los flujos de trabajo personales van en `~/.config/warprust/workflows.toml` con el mismo formato.

Los **extras** de la fase 4 vienen desactivados y no gastan nada hasta que se activan en
`config.toml`:

```toml
[extras]
docker = true       # contenedores: logs en una pestaña, shell dentro, reiniciar, parar, arrancar
ports = true        # puertos en escucha y su proceso: abrir en el navegador o terminarlo
completion = true   # Ctrl+Espacio: subcomandos y flags (git, npm, docker, cargo...), rutas,
                    # scripts del package.json e historial
workflows = true    # Ctrl+Shift+J

[extras.ai]         # Ctrl+Shift+I: de descripción a comando; «IA: explicar...» en la paleta
enabled = true
provider = "anthropic"             # o "openai" (o una API compatible con url = "...")
model = "claude-opus-5-5"
api_key_env = "ANTHROPIC_API_KEY"  # la clave se lee de esta variable de entorno
```

Docker y los puertos usan los programas del sistema (`docker`, `netstat`/`lsof`; en Linux,
`/proc`), y la IA usa `curl` (incluido en Windows 10 y posteriores): warprust no enlaza clientes
HTTP ni runtimes asíncronos. La IA nunca ejecuta nada: escribe el comando para que lo revises.

## Requisitos

- Rust estable (1.85 o superior) instalado con [rustup](https://rustup.rs/).
- Windows 10 1809+ (ConPTY), macOS o Linux (X11 o Wayland).
- En Linux, en tiempo de ejecución: `libxkbcommon-x11` (X11) o `libwayland-client` (Wayland),
  que casi cualquier escritorio ya trae.

## Uso

```bash
cargo run --release
cargo run --release -- --cwd ~/proyectos/mi-app     # abrir en un directorio
cargo run --release -- -e docker compose logs -f    # lanzar un programa en vez del shell
cargo run --release -- --no-restore                 # sin restaurar ni guardar la sesión
```

El ejecutable queda en `target/release/warprust` (`warprust.exe` en Windows, con el icono
incrustado si están las Build Tools de Visual Studio).

## Desarrollo

```bash
cargo test                          # incluye bash, zsh y fish reales si están instalados (Unix)
cargo clippy --all-targets -- -D warnings
cargo fmt
```
