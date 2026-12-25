//! Peças da tela. A interface é refeita a cada evento: quem desenha o botão já pergunta se foi clicado.

use crate::font::{Font, Shaped};
use crate::geom::{Color, Rect, with_alpha};
use crate::gfx::Gfx;
use crate::icon::{self, Icon};
use crate::sys;
use crate::text::{Text, pos};
use crate::theme::Theme;
use std::borrow::Cow;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    /// Só Ctrl, sem mais nada.
    pub const fn only_ctrl(self) -> bool {
        self.ctrl && !self.shift && !self.alt
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub vk: u16,
    pub m: Mods,
}

/// Teclas usadas pelo programa (códigos do Windows).
pub mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const ENTER: u16 = 0x0d;
    pub const ESC: u16 = 0x1b;
    pub const SPACE: u16 = 0x20;
    pub const PGUP: u16 = 0x21;
    pub const PGDN: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const INSERT: u16 = 0x2d;
    pub const DELETE: u16 = 0x2e;
    pub const F1: u16 = 0x70;
    pub const F2: u16 = 0x71;
    pub const F3: u16 = 0x72;
    pub const F5: u16 = 0x74;
    pub const F11: u16 = 0x7a;
    pub const PLUS: u16 = 0xbb;
    pub const COMMA: u16 = 0xbc;
    pub const MINUS: u16 = 0xbd;
    /// A tecla do acento grave muda de lugar conforme o teclado; `win.rs` traduz para esta.
    pub const GRAVE: u16 = 0xc0;
    pub const SLASH: u16 = 0xbf;
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    Text,
    SizeH,
    SizeV,
}

pub const LEFT: usize = 0;
pub const RIGHT: usize = 1;
pub const MIDDLE: usize = 2;

#[derive(Default)]
pub struct Input {
    pub mx: i32,
    pub my: i32,
    pub mouse_in: bool,
    pub down: [bool; 3],
    pub pressed: [bool; 3],
    pub released: [bool; 3],
    pub press_at: [(i32, i32); 3],
    pub clicks: u8,
    pub wheel: f32,
    pub hwheel: f32,
    pub mods: Mods,
    pub key: Option<Key>,
    pub text: String,
}

impl Input {
    /// A tecla é esta combinação? Se for, ninguém mais recebe.
    pub fn take(&mut self, vk: u16, ctrl: bool, shift: bool, alt: bool) -> bool {
        if self.key == Some(Key { vk, m: Mods { ctrl, shift, alt } }) {
            self.key = None;
            return true;
        }
        false
    }
    pub fn plain(&mut self, vk: u16) -> bool {
        self.take(vk, false, false, false)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Só aparece ao passar o mouse.
    Ghost,
    Soft,
    Primary,
    Danger,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Check {
    Off,
    Part,
    On,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy)]
pub struct Style {
    pub font: Font,
    pub size: f32,
    pub color: Color,
}

/// Rolagem que desliza até o destino.
#[derive(Default, Clone, Debug)]
pub struct Scroll {
    pub pos: f32,
    pub to: f32,
}

impl Scroll {
    pub fn jump(&mut self, v: f32) {
        self.pos = v;
        self.to = v;
    }
    /// Garante que o trecho `a..b` apareça numa área de altura `view`.
    pub fn reveal(&mut self, a: f32, b: f32, view: f32) {
        if a < self.to {
            self.to = a;
        } else if b > self.to + view {
            self.to = b - view;
        }
    }
}

struct Tip {
    r: Rect,
    text: String,
    keys: String,
}

pub struct Ui {
    pub g: Gfx,
    pub t: Theme,
    /// Escala do monitor vezes o zoom escolhido.
    pub k: f32,
    pub inp: Input,
    pub now: Instant,
    pub layer: u8,
    covers: Vec<(u8, Rect)>,
    next_covers: Vec<(u8, Rect)>,
    pub cursor: Cursor,
    /// Quem está segurando o mouse (barra de rolagem, divisória, seleção). Zero: ninguém.
    pub drag: u64,
    pub drag_from: (i32, i32),
    pub drag_base: f32,
    tip: Option<Tip>,
    tip_at: Option<(Rect, Instant)>,
    /// Quem acabou de ser clicado não mostra dica de novo até o mouse sair de cima.
    hush: Option<Rect>,
    /// Clicaram ou digitaram neste quadro.
    touched: bool,
    pub again: bool,
    pub animate: bool,
    pub wake: Option<Instant>,
    blink_from: Instant,
    /// Onde está o cursor de texto, para o Windows pôr a janelinha de acento e emoji perto.
    pub caret: Option<Rect>,
    pub focused_window: bool,
    /// Tudo o que foi escrito neste quadro e onde. Só no modo de teste.
    pub log: Option<Vec<(String, Rect)>>,
}

impl Ui {
    pub fn new(w: i32, h: i32, k: f32, dark: bool) -> windows::core::Result<Self> {
        let now = Instant::now();
        Ok(Self {
            g: Gfx::new(w, h)?,
            t: Theme::new(dark),
            k,
            inp: Input::default(),
            now,
            layer: 0,
            covers: Vec::new(),
            next_covers: Vec::new(),
            cursor: Cursor::Arrow,
            drag: 0,
            drag_from: (0, 0),
            drag_base: 0.0,
            tip: None,
            tip_at: None,
            hush: None,
            touched: false,
            again: false,
            animate: false,
            wake: None,
            blink_from: now,
            caret: None,
            focused_window: true,
            log: None,
        })
    }

