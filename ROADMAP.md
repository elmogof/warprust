# Roadmap

Prioridades pensadas para un flujo full stack: contenedores Docker, Node, React, React Native,
micro frontends y microservicios, con muchas terminales abiertas a la vez.

Cada fase tiene un **presupuesto de RAM**. Si una funcionalidad no cabe, se rediseña o se vuelve
opcional (feature de cargo o plugin que no se carga si no se usa).

| Fase | Presupuesto (release, 1 ventana) |
| --- | --- |
| 0. Esqueleto | < 25 MB con 1 shell |
| 1. Sesiones y paneles | < 40 MB con 6 shells |
| 2. Contexto de desarrollo | < 50 MB con 6 shells + git |
| 3. Bloques y productividad | < 60 MB |
| 4. Opcionales | Cero coste si están desactivados |

## Fase 0: Esqueleto ✅

- [x] Ventana nativa (winit) con renderizado por CPU (softbuffer + fontdue).
- [x] PTY multiplataforma (Unix pty / Windows ConPTY) y emulación VT (`alacritty_terminal`).
- [x] Teclado: texto, Ctrl+letra, Alt como Meta, flechas en modo aplicación, teclas F.
- [x] Scroll del historial, zoom, colores 256/truecolor, cursor según el modo.
- [x] CI en Linux, Windows y macOS.

Pendiente menor antes de la fase 1: portapapeles (copiar/pegar con selección de ratón),
fuente de respaldo para emojis y CJK, cursor parpadeante, IME.

## Fase 1: Sesiones, pestañas y paneles agrupados por proyecto

El corazón de la app. Es lo que más se usa a diario.

- [ ] Varias sesiones en una ventana: pestañas y paneles divididos (horizontal/vertical).
- [ ] **Grupos por proyecto o temática**: un grupo "Tienda" contiene `front`, `api`, `docker`;
      se pueden plegar, renombrar y colorear.
- [ ] Guardar y restaurar el layout al cerrar y abrir (directorios, comandos, tamaños).
- [ ] Paleta de comandos (`Ctrl+Shift+P`) para saltar entre grupos y sesiones.
- [ ] Configuración en `~/.config/warprust/config.toml` (`serde` + `toml`): fuente, tema, atajos.
- [ ] Temas (claro/oscuro y archivos de tema).

## Fase 2: Contexto de desarrollo

- [ ] **Explorador de directorios lateral**: navegar carpetas y abrir una terminal en cualquiera
      (clic o `Enter`), con favoritos por proyecto. Vigilancia de cambios con `notify`.
- [ ] **Información de git en vivo** con `gix` (gitoxide, sin lanzar procesos `git`):
  - rama actual, ahead/behind respecto al remoto,
  - archivos modificados, en stage y sin seguimiento,
  - stash, último commit, remoto y si es GitHub o GitLab (enlace a la rama o al MR/PR).
- [ ] Barra de contexto por sesión: directorio, rama, versión de Node (`.nvmrc`/`package.json`),
      estado del último comando.
- [ ] Detección del directorio actual del shell (OSC 7) para que la información siga al `cd`.

## Fase 3: Bloques y productividad

- [ ] **Bloques de comando** al estilo Warp: cada comando con su salida, código de salida y duración.
      Se detectan con marcas de shell integration (OSC 133) que inyectamos en bash, zsh, fish y
      PowerShell.
- [ ] Acciones sobre un bloque: copiar comando, copiar salida, colapsar, volver a ejecutar.
- [ ] Búsqueda en la salida (`Ctrl+F`) con filtro, útil para logs largos de Docker o Metro.
- [ ] Historial de comandos buscable y compartido entre sesiones del mismo proyecto.
- [ ] **Launch configs por proyecto**: un archivo `warprust.toml` en el repo describe las sesiones
      (`docker compose up`, `npm run dev`, `npx react-native start`, cada micro frontend...).
      Un clic levanta todo el entorno con su layout.

## Fase 4: Opcionales (desactivados por defecto)

- [ ] Panel de Docker con `bollard`: contenedores activos, puertos, logs en una sesión nueva,
      reiniciar o parar. Solo consulta el socket cuando el panel está visible.
- [ ] Puertos en uso y el proceso que los ocupa.
- [ ] Autocompletado de comandos, flags y rutas (specs en formato de datos, cargadas bajo demanda).
- [ ] Workflows: comandos guardados con parámetros.
- [ ] IA (de lenguaje natural a comando, explicar un error) mediante un proveedor externo vía HTTP.
      Nunca un modelo local dentro del proceso.
- [ ] Backend de renderizado GPU (wgpu) opcional para pantallas 4K con mucho texto en movimiento.

## Fuera del alcance

- Cuentas, sincronización en la nube y colaboración en tiempo real (Warp Drive).
- Telemetría.
