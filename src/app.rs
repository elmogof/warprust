//! Bucle de la aplicación: ventana winit + sesión de terminal + renderer.
//!
//! El bucle usa `ControlFlow::Wait`: sin eventos, la aplicación duerme y no
//! consume CPU. Solo se redibuja cuando el PTY produce salida (`Wakeup`), al
//! redimensionar o al hacer scroll.

use std::num::NonZeroU32;
use std::rc::Rc;

use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use crate::font::FontCache;
use crate::input;
use crate::palette::Palette;
use crate::renderer::{self, Frame, PADDING};
use crate::terminal::{self, GridSize, Session, SessionOptions};

/// Tamaño de fuente base en puntos lógicos (se multiplica por el DPI).
const FONT_SIZE: f32 = 14.0;
const APP_NAME: &str = "warprust";

/// Eventos que llegan desde el hilo del PTY al hilo de la UI.
#[derive(Debug)]
pub enum UserEvent {
    Wakeup,
    Title(String),
    PtyWrite(String),
    Exit,
}

/// Puente `alacritty_terminal` → winit. Es `Clone + Send` para usarse en el hilo del PTY.
#[derive(Clone)]
pub struct Listener(EventLoopProxy<UserEvent>);

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let ev = match event {
            TermEvent::Wakeup => UserEvent::Wakeup,
            TermEvent::Title(t) => UserEvent::Title(t),
            TermEvent::ResetTitle => UserEvent::Title(String::new()),
            TermEvent::Exit | TermEvent::ChildExit(_) => UserEvent::Exit,
            other => match terminal::pty_reply(&other) {
                Some(s) => UserEvent::PtyWrite(s),
                None => return,
            },
        };
        let _ = self.0.send_event(ev);
    }
}

/// Todo lo que existe mientras la ventana está abierta.
struct Running {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    font: FontCache,
    session: Session<Listener>,
}

pub struct App {
    proxy: EventLoopProxy<UserEvent>,
    options: SessionOptions,
    palette: Palette,
    modifiers: ModifiersState,
    running: Option<Running>,
    next_id: u64,
}

impl App {
    pub fn run(options: SessionOptions) -> Result<(), Box<dyn std::error::Error>> {
        let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
        event_loop.set_control_flow(ControlFlow::Wait);
        let mut app = App {
            proxy: event_loop.create_proxy(),
            options,
            palette: Palette::new(),
            modifiers: ModifiersState::empty(),
            running: None,
            next_id: 1,
        };
        event_loop.run_app(&mut app)?;
        Ok(())
    }