    pub fn begin(&mut self) {
        self.now = Instant::now();
        self.g.begin();
        self.covers = std::mem::take(&mut self.next_covers);
        self.layer = 0;
        self.cursor = Cursor::Arrow;
        self.tip = None;
        self.touched = self.inp.key.is_some() || !self.inp.text.is_empty() || self.inp.pressed.contains(&true);
        if self.hush.is_some_and(|r| !r.contains(self.inp.mx, self.inp.my)) {
            self.hush = None;
        }
        self.again = false;
        self.animate = false;
        self.wake = None;
        self.caret = None;
        if let Some(l) = &mut self.log {
            l.clear();
        }
        if self.inp.key.is_some() || !self.inp.text.is_empty() || self.inp.pressed[LEFT] {
            self.blink_from = self.now;
        }
        if !self.inp.down[LEFT] && !self.inp.released[LEFT] {
            self.drag = 0;
        }
    }

    /// Desenha a dica por cima de tudo e fecha o quadro.
    pub fn finish(&mut self) {
        if self.next_covers != self.covers {
            // Algo abriu ou fechou por cima: o realce debaixo do mouse precisa ser refeito.
            self.again = true;
        }
        let Some(tip) = self.tip.take() else {
            self.tip_at = None;
            return;
        };
        let since = match self.tip_at {
            Some((r, t)) if r == tip.r => t,
            _ => {
                self.tip_at = Some((tip.r, self.now));
                self.now
            }
        };
        let due = since + Duration::from_millis(450);
        if self.now < due {
            self.wake_at(due);
            return;
        }
        let st = self.st(self.t.text);
        let sk = self.st(self.t.muted);
        let pad = self.s(8);
        let wt = self.width(&tip.text, st);
        let wk = if tip.keys.is_empty() { 0 } else { self.width(&tip.keys, sk) + self.s(12) };
        let (w, h) = (wt + wk + pad * 2, self.s(28));
        let mut x = tip.r.x + self.s(4);
        let mut y = tip.r.bottom() + self.s(5);
        x = x.min(self.g.w - w - self.s(6)).max(self.s(6));
        if y + h > self.g.h - self.s(4) {
            y = tip.r.y - h - self.s(5);
        }
        let r = Rect::new(x, y, w, h);
        self.panel_box(r, self.s(5));
        self.text(r.x + pad, r.cy(), &tip.text, st);
        if wk > 0 {
            self.text(r.right() - pad - (wk - self.s(12)), r.cy(), &tip.keys, sk);
        }
    }

    pub fn wake_at(&mut self, t: Instant) {
        self.wake = Some(self.wake.map_or(t, |w| w.min(t)));
    }

    /// Medida lógica para pixels da tela.
    pub fn s(&self, v: i32) -> i32 {
        (v as f32 * self.k).round() as i32
    }

    // ---- camadas ----

    /// Entra numa camada por cima (menu, janela): o que está embaixo de `r` deixa de sentir o mouse.
    pub fn enter(&mut self, r: Rect) {
        self.layer += 1;
        self.next_covers.push((self.layer, r));
    }
    pub fn leave(&mut self) {
        self.layer -= 1;
    }
    pub fn over(&self, r: Rect) -> bool {
        self.drag == 0 && self.over_any(r)
    }
    fn over_any(&self, r: Rect) -> bool {
        let (x, y) = (self.inp.mx, self.inp.my);
        self.inp.mouse_in && r.contains(x, y) && self.g.clip().contains(x, y) && !self.covers.iter().any(|(l, c)| *l > self.layer && c.contains(x, y))
    }
    pub fn pressed(&self, r: Rect) -> bool {
        self.inp.pressed[LEFT] && self.over(r)
    }
    pub fn clicked(&self, r: Rect) -> bool {
        self.inp.released[LEFT] && self.over(r) && r.contains(self.inp.press_at[LEFT].0, self.inp.press_at[LEFT].1)
    }
    pub fn right_clicked(&self, r: Rect) -> bool {
        self.inp.pressed[RIGHT] && self.over(r)
    }
    pub fn holding(&self, r: Rect) -> bool {
        self.inp.down[LEFT] && self.over(r) && r.contains(self.inp.press_at[LEFT].0, self.inp.press_at[LEFT].1)
    }

    // ---- texto ----

    pub fn st(&self, color: Color) -> Style {
        Style { font: Font::Ui, size: 14.0, color }
    }
    pub fn small(&self, color: Color) -> Style {
        Style { font: Font::Ui, size: 12.0, color }
    }
    pub fn bold(&self, color: Color) -> Style {
        Style { font: Font::UiBold, size: 14.0, color }
    }

