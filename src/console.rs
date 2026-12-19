use crate::c;
use cpui::{Color, Font, Key, KeyCode, Rect, Sizing, Ui};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};
use std::{
    io::{Read, Write},
    num::NonZeroU16,
    path::Path,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

pub struct Terminal {
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    rx: Receiver<Vec<u8>>,
    tx: Sender<Vec<u8>>,
    parser: vt100::Parser<Replies>,
    pub exit: Option<String>,
    pub focus: bool,
    pub interactive: bool,
    pub name: String,
}
struct Replies(Sender<Vec<u8>>);
impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        s: &mut vt100::Screen,
        _: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        end: char,
    ) {
        let a = params.first().and_then(|x| x.first()).copied().unwrap_or(0);
        let (y, x) = s.cursor_position();
        let response = match (end, a) {
            ('n', 6) => format!("\x1b[{};{}R", y + 1, x + 1),
            ('n', 5) => "\x1b[0n".into(),
            ('c', 0) => "\x1b[?1;2c".into(),
            _ => return,
        };
        let _ = self.0.send(response.into_bytes());
    }
}
fn size(rows: u16, cols: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}
fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}
fn palette(v: vt100::Color, def: Color, ansi: &[u32; 16]) -> Color {
    let rgb = |r: u8, g: u8, b: u8| c(u32::from_be_bytes([0, r, g, b]));
    match v {
        vt100::Color::Default => def,
        vt100::Color::Rgb(r, g, b) => rgb(r, g, b),
        vt100::Color::Idx(n) if n < 16 => c(ansi[n as usize]),
        vt100::Color::Idx(n) if n < 232 => {
            let n = n - 16;
            let val = |i: u8| if i == 0 { 0 } else { 55 + 40 * i };
            rgb(val(n / 36), val(n / 6 % 6), val(n % 6))
        }
        vt100::Color::Idx(n) => {
            let shade = (n - 232) * 10 + 8;
            rgb(shade, shade, shade)
        }
    }
}
impl Terminal {
    pub fn spawn(
        exe: &Path,
        cwd: &Path,
        args: &[String],
        name: String,
        interactive: bool,
    ) -> Result<Self, String> {
        let pair = portable_pty::native_pty_system()
            .openpty(size(32, 105))
            .map_err(|e| e.to_string())?;
        let mut cmd = CommandBuilder::new(exe);
        cmd.cwd(cwd);
        cmd.args(args);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let (out, rx) = mpsc::sync_channel(256);
        thread::spawn(move || {
            let mut buf = [0; 16384];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || out.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let (tx, input) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            while let Ok(data) = input.recv() {
                if writer
                    .write_all(&data)
                    .and_then(|_| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let parser = vt100::Parser::new_with_callbacks(nz(32), nz(105), 4000, Replies(tx.clone()));
        Ok(Self {
            child,
            master: pair.master,
            rx,
            tx,
            parser,
            exit: None,
            focus: true,
            interactive,
            name,
        })
    }
    pub fn poll(&mut self) {
        for bytes in self.rx.try_iter().take(100) {
            self.parser.process(&bytes);
        }
        if self.exit.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            self.exit = Some(status.exit_code().to_string());
        }
    }
    pub fn text(&self) -> String {
        self.parser.screen().contents()
    }
    pub fn send(&mut self, data: &str) {
        if self.exit.is_none() && !data.is_empty() {
            self.parser.screen_mut().set_scrollback(0);
            let _ = self.tx.send(data.as_bytes().to_vec());
        }
    }
    fn keyboard(&mut self, ui: &mut Ui<'_>) {
        let data = ui.input();
        let mut keys = String::new();
        let mut text = true;
        for sh in &data.shortcuts {
            match sh.key {
                KeyCode::Char(ch) if sh.mods.ctrl || sh.mods.cmd => {
                    if ch == 'v' {
                        continue;
                    }
                    if ch.is_ascii_alphabetic() {
                        keys.push((ch as u8 & 31) as char);
                        text = false;
                    }
                }
                KeyCode::Char(_) if sh.mods.alt => keys.push('\x1b'),
                KeyCode::Char(_) => {}
                KeyCode::Named(k) => {
                    let app = self.parser.screen().application_cursor();
                    keys.push_str(match k {
                        Key::Enter if sh.mods.shift => "\x1b\r",
                        Key::Enter => "\r",
                        Key::Escape => "\x1b",
                        Key::Tab if sh.mods.shift => "\x1b[Z",
                        Key::Tab => "\t",
                        Key::Backspace => "\x7f",
                        Key::Delete => "\x1b[3~",
                        Key::Insert => "\x1b[2~",
                        Key::Up if app => "\x1bOA",
                        Key::Down if app => "\x1bOB",
                        Key::Right if app => "\x1bOC",
                        Key::Left if app => "\x1bOD",
                        Key::Up => "\x1b[A",
                        Key::Down => "\x1b[B",
                        Key::Right => "\x1b[C",
                        Key::Left => "\x1b[D",
                        Key::Home => "\x1b[H",
                        Key::End => "\x1b[F",
                        Key::PageUp => "\x1b[5~",
                        Key::PageDown => "\x1b[6~",
                        Key::F1 => "\x1bOP",
                        Key::F2 => "\x1bOQ",
                        Key::F3 => "\x1bOR",
                        Key::F4 => "\x1bOS",
                        Key::F5 => "\x1b[15~",
                        Key::F6 => "\x1b[17~",
                        Key::F7 => "\x1b[18~",
                        Key::F8 => "\x1b[19~",
                        Key::F9 => "\x1b[20~",
                        Key::F10 => "\x1b[21~",
                        Key::F11 => "\x1b[23~",
                        Key::F12 => "\x1b[24~",
                        _ => "",
                    });
                }
            }
        }
        if text && !data.text.is_empty() {
            let wrap = self.parser.screen().bracketed_paste() && data.text.chars().count() > 1;
            if wrap {
                keys.push_str("\x1b[200~");
            }
            keys.push_str(&data.text);
            if wrap {
                keys.push_str("\x1b[201~");
            }
        }
        self.send(&keys);
    }
    pub fn canvas(&mut self, ui: &mut Ui<'_>, blocked: bool, ansi: &[u32; 16]) {
        let mut target = None;
        let screen = self.parser.screen();
        let (cy, cx) = screen.cursor_position();
        let (rows, cols) = screen.size();
        let font = Font::mono(13.);
        let bg = ui.theme().background;
        let fg = ui.theme().foreground;
        let cursor = ui.theme().ring;
        let preedit = ui.theme().warning;
        let r = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .ime()
            .keys(&[Key::Tab, Key::Escape, Key::Up, Key::Down])
            .paint(|p| {
                let (w, h) = p.size();
                let dx = p.measure(font, "0000000000") / 10.;
                let dy = 18.;
                let nx = ((w - 20.) / dx).clamp(10., 340.) as u16;
                let ny = ((h - 18.) / dy).clamp(4., 160.) as u16;
                if nx != cols.get() || ny != rows.get() {
                    target = Some((ny, nx));
                }
                p.rect(Rect::new(0., 0., w, h), bg);
                for y in 0..rows.get().min(ny) {
                    for x in 0..cols.get().min(nx) {
                        let Some(cell) = screen.cell(y, x) else {
                            continue;
                        };
                        if cell.is_wide_continuation() {
                            continue;
                        }
                        let left = 10. + dx * x as f32;
                        let top = 9. + dy * y as f32;
                        let (mut ink, mut fill) = (
                            palette(cell.fgcolor(), fg, ansi),
                            palette(cell.bgcolor(), bg, ansi),
                        );
                        if cell.inverse() {
                            std::mem::swap(&mut ink, &mut fill);
                        }
                        if cell.dim() {
                            ink = ink.mix(fill, 0.32);
                        }
                        let cw = if cell.is_wide() { 2. * dx } else { dx };
                        let rect = Rect::new(left, top, cw, dy);
                        if fill != bg {
                            p.rect(rect, fill);
                        }
                        if cell.has_contents() {
                            p.text(
                                if cell.bold() { font.bold() } else { font },
                                (left, top),
                                cell.contents(),
                                ink,
                            );
                        }
                        if cell.underline() {
                            p.rect(Rect::new(left, top + dy - 2., cw, 1.), ink);
                        }
                    }
                }
                let (x, y) = (10. + dx * cx as f32, 9. + dy * cy as f32);
                p.ime_caret(Rect::new(x, y, 2., dy));
                if !screen.hide_cursor() && screen.scrollback() == 0 && self.exit.is_none() {
                    p.rect(Rect::new(x, y, 2., dy), cursor);
                }
                if let Some(ime) = p.ime()
                    && !ime.preedit().is_empty()
                {
                    let pre = ime.preedit().to_owned();
                    p.text(font, (x, y), pre, preedit);
                }
            });
        if let Some((y, x)) = target
            && self.master.resize(size(y, x)).is_ok()
        {
            self.parser.set_size(nz(y), nz(x));
            ui.request_repaint();
        }
        if r.hovered() && ui.input().scroll != 0. {
            let offset = self.parser.screen().scrollback() as i32;
            let next = offset + if ui.input().scroll > 0. { 4 } else { -4 };
            self.parser
                .screen_mut()
                .set_scrollback(next.max(0) as usize);
            ui.request_repaint();
        }
        if !blocked {
            if self.focus || r.clicked() {
                ui.focus(&r);
                self.focus = false;
            }
            if r.focused() {
                self.keyboard(ui);
            }
        }
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        if self.exit.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
