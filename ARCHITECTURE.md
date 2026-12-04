# Arquitectura

## Principios

1. **La RAM es el presupuesto principal.** Cada dependencia y cada estructura se justifica por su
   coste en memoria. Medimos en release con `VmRSS` (Linux) o el Administrador de tareas (Windows).
2. **Cero trabajo en reposo.** El bucle de eventos duerme (`ControlFlow::Wait`); solo se dibuja
   cuando hay salida nueva, un redimensionado o una acción del usuario.
3. **Nada en segundo plano que no se vea.** Git, Docker o el explorador solo trabajan mientras su
   panel está visible o el directorio cambia.
4. **Lo opcional es opcional de verdad**: features de cargo que ni siquiera se compilan si no se
   activan (IA, Docker, GPU).

## Estado actual (fase 0)

```
               hilo UI (winit)                        hilo "PTY reader" (uno por sesión)
 ┌──────────────────────────────────────┐          ┌─────────────────────────────────┐
 │ app.rs   ApplicationHandler          │  Msg::   │ alacritty_terminal::EventLoop   │
 │   ├─ input.rs  tecla → bytes ─────────┼─Input───▶│   lee/escribe el PTY            │
 │   ├─ renderer.rs  Term → framebuffer │          │   parsea VT y actualiza Term    │
 │   └─ font.rs   glifos en caché       │◀─Wakeup──┤   (Arc<FairMutex<Term>>)        │
 │ softbuffer::Surface (CPU)            │  proxy   └──────────────┬──────────────────┘
 └──────────────────────────────────────┘                         │
                                                           PTY / ConPTY
                                                                  │
                                                         shell (bash, zsh, pwsh...)
```

| Módulo | Responsabilidad |
| --- | --- |
| `main.rs` | Argumentos (`--cwd`, `-e`) y arranque. |
| `app.rs` | Ventana, bucle de eventos, atajos (scroll, zoom), puente de eventos del PTY a la UI. |
| `terminal.rs` | `Session`: crea el PTY, el `Term` y el hilo lector; escribir, redimensionar, cerrar. |
| `renderer.rs` | Dibuja el grid visible, colores, subrayados y cursor en un framebuffer `u32`. |
| `font.rs` | Encuentra una fuente monoespaciada del sistema y cachea glifos rasterizados. |
| `input.rs` | Traduce teclas de winit a secuencias de escape (modo cursor de aplicación, Ctrl, Alt). |
| `palette.rs` | Paleta de 269 colores y resolución de colores con overrides OSC 4/10/11. |

### Decisiones y por qué

| Decisión | Alternativa descartada | Motivo |
| --- | --- | --- |
| `alacritty_terminal` (emulador + PTY) | `vte` a mano + `portable-pty` | Emulador maduro y probado; ya incluye ConPTY en Windows, así que no hace falta otra crate de PTY. |
| `softbuffer` (CPU) | `wgpu` / OpenGL | Un contexto GPU reserva decenas de MB (driver, swapchain, atlas). Para una rejilla de texto la CPU basta. El renderer está aislado para añadir GPU como opción. |
| `fontdue` | `cosmic-text`, `swash` | Rasterizador mínimo y rápido. Shaping complejo (ligaduras, emojis compuestos) no es prioridad. |
| `fontdb` solo para buscar | Fuente embebida | No añade MB al binario; usa Cascadia/Consolas en Windows, Menlo en macOS, DejaVu en Linux. |
| Sin `tokio` | Runtime async | Un hilo bloqueante por PTY es más ligero que un runtime. Se reconsidera si llega Docker/HTTP. |
| Historial de 5 000 líneas | 10 000+ | Una celda ocupa ~24 bytes; el historial es el mayor consumidor de RAM por sesión. Será configurable. |

Medición actual: ~18 MB de RSS con un shell bash abierto (Linux, X11, release, binario de 2,9 MB).

## Hacia dónde va

```
src/
├── main.rs
├── app/            ventana, layout y enrutado de eventos
│   ├── layout.rs   árbol de paneles (split H/V) por pestaña
│   ├── groups.rs   grupos de sesiones por proyecto/temática + persistencia
│   └── palette.rs  paleta de comandos
├── terminal/       Session (sin cambios de fondo), shell integration OSC 7/133 → bloques
├── render/         renderer CPU (actual) + backend GPU opcional (feature "gpu")
├── ui/             widgets propios mínimos: barra lateral, pestañas, barra de contexto
├── context/
│   ├── git.rs      gix: rama, ahead/behind, cambios, stash, remoto GitHub/GitLab
│   ├── fs.rs       explorador de directorios + notify
│   └── node.rs     versión de Node, scripts de package.json
├── docker/         bollard (feature "docker")
└── config/         serde + toml: config global y warprust.toml por proyecto
```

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

Se inyecta un pequeño script de integración en el shell que emite OSC 133 (`A` prompt, `B` inicio
de comando, `C` inicio de salida, `D;código` fin). El `Term` se envuelve para registrar en qué
líneas del grid empieza y termina cada bloque; con eso se pintan separadores, código de salida y
duración, y se habilitan acciones por bloque sin duplicar el texto en memoria.

### Git sin procesos

`gix` abre el repositorio una vez por directorio raíz y se refresca solo cuando `notify` detecta
cambios en `.git/HEAD`, `.git/index` o en `refs/`, o tras cada comando (OSC 133 `D`). Los
resultados se cachean por repositorio, no por sesión, para que 6 terminales en el mismo repo
cuesten lo mismo que una.