    pub fn shape(&mut self, s: &str, st: Style) -> Rc<Shaped> {
        self.g.shape(st.font, st.size * self.k, s)
    }
    pub fn width(&mut self, s: &str, st: Style) -> i32 {
        self.shape(s, st).width.ceil() as i32
    }
    pub fn base(&self, cy: i32, size: f32) -> i32 {
        cy + (size * self.k * 0.35).round() as i32
    }
    /// Escreve a partir de `x`, centrado na altura `cy`. Devolve a largura.
    pub fn text(&mut self, x: i32, cy: i32, s: &str, st: Style) -> i32 {
        let sh = self.shape(s, st);
        self.note(Rect::new(x, cy - 8, sh.width as i32, 16), s);
        let base = self.base(cy, st.size);
        self.g.text(x as f32, base, &sh, st.color);
        sh.width.ceil() as i32
    }
    fn note(&mut self, r: Rect, s: &str) {
        let seen = r.intersect(self.g.clip());
        if let Some(l) = &mut self.log
            && !seen.is_empty()
            && !s.is_empty()
        {
            l.push((s.to_owned(), seen));
        }
    }
    /// Encurta com reticências para caber.
    pub fn fit(&mut self, s: &str, st: Style, max: i32) -> Rc<Shaped> {
        let sh = self.shape(s, st);
        if sh.width <= max as f32 {
            return sh;
        }
        let dots = self.shape("…", st).width;
        let room = max as f32 - dots;
        if room <= 0.0 {
            return self.shape(if max > 0 { "…" } else { "" }, st);
        }
        let mut cut = 0;
        for (i, &(b, _)) in sh.stops.iter().enumerate() {
            let end = sh.stops.get(i + 1).map_or(sh.width, |n| n.1);
            if end > room {
                cut = b as usize;
                break;
            }
        }
        let short = format!("{}…", s.get(..cut).unwrap_or("").trim_end());
        self.shape(&short, st)
    }
    /// Texto dentro de um retângulo, com reticências se não couber. Devolve a largura usada.
    pub fn text_in(&mut self, r: Rect, s: &str, st: Style, al: Align) -> i32 {
        if r.w <= 0 {
            return 0;
        }
        self.note(r, s);
        let sh = self.fit(s, st, r.w);
        let x = match al {
            Align::Left => r.x as f32,
            Align::Center => (r.x as f32 + (r.w as f32 - sh.width) / 2.0).max(r.x as f32),
            Align::Right => r.right() as f32 - sh.width,
        };
        let base = self.base(r.cy(), st.size);
        self.g.text(if al == Align::Left { x } else { x.round() }, base, &sh, st.color);
        sh.width.ceil() as i32
    }
    /// Encurta pelo começo: em caminho de pasta, o fim é o que interessa.
    pub fn text_tail(&mut self, r: Rect, s: &str, st: Style) -> i32 {
        let sh = self.shape(s, st);
        if sh.width <= r.w as f32 {
            return self.text_in(r, s, st, Align::Left);
        }
        let dots = self.shape("…", st).width;
        let from = sh.width - (r.w as f32 - dots);
        let cut = sh.stops.iter().find(|p| p.1 >= from).map_or(s.len(), |p| p.0 as usize);
        let short = format!("…{}", s.get(cut..).unwrap_or(""));
        self.text_in(r, &short, st, Align::Left)
    }
    /// Quebra em linhas que cabem em `max` pixels. O que passar de `most` linhas termina em reticências.
    pub fn wrap_most(&mut self, s: &str, st: Style, max: i32, most: usize) -> Vec<String> {
        let mut out = self.wrap(s, st, max);
        if out.len() > most {
            out.truncate(most);
            if let Some(l) = out.last_mut() {
                l.push_str(" …");
            }
        }
        out
    }
    /// Quebra em linhas que cabem em `max` pixels.
    pub fn wrap(&mut self, s: &str, st: Style, max: i32) -> Vec<String> {
        let mut out = Vec::new();
        for para in s.lines() {
            let mut line = String::new();
            for word in para.split(' ') {
                let cand = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
                if self.width(&cand, st) > max && !line.is_empty() {
                    out.push(std::mem::take(&mut line));
                    line = word.to_owned();
                } else {
                    line = cand;
                }
                // Sozinha já não cabe (nome de ramo, caminho): continua embaixo, em vez de perder o fim.
                while let Some(cut) = self.overflow(&line, st, max) {
                    let rest = line.split_off(cut);
                    out.push(std::mem::replace(&mut line, rest));
                }
            }
            out.push(line);
        }
        out
    }
    /// Onde cortar para o começo caber em `max`. `None`: cabe tudo, ou não há onde cortar.
    fn overflow(&mut self, s: &str, st: Style, max: i32) -> Option<usize> {
        let sh = self.shape(s, st);
        if sh.width <= max as f32 {
            return None;
        }
        let first = s.chars().next()?.len_utf8();
        let cut = sh.stops.iter().rev().find(|p| p.1 <= max as f32).map_or(first, |p| (p.0 as usize).max(first));
        (cut < s.len()).then_some(cut)
    }

    // ---- texto técnico, só para ler ----

    /// Altura que o texto pede nesta largura.
    pub fn raw_h(&mut self, d: &mut Raw, w: i32) -> i32 {
        let (cw, lh, _) = self.raw_cell();
        let cols = (w / cw).max(8) as usize;
        if d.cols != cols {
            d.cols = cols;
            d.rows = wrap_rows(&d.t, cols);
        }
        (d.rows.len() as i32).saturating_mul(lh)
    }
    fn raw_cell(&self) -> (i32, i32, i32) {
        let lh = self.s(18);
        let (asc, desc, col) = self.g.fonts.mono_metrics(Raw::SIZE * self.k);
        (col.round().max(1.0) as i32, lh, ((lh as f32 - asc - desc) / 2.0 + asc).round() as i32)
    }
    pub fn raw(&mut self, id: u64, r: Rect, d: &mut Raw) {
        let full = self.raw_h(d, r.w);
        let (cw, lh, base) = self.raw_cell();
        let off = self.scroll(&mut d.sc, r, full);
        let (px, c) = (Raw::SIZE * self.k, self.t.muted);
        self.g.push_clip(r);
        let first = (off / lh) as usize;
        for i in first..(first + (r.h / lh).max(0) as usize + 2).min(d.rows.len()) {
            let (l, a, b) = d.rows[i];
            let row = Rect::new(r.x, r.y + i as i32 * lh - off, r.w, lh);
            let line = flat(&d.t.lines[l][a..b]);
            self.note(row, &line);
            self.g.mono(row.x, row.y + base, cw, px, &line, c, false, false);
        }
        self.g.pop_clip();
        self.scrollbar(id, &mut d.sc, Rect { w: r.w + self.s(8), ..r }, full);
    }

    // ---- ícones ----

    pub fn icon(&mut self, r: Rect, i: Icon, size: i32, c: Color) {
        let s = self.s(size);
        let b = r.centered(s, s);
        self.g.icon(b.x, b.y, s, i, c);
    }
    pub fn file_icon(&mut self, r: Rect, i: Icon, faded: bool) {
        let s = self.s(16);
        let b = r.centered(s, s);
        let dark = self.t.dark;
        self.g.file_icon(b.x, b.y, s, i, dark, if faded { 120 } else { 255 });
    }
    /// Rodinha girando enquanto algo trabalha.
    pub fn spinner(&mut self, r: Rect, c: Color) {
        let phase = clock_ms() / 90 % 8;
        let (cx, cy) = (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0);
        let rad = 5.0 * self.k;
        for i in 0..8u128 {
            let a = i as f32 * std::f32::consts::FRAC_PI_4;
            let age = (phase + 8 - i) % 8;
            let alpha = 255 - age as u32 * 28;
            self.g.disc(cx + a.cos() * rad, cy + a.sin() * rad, 1.25 * self.k, with_alpha(c, alpha));
        }
        self.wake_at(self.now + Duration::from_millis(90));
    }