    fn start(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<Running, Box<dyn std::error::Error>> {
        let attrs = Window::default_attributes()
            .with_title(APP_NAME)
            .with_inner_size(LogicalSize::new(960.0, 600.0));
        let window = Rc::new(event_loop.create_window(attrs)?);

        let context = softbuffer::Context::new(Rc::clone(&window))?;
        let surface = softbuffer::Surface::new(&context, Rc::clone(&window))?;

        let font = FontCache::load(FONT_SIZE * window.scale_factor() as f32)?;
        let size = grid_size(window.inner_size(), &font);

        let id = self.next_id;
        self.next_id += 1;
        let session = Session::spawn(
            self.options.clone(),
            size,
            cell_px(&font),
            Listener(self.proxy.clone()),
            id,
        )?;

        Ok(Running {
            window,
            surface,
            font,
            session,
        })
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        match self.start(event_loop) {
            Ok(r) => self.running = Some(r),
            Err(err) => {
                eprintln!("{APP_NAME}: no se pudo iniciar: {err}");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let Some(r) = self.running.as_mut() else {
            return;
        };
        match event {
            UserEvent::Wakeup => r.window.request_redraw(),
            UserEvent::Title(t) if t.is_empty() => r.window.set_title(APP_NAME),
            UserEvent::Title(t) => r.window.set_title(&format!("{t} — {APP_NAME}")),
            UserEvent::PtyWrite(s) => r.session.write(s.into_bytes()),
            UserEvent::Exit => event_loop.exit(),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(r) = self.running.as_mut() else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::Resized(size) => {
                let cell = cell_px(&r.font);
                r.session.resize(grid_size(size, &r.font), cell);
                r.window.request_redraw();
            }

            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                r.font.set_size(FONT_SIZE * scale_factor as f32);
                let cell = cell_px(&r.font);
                r.session
                    .resize(grid_size(r.window.inner_size(), &r.font), cell);
                r.window.request_redraw();
            }

            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),

            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let mods = self.modifiers;

                // Atajos de la propia aplicación.
                if mods.shift_key() {
                    let scroll = match event.logical_key {
                        Key::Named(NamedKey::PageUp) => Some(Scroll::PageUp),
                        Key::Named(NamedKey::PageDown) => Some(Scroll::PageDown),
                        _ => None,
                    };
                    if let Some(s) = scroll {
                        r.session.term.lock().scroll_display(s);
                        r.window.request_redraw();
                        return;
                    }
                }
                if mods.control_key() {
                    let zoom = match event.logical_key.as_ref() {
                        Key::Character("=") | Key::Character("+") => Some(1.0),
                        Key::Character("-") => Some(-1.0),
                        Key::Character("0") => Some(0.0),
                        _ => None,
                    };
                    if let Some(delta) = zoom {
                        let base = FONT_SIZE * r.window.scale_factor() as f32;
                        let px = if delta == 0.0 {
                            base
                        } else {
                            r.font.size() + delta * 2.0
                        };
                        r.font.set_size(px);
                        let cell = cell_px(&r.font);
                        r.session
                            .resize(grid_size(r.window.inner_size(), &r.font), cell);
                        r.window.request_redraw();
                        return;
                    }
                }

                let mode = *r.session.term.lock().mode();
                if let Some(bytes) = input::key_to_bytes(&event, mods, mode) {
                    // Escribir vuelve al final del historial, como en cualquier terminal.
                    r.session.term.lock().scroll_display(Scroll::Bottom);
                    r.session.write(bytes);
                }
            }

            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => (y * 3.0) as i32,
                    MouseScrollDelta::PixelDelta(p) => (p.y / r.font.cell_height as f64) as i32,
                };
                if lines != 0 {
                    let mut term = r.session.term.lock();
                    if term.mode().contains(TermMode::ALT_SCREEN) {
                        // En programas a pantalla completa (vim, less, htop) se
                        // envían flechas en lugar de mover el historial.
                        let seq: &[u8] = if lines > 0 { b"\x1b[A" } else { b"\x1b[B" };
                        drop(term);
                        for _ in 0..lines.unsigned_abs() {
                            r.session.write(seq);
                        }
                    } else {
                        term.scroll_display(Scroll::Delta(lines));
                        drop(term);
                        r.window.request_redraw();
                    }
                }
            }

            WindowEvent::RedrawRequested => {
                let size = r.window.inner_size();
                let (Some(w), Some(h)) =
                    (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                else {
                    return;
                };
                if r.surface.resize(w, h).is_err() {
                    return;
                }
                let Ok(mut buffer) = r.surface.buffer_mut() else {
                    return;
                };
                {
                    let term = r.session.term.lock();
                    let mut frame = Frame {
                        pixels: &mut buffer,
                        width: w.get(),
                        height: h.get(),
                    };
                    renderer::draw(&mut frame, &term, &mut r.font, &self.palette);
                }
                let _ = buffer.present();
            }

            _ => {}
        }
    }
}

fn grid_size(size: PhysicalSize<u32>, font: &FontCache) -> GridSize {
    let w = size.width.saturating_sub(2 * PADDING);
    let h = size.height.saturating_sub(2 * PADDING);
    GridSize {
        columns: (w / font.cell_width).max(2) as usize,
        lines: (h / font.cell_height).max(1) as usize,
    }
}

fn cell_px(font: &FontCache) -> (u16, u16) {
    (font.cell_width as u16, font.cell_height as u16)
}
