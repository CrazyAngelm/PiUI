//! The X11 helper marks confirmed pointer actions with a short ring around
//! the real pointer position. The ring is an override-redirect window: the
//! window manager never manages or focuses it, and its empty input shape lets
//! every click and pointer query pass through to the windows below.
use std::{
    sync::{OnceLock, mpsc},
    thread,
    time::Duration,
};
use x11rb::connection::Connection;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    Arc, ChangeGCAux, ClipOrdering, ConfigureWindowAux, ConnectionExt as _, CreateGCAux,
    CreateWindowAux, Rectangle, StackMode, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT};

/// Outer diameter and ring width in pixels, close to a standard cursor.
const EDGE: u16 = 32;
const RING: u16 = 4;
/// How long the ring stays visible; the default double-click time.
const VISIBLE: Duration = Duration::from_millis(500);

static POINTER: OnceLock<Option<mpsc::Sender<(i16, i16)>>> = OnceLock::new();

/// Shows the ring centred on a root-window point. Never blocks or fails the
/// action: without the Shape extension there is no ring. Call it outside a
/// server grab: the first call connects and waits for the X server.
pub(super) fn mark(x: i16, y: i16) {
    if let Some(sender) = POINTER.get_or_init(spawn) {
        let _ = sender.send((x, y));
    }
}

fn spawn() -> Option<mpsc::Sender<(i16, i16)>> {
    let (send, receive) = mpsc::channel();
    let (ready, started) = mpsc::channel();
    thread::Builder::new()
        .name("computer-use-pointer".into())
        .spawn(move || match Marker::new() {
            Some(marker) => {
                let _ = ready.send(true);
                marker.run(&receive);
            }
            None => {
                let _ = ready.send(false);
            }
        })
        .ok()?;
    started.recv().ok()?.then_some(send)
}

struct Marker {
    conn: RustConnection,
    window: Window,
}

impl Marker {
    fn new() -> Option<Self> {
        let (conn, screen) = x11rb::connect(None).ok()?;
        conn.shape_query_version().ok()?.reply().ok()?;
        let screen = conn.setup().roots.get(screen)?.clone();
        let window = conn.generate_id().ok()?;
        // The selection colour of common desktop themes, or white on a
        // visual without that colour.
        let color = conn
            .alloc_color(screen.default_colormap, 0x3500, 0x8400, 0xe400)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map_or(screen.white_pixel, |reply| reply.pixel);
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            screen.root,
            0,
            0,
            EDGE,
            EDGE,
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &CreateWindowAux::new()
                .background_pixel(color)
                .override_redirect(1),
        )
        .ok()?
        .check()
        .ok()?;
        let marker = Self { conn, window };
        marker.shape_ring()?;
        Some(marker)
    }

    fn shape_ring(&self) -> Option<()> {
        let mask = self.conn.generate_id().ok()?;
        let gc = self.conn.generate_id().ok()?;
        self.conn
            .create_pixmap(1, mask, self.window, EDGE, EDGE)
            .ok()?;
        self.conn
            .create_gc(gc, mask, &CreateGCAux::new().foreground(0))
            .ok()?;
        let whole = |inset: u16| Arc {
            x: inset as i16,
            y: inset as i16,
            width: EDGE - 2 * inset,
            height: EDGE - 2 * inset,
            angle1: 0,
            angle2: 360 * 64,
        };
        let drawn = self
            .conn
            .poly_fill_rectangle(mask, gc, &[Rectangle { x: 0, y: 0, width: EDGE, height: EDGE }])
            .is_ok()
            && self
                .conn
                .change_gc(gc, &ChangeGCAux::new().foreground(1))
                .is_ok()
            && self.conn.poly_fill_arc(mask, gc, &[whole(0)]).is_ok()
            && self
                .conn
                .change_gc(gc, &ChangeGCAux::new().foreground(0))
                .is_ok()
            && self.conn.poly_fill_arc(mask, gc, &[whole(RING)]).is_ok()
            && self
                .conn
                .shape_mask(shape::SO::SET, shape::SK::BOUNDING, self.window, 0, 0, mask)
                .is_ok()
            // An empty input region: the ring never receives or hides input.
            && self
                .conn
                .shape_rectangles(
                    shape::SO::SET,
                    shape::SK::INPUT,
                    ClipOrdering::UNSORTED,
                    self.window,
                    0,
                    0,
                    &[],
                )
                .is_ok();
        let _ = self.conn.free_gc(gc);
        let _ = self.conn.free_pixmap(mask);
        let checked = self.conn.get_input_focus().ok()?.reply().is_ok();
        (drawn && checked).then_some(())
    }

    fn run(&self, receive: &mpsc::Receiver<(i16, i16)>) {
        let mut shown = false;
        loop {
            let next = if shown {
                receive.recv_timeout(VISIBLE)
            } else {
                receive
                    .recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            };
            match next {
                Ok((x, y)) => {
                    let radius = i32::from(EDGE / 2);
                    let moved = self.conn.configure_window(
                        self.window,
                        &ConfigureWindowAux::new()
                            .x(i32::from(x) - radius)
                            .y(i32::from(y) - radius)
                            .stack_mode(StackMode::ABOVE),
                    );
                    shown = moved.is_ok() && self.conn.map_window(self.window).is_ok();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let _ = self.conn.unmap_window(self.window);
                    shown = false;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            if self.conn.flush().is_err() {
                return;
            }
        }
    }
}

impl Drop for Marker {
    fn drop(&mut self) {
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.flush();
    }
}