    // ---- botões ----

    pub fn button_w(&mut self, label: &str, icon: bool, size: f32) -> i32 {
        let st = Style { font: Font::Ui, size, color: 0 };
        let w = if label.is_empty() { 0 } else { self.width(label, st) };
        let i = if icon { self.s(14) + if label.is_empty() { 0 } else { self.s(5) } } else { 0 };
        w + i + self.s(16)
    }

    pub fn button(&mut self, r: Rect, label: &str, icon: Option<Icon>, look: Look, enabled: bool) -> bool {
        let over = enabled && self.over(r);
        let hold = enabled && self.holding(r);
        let t = &self.t;
        let (bg, border, fg) = match look {
            Look::Ghost => (
                if hold {
                    t.active
                } else if over {
                    t.hover
                } else {
                    0
                },
                0,
                t.text,
            ),
            Look::Soft => (
                if hold {
                    t.active
                } else if over {
                    t.hover
                } else {
                    t.button
                },
                t.border,
                t.text,
            ),
            Look::Primary => {
                let c = if t.dark { 0xff2f_6fb5 } else { 0xff3d_5bcb };
                (
                    if hold {
                        crate::geom::mix(c, 0xff00_0000, 40)
                    } else if over {
                        crate::geom::mix(c, 0xffff_ffff, 24)
                    } else {
                        c
                    },
                    0,
                    0xffff_ffff,
                )
            }
            Look::Danger => {
                let c = if t.dark { 0xffa8_4247 } else { 0xffb8_3a2b };
                (
                    if hold {
                        crate::geom::mix(c, 0xff00_0000, 40)
                    } else if over {
                        crate::geom::mix(c, 0xffff_ffff, 24)
                    } else {
                        c
                    },
                    0,
                    0xffff_ffff,
                )
            }
        };
        let fg = if enabled { fg } else { t.faint };
        let bg = if enabled || look == Look::Ghost { bg } else { t.panel };
        let rad = self.s(4);
        if border != 0 {
            self.g.round_border(r, rad, bg, border, 1.max(self.s(1)));
        } else if bg != 0 {
            self.g.round(r, rad, bg);
        }
        let st = Style { font: Font::Ui, size: if r.h <= self.s(24) { 12.0 } else { 14.0 }, color: fg };
        let tw = if label.is_empty() { 0 } else { self.width(label, st) };
        let iw = if icon.is_some() { self.s(14) } else { 0 };
        let gap = if icon.is_some() && !label.is_empty() { self.s(5) } else { 0 };
        let total = (tw + iw + gap).min(r.w - self.s(8));
        let mut x = r.x + (r.w - total) / 2;
        if let Some(i) = icon {
            self.icon(Rect::new(x, r.y, iw, r.h), i, 14, fg);
            x += iw + gap;
        }
        if !label.is_empty() {
            self.text_in(Rect::new(x, r.y, r.right() - self.s(4) - x, r.h), label, st, Align::Left);
        }
        if over {
            self.cursor = Cursor::Hand;
        }
        enabled && self.clicked(r)
    }

    pub fn icon_btn(&mut self, r: Rect, i: Icon, on: bool, tip: &str, keys: &str) -> bool {
        self.icon_btn_c(r, i, if on { self.t.accent } else { self.t.muted }, true, tip, keys)
    }
    pub fn icon_btn_c(&mut self, r: Rect, i: Icon, c: Color, enabled: bool, tip: &str, keys: &str) -> bool {
        let over = enabled && self.over(r);
        if over {
            let bg = if self.holding(r) { self.t.active } else { self.t.hover };
            let bg = if self.g_is_bar(r) { with_alpha(self.t.text, 24) } else { bg };
            self.g.round(r, self.s(4), bg);
            self.cursor = Cursor::Hand;
        }
        let c = if !enabled {
            with_alpha(c, 90)
        } else if over && c == self.t.muted {
            self.t.text
        } else {
            c
        };
        self.icon(r, i, 14, c);
        if !tip.is_empty() {
            self.tip(r, tip, keys);
        }
        enabled && self.clicked(r)
    }
    /// Barra de título e rodapé têm o fundo da cor do realce: ali o realce é uma película.
    fn g_is_bar(&self, r: Rect) -> bool {
        self.layer == 0 && (r.bottom() <= self.s(34) || r.y >= self.g.h - self.s(32))
    }

    pub fn tip(&mut self, r: Rect, text: &str, keys: &str) {
        self.note(r, text);
        if !self.over(r) {
            return;
        }
        if self.touched || self.inp.down[LEFT] || self.inp.down[RIGHT] {
            self.hush = Some(r);
        } else if self.hush.is_none() {
            self.tip = Some(Tip { r, text: text.to_owned(), keys: keys.to_owned() });
        }
    }

    pub fn checkbox(&mut self, r: Rect, c: Check) -> bool {
        let s = self.s(15);
        let b = r.centered(s, s);
        let over = self.over(r);
        let border = if over { self.t.muted } else { self.t.border };
        self.g.round_border(b, self.s(3), self.t.paper, border, 1.max(self.s(1)));
        match c {
            Check::On => self.icon(b, icon::I_CHECK, 12, self.t.accent),
            Check::Part => self.icon(b, icon::I_MINUS, 12, self.t.accent),
            Check::Off => {}
        }
        if over {
            self.cursor = Cursor::Hand;
        }
        self.clicked(r)
    }

    /// Caixa flutuante: sombra, fundo e borda.
    pub fn panel_box(&mut self, r: Rect, rad: i32) {
        self.g.shadow(r, rad, self.s(18), self.t.shadow);
        self.g.round_border(r, rad, self.t.popup, self.t.border, 1.max(self.s(1)));
    }

