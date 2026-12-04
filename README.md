# warprust

Un controlador de entornos de consola que toma las mejores ideas de [Warp](https://www.warp.dev/),
escrito en Rust y con una regla por encima de todas: **consumir la menor RAM posible**, para que
funcione bien en equipos de desarrollo que ya cargan Docker, Node, navegadores e IDEs.

> Estado: esqueleto. Hoy abre una ventana con un shell real (PTY) funcionando. Ver el
> [ROADMAP](ROADMAP.md) para lo que viene y la [arquitectura](ARCHITECTURE.md) para cómo está hecho.

## Qué hace ya

- Ventana nativa con un shell real: PowerShell en Windows (ConPTY), `$SHELL` en Linux/macOS.
- Emulación VT completa (colores 256/truecolor, negrita, subrayado, pantalla alternativa para
  `vim`, `htop`, `less`...), gracias a `alacritty_terminal`.
- Renderizado por CPU, sin GPU: **~18 MB de RAM** con un shell abierto (medido en Linux, release).
- Historial de 5 000 líneas con scroll (rueda del ratón o `Shift+RePág/AvPág`).
- Zoom con `Ctrl +`, `Ctrl -`, `Ctrl 0`.
- Cero CPU en reposo: solo redibuja cuando hay salida nueva.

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
```

## Desarrollo

```bash
cargo test                          # incluye una prueba que lanza un PTY real (Unix)
cargo clippy --all-targets -- -D warnings
cargo fmt
```
