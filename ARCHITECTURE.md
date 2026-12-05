# Arquitectura

## Principios

1. **La RAM es el presupuesto principal.** Cada dependencia y cada estructura se justifica por su
   coste en memoria. Medimos en release con `VmRSS` (Linux) o el Administrador de tareas (Windows).
2. **Cero trabajo en reposo.** El bucle de eventos duerme (`ControlFlow::Wait`); solo se dibuja
   cuando hay salida nueva, un redimensionado o una acción del usuario.
3. **Nada en segundo plano que no se vea.** Git, Docker o el explorador solo trabajan mientras su
   panel está visible o el directorio cambia.
4. **Lo opcional es opcional de verdad**: desactivado no crea hilos, procesos ni memoria. Se
   prefiere apoyarse en programas del sistema (`docker`, `curl`, `netstat`) a enlazar clientes
   HTTP o runtimes asíncronos.

## Estado actual (fase 4)

```
               hilo UI (winit)                        hilo "PTY" (uno por sesión)
 ┌──────────────────────────────────────┐          ┌─────────────────────────────────┐
 │ app.rs   ApplicationHandler          │  Msg::   │ pty.rs  PtyLoop                 │
 │   ├─ input.rs  tecla → bytes ─────────┼─Input───▶│   lee/escribe el PTY            │
 │   ├─ renderer.rs  Term → framebuffer │          │   OscScanner parte el trozo en  │
 │   │    (vista virtual: plegados,     │          │   cada OSC 133 → Tracker deja   │
 │   │     filtro, barras de bloque)    │◀─Wakeup──┤   marcas en el grid y BlockLog  │
 │   └─ font.rs   glifos en caché       │  proxy   │   parsea VT (Arc<FairMutex<Term>>)│
 │ softbuffer::Surface (CPU)            │          └──────────────┬──────────────────┘
 └──────────────────────────────────────┘                         │
                                                           PTY / ConPTY
                                                                  │
                                         shell + integración (shell.rs: bash, zsh, fish, pwsh)
```

| Módulo | Responsabilidad |
| --- | --- |
| `pty.rs` | Bucle de E/S del PTY (adaptado de `alacritty_terminal`, Apache-2.0) con detección de OSC 7/9;9/133 en el punto exacto del flujo. |
| `blocks.rs` | Bloques: marcas invisibles en el grid, `Tracker` del ciclo del prompt, `BlockLog`, texto de un bloque y vista virtual (`VRow`). |
| `shell.rs` | Cómo lanzar bash, zsh, fish y PowerShell con la integración, sin tocar archivos del usuario. |
| `history.rs` | `history.tsv`: comandos por proyecto, solo se lee al abrir el historial. |
| `launch.rs` | `warprust.toml`: lanzadores del proyecto. |
| `app/blockui.rs` | Fase 3 en la app: selección, plegado, copiar/pegar, búsqueda, historial y lanzadores. |
| `extras/` | Fase 4: Docker, puertos, autocompletado (`specs.toml`), flujos de trabajo e IA. |
| `app/extras.rs` | Fase 4 en la app: listas, confirmaciones y resultados de los hilos de fondo. |
| `app/dev.rs` | Fase 2 en la app: contexto del panel con foco, vigilancia de carpetas, explorador y enlaces. |
| `git.rs` | `gix`: rama, ahead/behind, estado del árbol, stash, último commit, remoto; hilo de fondo. |
| `explorer.rs` | Árbol perezoso de carpetas aplanado en filas; teclado, scroll y relectura por cambios. |
| `context.rs` | Versión de Node del proyecto, rutas cortas con `~` y abrir URLs. |
| `main.rs` | Argumentos (`--cwd`, `-e`, `--no-restore`) y arranque. |
| `app.rs` | Ventana, bucle de eventos, acciones, ratón, sesiones por panel y guardado del estado. |
| `workspace.rs` | Grupos → pestañas → árbol de paneles; cerrar, mover, seleccionar; `state.toml`. |
| `layout.rs` | Árbol de divisiones (fila/columna), rectángulos, divisores y vecinos para el foco. |
| `ui.rs` | Barra lateral de grupos, barra de pestañas y paleta, dibujadas con el renderer de celdas. |
| `commands.rs` | Paleta de comandos (búsqueda difusa) y cuadro de texto para renombrar. |
| `config.rs` | `config.toml`, acciones y atajos configurables. |
| `theme.rs` | Temas incluidos y en archivo; colores de la interfaz derivados del tema. |
| `terminal.rs` | `Session`: PTY + `Term` + `BlockLog` + informe del shell (carpeta, último código). |
| `renderer.rs` | Framebuffer `u32` con recorte por panel; dibuja el grid, texto y cursor. |
| `font.rs` | Encuentra una fuente monoespaciada del sistema y cachea glifos rasterizados. |
| `input.rs` | Traduce teclas de winit a secuencias de escape (modo cursor de aplicación, Ctrl, Alt). |
| `palette.rs` | Tabla de 269 colores a partir del tema, con overrides OSC 4/10/11/12. |