    /// Etiqueta de tecla de atalho.
    pub fn keycap(&mut self, right: i32, cy: i32, keys: &str) -> i32 {
        if keys.is_empty() {
            return 0;
        }
        let st = self.small(self.t.faint);
        let w = self.width(keys, st);
        self.text(right - w, cy, keys, st);
        w
    }

    // ---- rolagem ----

    /// Cuida da roda do mouse e do deslize. Devolve o deslocamento em pixels inteiros.
    pub fn scroll(&mut self, sc: &mut Scroll, r: Rect, content: i32) -> i32 {
        let max = (content - r.h).max(0) as f32;
        if self.inp.wheel != 0.0 && !self.inp.mods.ctrl && self.over_any(r) {
            sc.to -= self.inp.wheel * 3.0 * self.s(22) as f32;
            self.inp.wheel = 0.0;
        }
        self.glide(sc, max)
    }
    pub fn glide(&mut self, sc: &mut Scroll, max: f32) -> i32 {
        sc.to = sc.to.clamp(0.0, max);
        let d = sc.to - sc.pos;
        if d.abs() < 1.0 {
            sc.pos = sc.to;
        } else {
            sc.pos += d * 0.38;
            self.animate = true;
        }
        sc.pos = sc.pos.clamp(0.0, max);
        sc.pos.round() as i32
    }

    /// Barra de rolagem fina na direita de `r`.
    pub fn scrollbar(&mut self, id: u64, sc: &mut Scroll, r: Rect, content: i32) {
        if content <= r.h || r.h <= 0 {
            return;
        }
        let w = self.s(10);
        let track = Rect::new(r.right() - w, r.y, w, r.h);
        let max = (content - r.h) as f32;
        let th = ((i64::from(r.h) * i64::from(r.h) / i64::from(content)) as i32).max(self.s(26)).min(r.h);
        let free = (r.h - th) as f32;
        let y = r.y + (sc.pos / max * free).round() as i32;
        let thumb = Rect::new(track.x + self.s(2), y, w - self.s(4), th);
        let id = id | 1 << 63;
        if self.pressed(track) {
            self.drag = id;
            self.drag_from = (self.inp.mx, self.inp.my);
            if !Rect::new(track.x, y, w, th).contains(self.inp.mx, self.inp.my) {
                sc.jump(((self.inp.my - r.y - th / 2) as f32 / free * max).clamp(0.0, max));
            }
            self.drag_base = sc.pos;
        }
        let mine = self.drag == id;
        if mine && self.inp.down[LEFT] && free > 0.0 {
            let d = (self.inp.my - self.drag_from.1) as f32;
            sc.jump((self.drag_base + d / free * max).clamp(0.0, max));
        }
        if self.over(r) || mine {
            let c = if mine || self.over(track) { self.t.scroll_hover } else { self.t.scroll };
            self.g.round(thumb, thumb.w / 2, c);
        }
    }

    /// Divisória que se arrasta. Devolve o quanto andou desde o começo do arrasto.
    pub fn splitter(&mut self, id: u64, r: Rect, horizontal: bool, base: f32) -> Option<f32> {
        let id = id | 1 << 62;
        let over = self.over(r);
        if over || self.drag == id {
            self.cursor = if horizontal { Cursor::SizeV } else { Cursor::SizeH };
        }
        if self.pressed(r) {
            self.drag = id;
            self.drag_from = (self.inp.mx, self.inp.my);
            self.drag_base = base;
        }
        if self.drag == id && self.inp.down[LEFT] {
            let d = if horizontal { self.inp.my - self.drag_from.1 } else { self.inp.mx - self.drag_from.0 };
            return Some(self.drag_base + d as f32 / self.k);
        }
        None
    }

    // ---- cursor de texto ----

    pub fn blink(&mut self) -> bool {
        if !self.focused_window {
            return true;
        }
        let ms = self.now.duration_since(self.blink_from).as_millis() as u64;
        // Depois de um tempo parado fica aceso, para o programa dormir de vez.
        if ms > 12_000 {
            return true;
        }
        let half = 530;
        self.wake_at(self.blink_from + Duration::from_millis((ms / half + 1) * half));
        (ms / half).is_multiple_of(2)
    }

    // ---- campo de uma linha ----

    /// Devolve `true` se foi clicado (quem chama põe o foco).
    pub fn field(&mut self, r: Rect, f: &mut Field, focused: bool, hint: &str, size: f32) -> bool {
        let st = Style { font: Font::Ui, size, color: self.t.text };
        if focused {
            f.keys(&mut self.inp);
        }
        let line = f.t.lines[0].clone();
        let sh = self.shape(&line, st);
        let over = self.over(r);
        if over {
            self.cursor = Cursor::Text;
        }
        let id = 1 << 61 | (r.y as u64) << 16 | r.x as u64;
        let mut clicked = false;
        let at = |mx: i32, f: &Field| {
            let b = sh.byte_at((mx - r.x) as f32 + f.off);
            pos(0, b.min(line.len()))
        };
        if self.pressed(r) {
            clicked = true;
            let p = at(self.inp.mx, f);
            match self.inp.clicks {
                2 => f.t.select_word(p),
                3.. => f.t.select_all(),
                _ => {
                    f.t.set(p, self.inp.mods.shift);
                    self.drag = id;
                }
            }
        } else if self.drag == id && self.inp.down[LEFT] {
            let p = at(self.inp.mx, f);
            f.t.set(p, true);
            self.cursor = Cursor::Text;
        }
        let cx = sh.x_at(f.t.cur.c);
        let room = r.w as f32 - 2.0;
        if cx - f.off > room {
            f.off = cx - room;
        }
        if cx < f.off {
            f.off = cx;
        }
        f.off = f.off.clamp(0.0, (sh.width - room).max(0.0));
        self.g.push_clip(r);
        let base = self.base(r.cy(), size);
        let (h0, h1) = (r.cy() - self.s(9), r.cy() + self.s(9));
        if line.is_empty() {
            let st = Style { color: self.t.faint, ..st };
            let hs = self.fit(hint, st, r.w);
            self.note(r, hint);
            self.g.text(r.x as f32, base, &hs, st.color);
        } else {
            self.note(r, &line);
            if f.t.has_sel() && focused {
                let (a, b) = f.t.sel();
                let (xa, xb) = (sh.x_at(a.c), sh.x_at(b.c));
                let sel = Rect::new((r.x as f32 + xa - f.off) as i32, h0, (xb - xa) as i32, h1 - h0);
                self.g.rect(sel, self.t.selection);
            }
            self.g.text(r.x as f32 - f.off, base, &sh, st.color);
        }
        if focused {
            let c = Rect::new((r.x as f32 + cx - f.off) as i32, h0, self.s(2).max(1), h1 - h0);
            self.caret = Some(c);
            if self.blink() {
                self.g.rect(c, self.t.accent);
            }
        }
        self.g.pop_clip();
        clicked
    }

    // ---- texto de várias linhas (mensagem do commit) ----

    /// Quebra sozinho no fim da largura. Devolve `true` se foi clicado.
    pub fn memo(&mut self, r: Rect, t: &mut Text, sc: &mut Scroll, focused: bool, hint: &str, size: f32) -> bool {
        let px = size * self.k;
        let (asc, desc, col) = self.g.fonts.mono_metrics(px);
        let cw = col.round().max(1.0) as i32;
        let lh = (px * 1.5).round() as i32;
        let base = ((lh as f32 - asc - desc) / 2.0 + asc).round() as i32;
        let cols = (r.w / cw).max(8) as usize;
        let mut follow = false;
        if focused {
            if !self.inp.text.is_empty() {
                let s = std::mem::take(&mut self.inp.text);
                t.insert(&s);
                follow = true;
            }
            if let Some(k) = self.inp.key {
                let free = !k.m.ctrl && !k.m.alt;
                let used = match k.vk {
                    vk::ENTER if free => {
                        t.insert("\n");
                        true
                    }
                    vk::UP | vk::DOWN if free => {
                        let rows = wrap_rows(t, cols);
                        let at = row_of(&rows, t.cur);
                        let x = cells(&t.lines[t.cur.l][rows[at].1..t.cur.c]);
                        let to = if k.vk == vk::UP { at.checked_sub(1) } else { Some(at + 1).filter(|i| *i < rows.len()) };
                        let p = match to {
                            Some(i) => pos_in(t, rows[i], x),
                            None if k.vk == vk::UP => pos(0, 0),
                            None => t.end(),
                        };
                        t.set(p, k.m.shift);
                        true
                    }
                    vk::TAB => false,
                    _ => edit_key(t, k, false),
                };
                if used {
                    self.inp.key = None;
                    follow = true;
                }
            }
        }
        let rows = wrap_rows(t, cols);
        let content = rows.len() as i32 * lh;
        if follow {
            let i = row_of(&rows, t.cur) as i32;
            sc.reveal((i * lh) as f32, ((i + 1) * lh) as f32, r.h as f32);
        }
        let off = self.scroll(sc, r, content);
        let id = 1 << 60 | (r.y as u64) << 16 | r.x as u64;
        let mut clicked = false;
        let at = |ui: &Self| {
            let i = ((ui.inp.my - r.y + off) / lh).clamp(0, rows.len() as i32 - 1) as usize;
            pos_in(t, rows[i], ((ui.inp.mx - r.x) as f32 / cw as f32).round().max(0.0) as usize)
        };
        if self.over(r) {
            self.cursor = Cursor::Text;
        }
        if self.pressed(r) {
            clicked = true;
            let p = at(self);
            match self.inp.clicks {
                2 => t.select_word(p),
                3.. => t.select_line(p.l),
                _ => {
                    t.set(p, self.inp.mods.shift);
                    self.drag = id;
                }
            }
        } else if self.drag == id && self.inp.down[LEFT] {
            let p = at(self);
            t.set(p, true);
            self.cursor = Cursor::Text;
        }
        self.g.push_clip(r);
        if t.is_blank() && t.lines.len() == 1 {
            let c = self.t.faint;
            self.note(r, hint);
            self.g.mono(r.x, r.y + base, cw, px, hint, c, false, false);
        }
        let (a, b) = t.sel();
        for (i, &(l, x, y)) in rows.iter().enumerate() {
            let top = r.y + i as i32 * lh - off;
            if top + lh < r.y || top > r.bottom() {
                continue;
            }
            let line = &t.lines[l];
            if a != b && focused {
                let s = if a.l < l {
                    x
                } else if a.l > l {
                    usize::MAX
                } else {
                    a.c.max(x)
                };
                let e = if b.l > l {
                    y
                } else if b.l < l {
                    0
                } else {
                    b.c.min(y)
                };
                if s < e || a.l <= l && b.l > l && x == y {
                    let (s, e) = (s.min(y), e.max(s.min(y)));
                    let (p, q) = (cells(&line[x..s]) as i32, cells(&line[x..e]) as i32);
                    self.g.rect(Rect::new(r.x + p * cw, top, ((q - p) * cw).max(cw / 2), lh), self.t.selection);
                }
            }
            self.note(Rect::new(r.x, top, r.w, lh), &line[x..y]);
            self.g.mono(r.x, top + base, cw, px, &flat(&line[x..y]), self.t.text, false, false);
        }
        if focused {
            let i = row_of(&rows, t.cur);
            let c = Rect::new(r.x + cells(&t.lines[t.cur.l][rows[i].1..t.cur.c]) as i32 * cw, r.y + i as i32 * lh - off + 1, self.s(2).max(1), lh - 2);
            self.caret = Some(c);
            if self.blink() {
                self.g.rect(c, self.t.accent);
            }
        }
        self.g.pop_clip();
        self.scrollbar(id, sc, Rect { w: r.w + self.s(8), ..r }, content);
        clicked
    }