### Detalles de la fase 1

- **Una sola superficie.** Paneles, barra lateral y pestañas se dibujan en el mismo framebuffer
  con un rectángulo de recorte y comparten la caché de glifos: añadir paneles no añade buffers.
- **Paneles ocultos.** Siguen leyendo su PTY (un hilo bloqueado en `read` cuesta casi nada) pero
  no se dibujan; su primer `Wakeup` solo marca la pestaña con un punto de «salida nueva».
- **Directorio actual sin procesos extra.** El PTY va envuelto en un tipo que delega todo en el
  de `alacritty_terminal` y, de paso, pasa los bytes leídos por un autómata de 4 estados que
  reconoce OSC 7 y OSC 9;9 (solo guarda bytes mientras está dentro de una OSC). En Windows se
  lanza PowerShell con `-EncodedCommand` para envolver su `prompt` y que emita OSC 9;9.
- **Estado.** `state.toml` se escribe (a un temporal y luego `rename`) tras cada cambio de
  estructura, al perder el foco la ventana y al cerrar.

### Detalles de la fase 2

- **Git en un solo hilo de fondo.** Recibe peticiones por canal, las agrupa 150 ms (guardar varios
  archivos o un `git add` = un cálculo) y abre y suelta el repositorio en cada cálculo, así que no
  se quedan cachés ni packs mapeados entre refrescos. El estado se guarda por repositorio, no por
  sesión: seis terminales en el mismo repo cuestan lo mismo que una.
- **Cuándo se refresca.** Al cambiar el foco o el directorio del panel, al terminar un comando
  (OSC 133;D), al volver a la ventana y cuando `notify` ve cambios en `.git` (HEAD, index, refs)
  o en las carpetas abiertas del explorador. Los eventos de solo lectura se ignoran para que un
  `git status` de otro programa no provoque bucles.
- **Nada en segundo plano que no se vea.** Sin explorador no se vigila ninguna carpeta del
  proyecto; sin explorador ni barra de contexto no se calcula git. El `watcher` de `notify` se
  crea la primera vez que hace falta.
- **Explorador perezoso.** Solo se leen las carpetas abiertas (con un tope de 2 000 entradas por
  carpeta) y al cerrar una se olvida su listado.
- `gix` va sin red, sin hilos propios (`parallel` desactivado) y solo con `status` y `revision`:
  el binario pasa de 3,4 a 6,5 MB, pero la RAM en reposo apenas cambia.

### Detalles de la fase 3

- **Por qué un bucle de PTY propio.** El `EventLoop` de `alacritty_terminal` lee y parsea por
  trozos con el terminal bloqueado y no expone las OSC que no conoce, así que al ver un `133;C`
  el cursor ya estaría más abajo. `pty.rs` es ese mismo bucle con un cambio: el trozo se parte
  justo detrás de cada OSC que nos interesa, se avanza el parser hasta ahí y se avisa al
  `Tracker`, que ve el cursor en su sitio exacto. De paso, el búfer de lectura pasa de 1 MiB en la
  pila a 64 KiB en el montón (la pila del hilo es de 256 KiB).
- **Bloques sin copiar texto.** El `Tracker` deja una marca de ancho cero (un carácter de uso
  privado, U+F0000 + id·2) en la columna 0 de la línea del comando y otra en la última línea de
  salida. Las marcas viajan con sus filas al hacer scroll, al pasar al historial y al
  redimensionar, y desaparecen con ellas. `BlockLog` guarda solo comando, carpeta, código y
  duración (como mucho 2 000 bloques).
- **PowerShell no tiene «antes de ejecutar»** sencillo, así que no emite `C`: el bloque se crea al
  llegar `D`, tomando el comando de la línea donde estaba `B`.
- **Vista virtual.** Sin plegados ni filtro se dibuja el grid tal cual. Con ellos, el renderer
  recorre el grid de abajo arriba construyendo filas (`VRow::Line` o `VRow::Folded`) hasta llenar
  la pantalla; el scroll de esa vista es propio del panel.
- **Orden de bloqueo:** siempre `term` antes que `blocks` (el hilo del PTY los toma así).
- **El comando de inicio de un panel** (lanzadores, sesión restaurada) espera a la marca `B` del
  primer prompt para que no aparezca escrito antes de que el shell arranque.

### Detalles de la fase 4

- Cada extra es un flag en `[extras]`. Activado, solo trabaja al usarse: la lista de Docker o de
  puertos se calcula en un hilo corto (pila de 256 KiB) que entrega el resultado y termina.