    /// Escolha entre poucas opções, lado a lado. Devolve a que foi clicada.
    pub fn segments(&mut self, r: Rect, names: &[&str], on: usize) -> Option<usize> {
        let mut out = None;
        self.g.round_border(r, self.s(5), self.t.paper, self.t.border, 1);
        let mut left = r.inset(self.s(2), self.s(2));
        for (i, n) in names.iter().enumerate() {
            let w = left.w / (names.len() - i) as i32;
            let b = left.cut_left(w);
            let now = i == on;
            if now {
                self.g.round(b, self.s(4), self.t.active);
            } else if self.over(b) {
                self.g.round(b, self.s(4), self.t.hover);
                self.cursor = Cursor::Hand;
            }
            let st = self.st(if now { self.t.text } else { self.t.muted });
            self.text_in(b, n, st, Align::Center);
            if self.clicked(b) && !now {
                out = Some(i);
            }
        }
        out
    }

    /// As cinco luzes da largada. Acendem conforme o trabalho anda; sem porcentagem, correm em sequência.
    pub fn lights(&mut self, x: i32, cy: i32, pct: Option<u32>, since: Instant) -> i32 {
        let (gap, rad) = (self.s(10), 3.2 * self.k);
        let ms = self.now.saturating_duration_since(since).as_millis() as u32;
        for i in 0..5u32 {
            let on = match pct {
                Some(p) => p >= i * 20 + 10 || i == 0,
                None => ms / 170 % 7 > i,
            };
            let c = if on { self.t.lights } else { with_alpha(self.t.text, 46) };
            self.g.disc((x + gap / 2) as f32 + (i as i32 * gap) as f32, cy as f32, rad, c);
        }
        self.wake_at(self.now + Duration::from_millis(if pct.is_some() { 250 } else { 85 }));
        gap * 5
    }
}

fn cells(s: &str) -> usize {
    s.chars().fold(0, |n, c| n + crate::text::char_cells(c, n, 4))
}
/// O mesmo texto com espaços no lugar de cada tabulação.
fn flat(s: &str) -> Cow<'_, str> {
    if !s.contains('\t') {
        return s.into();
    }
    let (mut out, mut n) = (String::with_capacity(s.len() + 16), 0);
    for c in s.chars() {
        let w = crate::text::char_cells(c, n, 4);
        n += w;
        if c == '\t' { out.extend(std::iter::repeat_n(' ', w)) } else { out.push(c) }
    }
    out.into()
}

/// Texto em que a pessoa se baseia para deixar algo rodar. Sai inteiro, em colunas e na ordem em que foi escrito: palavra
/// comprida continua embaixo e letra invisível aparece. A quebra fica guardada, então um texto enorme não pesa.
#[derive(Default)]
pub struct Raw {
    t: Text,
    rows: Vec<(usize, usize, usize)>,
    cols: usize,
    sc: Scroll,
}

impl Raw {
    const SIZE: f32 = 12.0;

    pub fn new(s: &str) -> Self {
        Self { t: Text::new(s), ..Self::default() }
    }
    pub fn is_empty(&self) -> bool {
        self.t.is_blank()
    }
}

/// Linhas da tela: (linha do texto, começo, fim).
fn wrap_rows(t: &Text, cols: usize) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    for (l, s) in t.lines.iter().enumerate() {
        let (mut from, mut n, mut space) = (0, 0, None);
        for (i, c) in s.char_indices() {
            let w = crate::text::char_cells(c, n, 4);
            if n + w > cols && i > from {
                let cut = space.filter(|c| *c > from).unwrap_or(i);
                out.push((l, from, cut));
                n = cells(&s[cut..i]);
                from = cut;
                space = None;
            }
            n += w;
            if c == ' ' {
                space = Some(i + 1);
            }
        }
        out.push((l, from, s.len()));
    }
    out
}
fn row_of(rows: &[(usize, usize, usize)], p: crate::text::Pos) -> usize {
    rows.iter().rposition(|r| r.0 == p.l && r.1 <= p.c).unwrap_or(0)
}
fn pos_in(t: &Text, (l, a, b): (usize, usize, usize), x: usize) -> crate::text::Pos {
    let mut n = 0;
    let s = &t.lines[l];
    for (i, c) in s[a..b].char_indices() {
        if n >= x {
            return pos(l, a + i);
        }
        n += crate::text::char_cells(c, n, 4);
    }
    // No fim de uma linha quebrada, fica antes da quebra: senão o cursor pularia para a de baixo.
    if b < s.len() { t.prev(pos(l, b)) } else { pos(l, b) }
}

/// Relógio contínuo, só para animações.
pub fn clock_ms() -> u128 {
    use std::sync::OnceLock;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis()
}

/// Para um campo de uma linha só. Ninguém procura por mais do que isto, e um texto enorme colado por engano pesaria em cada
/// tecla.
fn one_line(s: &str) -> String {
    const MOST: usize = 4000;
    let s: String = s.trim_end_matches(['\r', '\n']).chars().take(MOST).collect();
    s.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

#[derive(Default)]
pub struct Field {
    pub t: Text,
    off: f32,
}

impl Field {
    pub fn new(s: &str) -> Self {
        let mut f = Self::default();
        f.set(s);
        f
    }
    pub fn set(&mut self, s: &str) {
        self.t.load(&one_line(s));
        let end = self.t.end();
        self.t.set(end, false);
        self.off = 0.0;
    }
    pub fn text(&self) -> &str {
        &self.t.lines[0]
    }
    pub fn is_empty(&self) -> bool {
        self.t.lines[0].is_empty()
    }
    pub fn select_all(&mut self) {
        self.t.select_all();
    }
    /// Consome as teclas que fazem sentido num campo de uma linha.
    pub fn keys(&mut self, inp: &mut Input) {
        if !inp.text.is_empty() {
            let s = std::mem::take(&mut inp.text);
            self.t.insert(&s);
        }
        let Some(k) = inp.key else { return };
        if matches!(k.vk, vk::ENTER | vk::TAB | vk::UP | vk::DOWN | vk::PGUP | vk::PGDN | vk::ESC) {
            return;
        }
        if edit_key(&mut self.t, k, true) {
            inp.key = None;
        }
    }
}

/// Teclas de edição comuns ao editor e aos campos. Devolve `true` se a tecla serviu.
pub fn edit_key(t: &mut Text, k: Key, single: bool) -> bool {
    let (c, s) = (k.m.ctrl, k.m.shift);
    if k.m.alt {
        return false;
    }
    match k.vk {
        vk::LEFT => {
            let p = if !s && !c && t.has_sel() {
                t.sel().0
            } else if c {
                t.prev_word(t.cur)
            } else {
                t.prev(t.cur)
            };
            t.set(p, s);
        }
        vk::RIGHT => {
            let p = if !s && !c && t.has_sel() {
                t.sel().1
            } else if c {
                t.next_word(t.cur)
            } else {
                t.next(t.cur)
            };
            t.set(p, s);
        }
        vk::HOME => {
            let p = if c || single { pos(0, 0) } else { t.home(t.cur) };
            t.set(p, s);
        }
        vk::END => {
            let p = if c { t.end() } else { pos(t.cur.l, usize::MAX) };
            t.set(p, s);
        }
        vk::BACK => t.backspace(c),
        vk::DELETE if s && !c => return cut(t),
        vk::DELETE => t.delete(c),
        vk::INSERT if s => paste(t, single),
        vk::INSERT if c => copy(t),
        _ if c => match (k.vk as u8 as char, s) {
            ('A', false) => t.select_all(),
            ('C', false) => copy(t),
            ('X', false) => return cut(t),
            ('V', _) => paste(t, single),
            ('Z', false) => {
                t.undo();
            }
            ('Y', false) | ('Z', true) => {
                t.redo();
            }
            _ => return false,
        },
        _ => return false,
    }
    true
}

pub fn copy(t: &mut Text) {
    if t.has_sel() {
        sys::clipboard_set(&t.sel_text());
    } else if t.lines.len() > 1 {
        // Sem seleção, copia a linha inteira, como no VS Code e no Zed.
        sys::clipboard_set(&format!("{}\n", t.lines[t.cur.l]));
    }
}

pub fn cut(t: &mut Text) -> bool {
    if t.has_sel() {
        sys::clipboard_set(&t.sel_text());
        t.insert("");
    } else if t.lines.len() > 1 {
        copy(t);
        t.delete_lines();
    }
    true
}

pub fn paste(t: &mut Text, single: bool) {
    if let Some(s) = sys::clipboard_get() {
        if single {
            t.insert(&one_line(&s));
        } else {
            t.insert(&s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quebra_nao_perde_o_fim_de_uma_palavra_comprida() {
        let mut ui = Ui::new(600, 300, 1.0, true).unwrap();
        let st = ui.st(0);
        let branch = format!("funcionalidade/{};calc.exe", "a".repeat(300));
        for s in [branch.as_str(), &format!("Apagar o ramo {branch}?"), "uma frase comum que passa de uma linha só, com `acentuação`", "", "ação"] {
            let v = ui.wrap(s, st, 200);
            assert_eq!(v.concat().replace(' ', ""), s.replace(' ', ""), "não some nada");
            assert!(v.iter().all(|l| ui.width(l, st) <= 200), "{v:?}");
        }
        assert_eq!(ui.wrap("largura menor que uma letra", st, 1).concat(), "larguramenorqueumaletra");
        let v = ui.wrap_most(&branch, st, 200, 2);
        assert!(v.len() == 2 && v[1].ends_with(" …"));
    }

    #[test]
    fn texto_tecnico_sai_inteiro() {
        let mut ui = Ui::new(600, 300, 1.0, true).unwrap();
        let s = format!("git status\necho {};calc.exe\n\tfoto\u{202e}gpj.exe", "a".repeat(300));
        let mut d = Raw::new(&s);
        let high = ui.raw_h(&mut d, 300);
        assert!(d.rows.len() > 8 && high == d.rows.len() as i32 * 18);
        let back: Vec<String> = (0..3).map(|n| d.rows.iter().filter(|r| r.0 == n).map(|&(l, a, b)| &d.t.lines[l][a..b]).collect()).collect();
        assert_eq!(back.join("\n"), s);
        assert_eq!(cells("foto\u{202e}gpj.exe"), 12, "o sinal que inverte ocupa a coluna dele");
        assert_eq!(flat("a\tb\t"), "a   b   ");
        assert!(matches!(flat("sem tabulação"), Cow::Borrowed(_)));
        assert!(Raw::new(" \n ").is_empty());
    }

    #[test]
    fn campo_de_uma_linha_nao_engole_um_texto_enorme() {
        assert_eq!(one_line("um\r\ndois\ntrês\r\n\r\n"), "um dois três");
        let f = Field::new(&"ação ".repeat(100_000));
        assert_eq!(f.text().chars().count(), 4000);
    }

    #[test]
    fn mensagem_quebra_em_palavras() {
        let t = Text::new("uma frase com ção no meio\n\nabcdefghijklmnopq");
        let rows = wrap_rows(&t, 10);
        let got: Vec<&str> = rows.iter().map(|r| &t.lines[r.0][r.1..r.2]).collect();
        assert_eq!(got, ["uma frase ", "com ção ", "no meio", "", "abcdefghij", "klmnopq"]);
        assert_eq!(row_of(&rows, pos(0, 0)), 0);
        assert_eq!(row_of(&rows, pos(0, 10)), 1);
        assert_eq!(row_of(&rows, t.end()), 5);
        assert_eq!(pos_in(&t, rows[1], 5), pos(0, 16));
        assert_eq!(pos_in(&t, rows[2], 99), pos(0, t.lines[0].len()));
    }
}