- **IA con `curl`.** La petición se pasa a `curl --config -` por la entrada estándar (URL,
  cabeceras con la clave y cuerpo JSON), así que la clave no aparece en la lista de procesos y
  warprust no enlaza un cliente HTTP ni TLS. Proveedor por defecto: Claude (Messages API,
  `claude-opus-5-5`, esfuerzo bajo, reintento en servidor si el modelo rechaza la petición).
- **Autocompletado** lee `specs.toml` (incluido en el binario como texto), el `package.json` más
  cercano y el historial solo al pulsar `Ctrl+Espacio`. El texto escrito se obtiene del grid,
  desde la posición de la marca `B` hasta el cursor.
- **GPU aplazada**: un fotograma 4K lleno de texto tarda ~8 ms en CPU (`bench_4k`).

### Decisiones y por qué

| Decisión | Alternativa descartada | Motivo |
| --- | --- | --- |
| `alacritty_terminal` (emulador + PTY) | `vte` a mano + `portable-pty` | Emulador maduro y probado; ya incluye ConPTY en Windows, así que no hace falta otra crate de PTY. |
| `softbuffer` (CPU) | `wgpu` / OpenGL | Un contexto GPU reserva decenas de MB (driver, swapchain, atlas). Para una rejilla de texto la CPU basta. El renderer está aislado para añadir GPU como opción. |
| `fontdue` | `cosmic-text`, `swash` | Rasterizador mínimo y rápido. Shaping complejo (ligaduras, emojis compuestos) no es prioridad. |
| `fontdb` solo para buscar | Fuente embebida | No añade MB al binario; usa Cascadia/Consolas en Windows, Menlo en macOS, DejaVu en Linux. |
| Sin `tokio` | Runtime async | Un hilo bloqueante por PTY es más ligero que un runtime. Docker y la IA usan los programas `docker` y `curl` en hilos cortos. |
| CLI de `docker` | `bollard` | `bollard` trae tokio, hyper y TLS; el CLI ya está instalado y solo se ejecuta al abrir la lista. |
| Marcas dentro del grid | Lista de líneas aparte | Las líneas cambian de índice con el scroll, el historial y el reflow; la marca viaja con su fila sin contabilidad extra. |
| `arboard` sin features | Portapapeles a mano por sistema | Solo texto (sin `image`); se crea al copiar o pegar por primera vez. |
| Historial de 5 000 líneas | 10 000+ | Una celda ocupa ~24 bytes; el historial es el mayor consumidor de RAM por sesión. Configurable con `scrollback`. |
| UI propia sobre el renderer de celdas | `egui`, `iced` | Un toolkit añade de 20 a 60 MB; la barra lateral y la paleta son texto con colores. |
| `toml` + `serde` | JSON, formato propio | Legible y editable a mano (`config.toml`, `state.toml`); `toml` sin features de más. |

Medición actual (Linux, X11, release, binario de 7 MB): ~18 MB con un shell; ~26 MB con
6 shells en 3 grupos y una pestaña dividida en tres paneles; ~30 MB con 7 shells, el explorador
abierto y git del proyecto en la barra de contexto; ~22 MB con 2 paneles con bloques y el
explorador, y 36 MB con el historial de ambos lleno (200 000 líneas de salida).

## Hacia dónde va

Las cuatro fases del roadmap están hechas salvo el backend GPU, aplazado hasta que una medición
real lo justifique. Si `app.rs` sigue creciendo, el siguiente paso de orden es repartirlo en
`app/` (acciones, ratón, dibujo) como ya se hizo con `dev.rs`, `blockui.rs` y `extras.rs`.

### Modelo de datos

- **Workspace** → varios **Grupos** (proyecto o temática) → varias **Pestañas** → árbol de
  **Paneles** → cada panel es una **Session**.
- Una sesión oculta sigue leyendo su PTY (el hilo lector es barato), pero no se dibuja.
- El estado de grupos y layouts se serializa en `~/.config/warprust/state.toml` al cerrar.

### UI sin framework pesado

Los paneles laterales (explorador, git, Docker) se dibujan con el mismo renderer de celdas que la
terminal: son "vistas de texto" con colores. Así no se carga un toolkit de UI completo
(`iced`/`egui` añaden de 20 a 60 MB) y todo comparte la caché de glifos. Si alguna vista necesita
algo más rico, se evaluará `egui` detrás de una feature.

### Bloques (como Warp)

Hecho en la fase 3: ver «Detalles de la fase 3».

### Git sin procesos

`gix` abre el repositorio una vez por directorio raíz y se refresca solo cuando `notify` detecta
cambios en `.git/HEAD`, `.git/index` o en `refs/`, o tras cada comando (OSC 133 `D`). Los
resultados se cachean por repositorio, no por sesión, para que 6 terminales en el mismo repo
cuesten lo mismo que una.
