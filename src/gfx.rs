//! Desenho. A interface empilha comandos; no fim do quadro, só os pedaços da tela que mudaram
//! são pintados de novo. Tudo na memória comum, sem placa de vídeo: por isso abre na hora e pesa pouco.

use crate::font::{Bitmap, Font, Fonts, Kind, Shaped, blend_lcd};
use crate::geom::{Color, Rect, alpha_of, mix, with_alpha};
use crate::icon::{Icon, Icons};
use std::rc::Rc;
use windows::Win32::Graphics::Gdi::*;

/// Lado da célula usada para descobrir o que mudou.
const CELL_W: i32 = 96;
const CELL_H: i32 = 32;

pub struct Picture {
    pub id: u64,
    pub w: i32,
    pub h: i32,
    /// BGRA pré-multiplicado.
    pub px: Vec<u32>,
}

enum Cmd {
    Rect(Color),
    Round { r: Rect, rad: i32, fill: Color, border: Color, bw: i32 },
    Shadow { r: Rect, rad: i32, blur: i32, strength: u32 },
    Text { x: f32, base: i32, s: Rc<Shaped>, c: Color },
    Mono { x: i32, base: i32, cw: i32, s: (u32, u32), c: Color, bold: bool, italic: bool, size: f32 },
    Icon { x: i32, y: i32, size: i32, i: Icon, c: Color },
    FileIcon { x: i32, y: i32, size: i32, i: Icon, dark: bool, fade: u32 },
    Picture { x: i32, y: i32, p: Rc<Picture> },
    Box { r: Rect, ch: char, c: Color },
    Lane { from: (i32, i32), to: (i32, i32), w: f32, c: Color },
    Disc { cx: f32, cy: f32, rad: f32, c: Color },
}

struct Entry {
    cmd: Cmd,
    /// Já cortado pelo recorte em vigor.
    area: Rect,
}

pub struct Gfx {
    pub w: i32,
    pub h: i32,
    pub fonts: Fonts,
    pub icons: Icons,
    canvas: Canvas,
    list: Vec<Entry>,
    text: String,
    clips: Vec<Rect>,
    cells: Vec<u64>,
    prev: Vec<u64>,
    cols: i32,
    rows: i32,
    force: bool,
}

/// Imagem da janela inteira, numa memória que o Windows consegue copiar direto para a tela.
struct Canvas {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Canvas {
    fn new(w: i32, h: i32) -> Self {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).expect("sem memória para a imagem da janela");
            let old = SelectObject(dc, bmp.into());
            Self { dc, bmp, old, bits: bits.cast(), w, h }
        }
    }
    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Hash(u64);
impl Hash {
    fn new(tag: u64) -> Self {
        Self(0x9e37_79b9_7f4a_7c15 ^ tag.wrapping_mul(0xff51_afd7_ed55_8ccd))
    }
    fn add(&mut self, v: u64) -> &mut Self {
        self.0 = (self.0 ^ v).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23) ^ (v >> 29);
        self
    }
    fn rect(&mut self, r: Rect) -> &mut Self {
        self.add((r.x as u32 as u64) << 32 | r.y as u32 as u64).add((r.w as u32 as u64) << 32 | r.h as u32 as u64)
    }
    fn bytes(&mut self, b: &[u8]) -> &mut Self {
        for c in b.chunks(8) {
            let mut a = [0u8; 8];
            a[..c.len()].copy_from_slice(c);
            self.add(u64::from_le_bytes(a));
        }
        self.add(b.len() as u64)
    }
}

impl Gfx {
    pub fn new(w: i32, h: i32) -> windows::core::Result<Self> {
        let (w, h) = (w.max(1), h.max(1));
        let mut g = Self {
            w,
            h,
            fonts: Fonts::new()?,
            icons: Icons::default(),
            canvas: Canvas::new(w, h),
            list: Vec::new(),
            text: String::new(),
            clips: Vec::new(),
            cells: Vec::new(),
            prev: Vec::new(),
            cols: 0,
            rows: 0,
            force: true,
        };
        g.size_cells();
        Ok(g)
    }

    fn size_cells(&mut self) {
        self.cols = self.w / CELL_W + 1;
        self.rows = self.h / CELL_H + 1;
        let n = (self.cols * self.rows) as usize;
        self.cells = vec![0; n];
        self.prev = vec![0; n];
        self.force = true;
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) != (self.w, self.h) {
            self.w = w;
            self.h = h;
            self.canvas = Canvas::new(w, h);
            self.size_cells();
        }
    }

    pub fn repaint_all(&mut self) {
        self.force = true;
    }

    pub fn begin(&mut self) {
        self.list.clear();
        self.text.clear();
        self.clips.clear();
        self.clips.push(Rect::new(0, 0, self.w, self.h));
        self.cells.fill(0);
        self.fonts.tick();
    }

    pub fn clip(&self) -> Rect {
        self.clips.last().copied().unwrap_or_default()
    }
    pub fn push_clip(&mut self, r: Rect) {
        let c = self.clip().intersect(r);
        self.clips.push(c);
    }
    pub fn pop_clip(&mut self) {
        if self.clips.len() > 1 {
            self.clips.pop();
        }
    }

    fn push(&mut self, cmd: Cmd, bounds: Rect, hash: u64) {
        let area = bounds.intersect(self.clip());
        if area.is_empty() {
            return;
        }
        let mut h = Hash(hash);
        h.rect(area);
        let hash = h.0;
        let (c0, c1) = (area.x / CELL_W, (area.right() - 1) / CELL_W);
        let (r0, r1) = (area.y / CELL_H, (area.bottom() - 1) / CELL_H);
        for r in r0..=r1.min(self.rows - 1) {
            for c in c0..=c1.min(self.cols - 1) {
                let cell = &mut self.cells[(r * self.cols + c) as usize];
                *cell = (*cell ^ hash).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(17);
            }
        }
        self.list.push(Entry { cmd, area });
    }

    // ---- comandos ----

    pub fn rect(&mut self, r: Rect, c: Color) {
        if alpha_of(c) == 0 {
            return;
        }
        let h = Hash::new(1).rect(r).add(u64::from(c)).0;
        self.push(Cmd::Rect(c), r, h);
    }

    pub fn round(&mut self, r: Rect, rad: i32, fill: Color) {
        self.round_border(r, rad, fill, 0, 0);
    }

    pub fn round_border(&mut self, r: Rect, rad: i32, fill: Color, border: Color, bw: i32) {
        let h = Hash::new(2).rect(r).add((rad as u64) << 32 | u64::from(fill)).add((bw as u64) << 32 | u64::from(border)).0;
        self.push(Cmd::Round { r, rad, fill, border, bw }, r, h);
    }

    pub fn shadow(&mut self, r: Rect, rad: i32, blur: i32, strength: u32) {
        let out = r.inset(-blur, -blur);
        let h = Hash::new(3).rect(r).add((rad as u64) << 32 | blur as u64).add(u64::from(strength)).0;
        self.push(Cmd::Shadow { r, rad, blur, strength }, out, h);
    }

    pub fn shape(&mut self, font: Font, size: f32, text: &str) -> Rc<Shaped> {
        self.fonts.shape(font, size, text)
    }

    /// Escreve um texto já formado; `base` é a linha de apoio das letras.
    pub fn text(&mut self, x: f32, base: i32, s: &Rc<Shaped>, c: Color) {
        if s.glyphs.is_empty() {
            return;
        }
        let up = (s.size * 1.3) as i32 + 2;
        let b = Rect::new(x as i32 - 3, base - up, s.width as i32 + 9, up + (s.size * 0.5) as i32 + 3);
        let h = Hash::new(4).add(s.id).add(u64::from(x.to_bits()) << 32 | base as u32 as u64).add(u64::from(c)).0;
        self.push(Cmd::Text { x, base, s: s.clone(), c }, b, h);
    }

    /// Texto em colunas fixas (código e terminal).
    pub fn mono(&mut self, x: i32, base: i32, cw: i32, size: f32, text: &str, c: Color, bold: bool, italic: bool) {
        if text.trim().is_empty() {
            return;
        }
        let cols: i32 =
            if text.is_ascii() { text.len() as i32 } else { text.chars().map(|c| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) as i32).sum() };
        let up = (size * 1.3) as i32 + 2;
        let b = Rect::new(x - cw / 2, base - up, cols * cw + cw * 2, up + (size * 0.5) as i32 + 3);
        if !b.intersects(self.clip()) {
            return;
        }
        let from = self.text.len() as u32;
        self.text.push_str(text);
        let h = Hash::new(5)
            .bytes(text.as_bytes())
            .add((x as u32 as u64) << 32 | base as u32 as u64)
            .add(u64::from(c) << 2 | u64::from(bold) << 1 | u64::from(italic))
            .add(u64::from(size.to_bits()) << 32 | cw as u64)
            .0;
        let s = (from, from + text.len() as u32);
        self.push(Cmd::Mono { x, base, cw, s, c, bold, italic, size }, b, h);
    }

    pub fn icon(&mut self, x: i32, y: i32, size: i32, i: Icon, c: Color) {
        let r = Rect::new(x, y, size, size);
        let h = Hash::new(6).rect(r).add(u64::from(i.0) << 32 | u64::from(c)).0;
        self.push(Cmd::Icon { x, y, size, i, c }, r, h);
    }

    pub fn file_icon(&mut self, x: i32, y: i32, size: i32, i: Icon, dark: bool, fade: u32) {
        let r = Rect::new(x, y, size, size);
        let h = Hash::new(7).rect(r).add(u64::from(i.0) << 32 | u64::from(dark) << 16 | u64::from(fade)).0;
        self.push(Cmd::FileIcon { x, y, size, i, dark, fade }, r, h);
    }

    pub fn picture(&mut self, x: i32, y: i32, p: &Rc<Picture>) {
        let r = Rect::new(x, y, p.w, p.h);
        let h = Hash::new(8).rect(r).add(p.id).0;
        self.push(Cmd::Picture { x, y, p: p.clone() }, r, h);
    }

    /// Traços e blocos do terminal, desenhados à mão para encostarem um no outro.
    pub fn box_char(&mut self, r: Rect, ch: char, c: Color) {
        let h = Hash::new(9).rect(r).add(u64::from(ch as u32) << 32 | u64::from(c)).0;
        self.push(Cmd::Box { r, ch, c }, r, h);
    }

    /// Linha do histórico do git: reta, ou curva quando muda de coluna.
    pub fn lane(&mut self, from: (i32, i32), to: (i32, i32), w: f32, c: Color) {
        let (x0, x1) = (from.0.min(to.0), from.0.max(to.0));
        let (y0, y1) = (from.1.min(to.1), from.1.max(to.1));
        let b = Rect::new(x0 - 3, y0, x1 - x0 + 6, y1 - y0);
        let h = Hash::new(10)
            .add((from.0 as u32 as u64) << 32 | from.1 as u32 as u64)
            .add((to.0 as u32 as u64) << 32 | to.1 as u32 as u64)
            .add(u64::from(c) << 8 | w as u64)
            .0;
        self.push(Cmd::Lane { from, to, w, c }, b, h);
    }

    pub fn disc(&mut self, cx: f32, cy: f32, rad: f32, c: Color) {
        let b = Rect::new((cx - rad) as i32 - 1, (cy - rad) as i32 - 1, (rad * 2.0) as i32 + 3, (rad * 2.0) as i32 + 3);
        let h = Hash::new(11).add(u64::from(cx.to_bits()) << 32 | u64::from(cy.to_bits())).add(u64::from(rad.to_bits()) << 32 | u64::from(c)).0;
        self.push(Cmd::Disc { cx, cy, rad, c }, b, h);
    }

    // ---- fim do quadro ----

    /// Pinta o que mudou e devolve os pedaços que precisam ir para a tela.
    pub fn end(&mut self) -> Vec<Rect> {
        let mut dirty: Vec<Rect> = Vec::new();
        for r in 0..self.rows {
            let mut c = 0;
            while c < self.cols {
                let changed = |c: i32| {
                    let i = (r * self.cols + c) as usize;
                    self.force || self.cells[i] != self.prev[i]
                };
                if !changed(c) {
                    c += 1;
                    continue;
                }
                let start = c;
                while c < self.cols && changed(c) {
                    c += 1;
                }
                let rc = Rect::new(start * CELL_W, r * CELL_H, (c - start) * CELL_W, CELL_H);
                match dirty.iter_mut().rev().take(self.cols as usize).find(|d| d.x == rc.x && d.w == rc.w && d.bottom() == rc.y) {
                    Some(d) => d.h += CELL_H,
                    None => dirty.push(rc),
                }
            }
        }
        std::mem::swap(&mut self.cells, &mut self.prev);
        self.force = false;
        let all = Rect::new(0, 0, self.w, self.h);
        for d in &mut dirty {
            *d = d.intersect(all);
        }
        dirty.retain(|d| !d.is_empty());
        for d in &dirty {
            self.paint(*d);
        }
        dirty
    }

    fn paint(&mut self, area: Rect) {
        let stride = self.w as usize;
        let list = std::mem::take(&mut self.list);
        let text = std::mem::take(&mut self.text);
        for e in &list {
            let clip = e.area.intersect(area);
            if clip.is_empty() {
                continue;
            }
            match &e.cmd {
                Cmd::Rect(c) => fill(self.canvas.pixels(), stride, clip, *c),
                Cmd::Round { r, rad, fill, border, bw } => {
                    round(self.canvas.pixels(), stride, clip, *r, *rad, *fill, *border, *bw);
                }
                Cmd::Shadow { r, rad, blur, strength } => {
                    shadow(self.canvas.pixels(), stride, clip, *r, *rad, *blur, *strength);
                }
                Cmd::Text { x, base, s, c } => {
                    let lut = self.fonts.lut(*c);
                    let q = crate::font::quant(s.size);
                    for g in &s.glyphs {
                        let gx = x + g.x;
                        let ix = gx.floor();
                        let b = self.fonts.bitmap(g.face, g.gid, q, gx - ix, false);
                        let gy = base + g.y.round() as i32;
                        glyph(self.canvas.pixels(), stride, clip, &self.fonts.arena, b, ix as i32, gy, *c, &lut.0);
                    }
                }
                Cmd::Mono { x, base, cw, s, c, bold, italic, size } => {
                    let lut = self.fonts.lut(*c);
                    let mut px = *x;
                    let mut it = text[s.0 as usize..s.1 as usize].chars().peekable();
                    while let Some(mut ch) = it.next() {
                        let mut color = false;
                        while let Some(n) = it.next_if(|n| *n == '\u{fe0f}' || ('\u{300}'..='\u{36f}').contains(n)) {
                            if n == '\u{fe0f}' {
                                color = true;
                            } else {
                                ch = crate::sys::join_accent(ch, n).unwrap_or(ch);
                            }
                        }
                        let w = if ch.is_ascii() { 1 } else { unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0) as i32 };
                        if px >= clip.right() + cw {
                            break;
                        }
                        if ch != ' ' && w > 0 && px + (w + 1) * cw >= clip.x {
                            let g = self.fonts.mono_glyph(ch, *bold, *size, *cw, color);
                            let b = self.fonts.bitmap(g.face, g.gid, g.size_q, 0.0, *italic);
                            let gx = px + i32::from(g.dx);
                            glyph(self.canvas.pixels(), stride, clip, &self.fonts.arena, b, gx, *base, *c, &lut.0);
                        }
                        px += w * cw;
                    }
                }
                Cmd::Icon { x, y, size, i, c } => {
                    let m = self.icons.mask(*i, *size as u32);
                    let a = alpha_of(*c);
                    let px = self.canvas.pixels();
                    for yy in clip.y..clip.bottom() {
                        for xx in clip.x..clip.right() {
                            let cov = u32::from(m.a[((yy - y) * size + xx - x) as usize]);
                            if cov > 0 {
                                let d = &mut px[yy as usize * stride + xx as usize];
                                *d = mix(*d, *c, cov * a / 255);
                            }
                        }
                    }
                    debug_assert_eq!(m.size, *size as u32);
                }
                Cmd::FileIcon { x, y, size, i, dark, fade } => {
                    let m = self.icons.tinted(*i, *size as u32, *dark);
                    premul(self.canvas.pixels(), stride, clip, (*x, *y), m.size as i32, &m.px, *fade);
                }
                Cmd::Picture { x, y, p } => {
                    premul(self.canvas.pixels(), stride, clip, (*x, *y), p.w, &p.px, 255);
                }
                Cmd::Box { r, ch, c } => box_draw(self.canvas.pixels(), stride, clip, *r, *ch, *c),
                Cmd::Lane { from, to, w, c } => lane(self.canvas.pixels(), stride, clip, *from, *to, *w, *c),
                Cmd::Disc { cx, cy, rad, c } => {
                    let px = self.canvas.pixels();
                    for yy in clip.y..clip.bottom() {
                        for xx in clip.x..clip.right() {
                            let d = (xx as f32 + 0.5 - cx).hypot(yy as f32 + 0.5 - cy);
                            let cov = (rad - d + 0.5).clamp(0.0, 1.0);
                            if cov > 0.0 {
                                let p = &mut px[yy as usize * stride + xx as usize];
                                *p = mix(*p, *c, (cov * alpha_of(*c) as f32) as u32);
                            }
                        }
                    }
                }
            }
        }
        self.list = list;
        self.text = text;
    }

    /// Copia um pedaço pronto para a janela.
    pub fn blit(&self, to: HDC, r: Rect) {
        unsafe {
            let _ = BitBlt(to, r.x, r.y, r.w, r.h, Some(self.canvas.dc), r.x, r.y, SRCCOPY);
        }
    }

    /// A imagem pronta, para a janela repintar sozinha quando o Windows pedir.
    pub fn canvas(&self) -> HDC {
        self.canvas.dc
    }

    /// Cópia dos pixels, para foto de teste.
    pub fn snapshot(&mut self) -> (i32, i32, Vec<u32>) {
        unsafe {
            let _ = GdiFlush();
        }
        (self.w, self.h, self.canvas.pixels().to_vec())
    }
}

fn fill(px: &mut [u32], stride: usize, r: Rect, c: Color) {
    let a = alpha_of(c);
    for y in r.y..r.bottom() {
        let row = &mut px[y as usize * stride + r.x as usize..][..r.w as usize];
        if a == 255 {
            row.fill(c);
        } else {
            for p in row {
                *p = mix(*p, c, a);
            }
        }
    }
}

/// Quanto do pixel (x, y) está dentro do retângulo de cantos redondos.
#[inline]
fn round_cov(r: Rect, rad: f32, x: i32, y: i32) -> f32 {
    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
    let dx = (r.x as f32 + rad - fx).max(fx - (r.right() as f32 - rad)).max(0.0);
    let dy = (r.y as f32 + rad - fy).max(fy - (r.bottom() as f32 - rad)).max(0.0);
    if dx > 0.0 && dy > 0.0 { (rad - dx.hypot(dy) + 0.5).clamp(0.0, 1.0) } else { 1.0 }
}

#[allow(clippy::too_many_arguments)]
fn round(px: &mut [u32], stride: usize, clip: Rect, r: Rect, rad: i32, c: Color, border: Color, bw: i32) {
    let rad = rad.min(r.w / 2).min(r.h / 2).max(0);
    let inner = r.inset(bw, bw);
    let (ro, ri) = (rad as f32, (rad - bw).max(0) as f32);
    let fa = alpha_of(c) as f32;
    let ba = alpha_of(border) as f32;
    for y in clip.y..clip.bottom() {
        let row = &mut px[y as usize * stride..][..stride];
        let edge_row = y < r.y + rad.max(bw) || y >= r.bottom() - rad.max(bw);
        let mut x = clip.x;
        while x < clip.right() {
            let near = edge_row || x < r.x + rad.max(bw) || x >= r.right() - rad.max(bw);
            if !near {
                // Miolo: sem conta de canto, preenche a corrida inteira.
                let end = (r.right() - rad.max(bw)).min(clip.right());
                if fa > 0.0 {
                    let a = fa as u32;
                    for p in &mut row[x as usize..end as usize] {
                        *p = mix(*p, c, a);
                    }
                }
                x = end;
                continue;
            }
            let out = round_cov(r, ro, x, y);
            if out > 0.0 {
                let ins = if bw == 0 {
                    out
                } else if inner.contains(x, y) {
                    round_cov(inner, ri, x, y).min(out)
                } else {
                    0.0
                };
                let p = &mut row[x as usize];
                if ins > 0.0 && fa > 0.0 {
                    *p = mix(*p, c, (ins * fa) as u32);
                }
                if out > ins && ba > 0.0 {
                    *p = mix(*p, border, ((out - ins) * ba) as u32);
                }
            }
            x += 1;
        }
    }
}

fn shadow(px: &mut [u32], stride: usize, clip: Rect, r: Rect, rad: i32, blur: i32, strength: u32) {
    let rad = rad as f32;
    for y in clip.y..clip.bottom() {
        for x in clip.x..clip.right() {
            if r.contains(x, y) && x >= r.x + 8 && x < r.right() - 8 && y >= r.y + 8 && y < r.bottom() - 8 {
                continue;
            }
            // Sombra um pouco para baixo, como a luz de cima.
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5 - blur as f32 * 0.18);
            let dx = (r.x as f32 + rad - fx).max(fx - (r.right() as f32 - rad)).max(0.0);
            let dy = (r.y as f32 + rad - fy).max(fy - (r.bottom() as f32 - rad)).max(0.0);
            let d = (dx.hypot(dy) - rad).max(0.0) / blur as f32;
            if d < 1.0 {
                let k = 1.0 - d;
                let p = &mut px[y as usize * stride + x as usize];
                *p = mix(*p, 0xff00_0000, (k * k * strength as f32) as u32);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn glyph(px: &mut [u32], stride: usize, clip: Rect, arena: &[u8], b: Bitmap, x: i32, y: i32, c: Color, lut: &[[u8; 256]; 3]) {
    if b.kind == Kind::Empty {
        return;
    }
    let (gx, gy) = (x + i32::from(b.l), y + i32::from(b.t));
    let r = Rect::new(gx, gy, i32::from(b.w), i32::from(b.h)).intersect(clip);
    if r.is_empty() {
        return;
    }
    let bpp = if b.kind == Kind::Lcd { 3 } else { 4 };
    let bw = b.w as usize * bpp;
    for yy in r.y..r.bottom() {
        let src = &arena[b.off as usize + (yy - gy) as usize * bw + (r.x - gx) as usize * bpp..][..r.w as usize * bpp];
        let dst = &mut px[yy as usize * stride + r.x as usize..][..r.w as usize];
        if b.kind == Kind::Lcd {
            for (d, s) in dst.iter_mut().zip(src.as_chunks::<3>().0) {
                if s[0] | s[1] | s[2] != 0 {
                    *d = blend_lcd(*d, c, u32::from(lut[0][s[0] as usize]), u32::from(lut[1][s[1] as usize]), u32::from(lut[2][s[2] as usize]));
                }
            }
        } else {
            for (d, s) in dst.iter_mut().zip(src.as_chunks::<4>().0) {
                *d = over_premul(*d, u32::from_le_bytes(*s), 255);
            }
        }
    }
}

#[inline]
fn over_premul(d: u32, s: u32, fade: u32) -> u32 {
    let a = (s >> 24) * fade / 255;
    if a == 0 {
        return d;
    }
    let f = |sh: u32| {
        let v = ((s >> sh) & 0xff) * fade / 255 + ((d >> sh) & 0xff) * (255 - a) / 255;
        v.min(255) << sh
    };
    0xff00_0000 | f(16) | f(8) | f(0)
}

fn premul(px: &mut [u32], stride: usize, clip: Rect, at: (i32, i32), w: i32, src: &[u32], fade: u32) {
    for y in clip.y..clip.bottom() {
        let s = &src[((y - at.1) * w + clip.x - at.0) as usize..][..clip.w as usize];
        let d = &mut px[y as usize * stride + clip.x as usize..][..clip.w as usize];
        for (d, s) in d.iter_mut().zip(s) {
            *d = over_premul(*d, *s, fade);
        }
    }
}

fn lane(px: &mut [u32], stride: usize, clip: Rect, from: (i32, i32), to: (i32, i32), w: f32, c: Color) {
    let h = (to.1 - from.1).max(1) as f32;
    for y in clip.y..clip.bottom() {
        let t = ((y as f32 + 0.5 - from.1 as f32) / h).clamp(0.0, 1.0);
        // Suaviza a passagem de uma coluna para a outra.
        let e = t * t * (3.0 - 2.0 * t);
        let slope = 6.0 * t * (1.0 - t) * (to.0 - from.0) as f32 / h;
        let cx = from.0 as f32 + (to.0 - from.0) as f32 * e + 0.5;
        let half = w / 2.0 * (1.0 + slope * slope).sqrt();
        for x in clip.x..clip.right() {
            let cov = (half - (x as f32 + 0.5 - cx).abs() + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                let p = &mut px[y as usize * stride + x as usize];
                *p = mix(*p, c, (cov * alpha_of(c) as f32) as u32);
            }
        }
    }
}

/// O caractere é desenhado à mão pelo terminal?
pub const fn is_box_char(c: char) -> bool {
    let u = c as u32;
    (u >= 0x2500 && u <= 0x259f && box_known(u)) || u == 0x25a0
}

const fn box_known(u: u32) -> bool {
    u >= 0x2580 || lines_of(u) != 0 || matches!(u, 0x2504..=0x250b | 0x254c..=0x254f | 0x2571..=0x2573)
}

/// Para cada traço: espessura em cada direção (cima, direita, baixo, esquerda), 4 bits cada.
/// 1 fino, 2 grosso, 3 duplo.
const fn lines_of(u: u32) -> u16 {
    match u {
        0x2500 => 0x0101,
        0x2501 => 0x0202,
        0x2502 => 0x1010,
        0x2503 => 0x2020,
        0x250c | 0x256d => 0x0110,
        0x250f => 0x0220,
        0x2510 | 0x256e => 0x0011,
        0x2513 => 0x0022,
        0x2514 | 0x2570 => 0x1100,
        0x2517 => 0x2200,
        0x2518 | 0x256f => 0x1001,
        0x251b => 0x2002,
        0x251c => 0x1110,
        0x2523 => 0x2220,
        0x2524 => 0x1011,
        0x252b => 0x2022,
        0x252c => 0x0111,
        0x2533 => 0x0222,
        0x2534 => 0x1101,
        0x253b => 0x2202,
        0x253c => 0x1111,
        0x254b => 0x2222,
        0x2550 => 0x0303,
        0x2551 => 0x3030,
        0x2552 => 0x0310,
        0x2553 => 0x0130,
        0x2554 => 0x0330,
        0x2555 => 0x0013,
        0x2556 => 0x0031,
        0x2557 => 0x0033,
        0x2558 => 0x1300,
        0x2559 => 0x3100,
        0x255a => 0x3300,
        0x255b => 0x1003,
        0x255c => 0x3001,
        0x255d => 0x3003,
        0x255e => 0x1310,
        0x255f => 0x3130,
        0x2560 => 0x3330,
        0x2561 => 0x1013,
        0x2562 => 0x3031,
        0x2563 => 0x3033,
        0x2564 => 0x0313,
        0x2565 => 0x0131,
        0x2566 => 0x0333,
        0x2567 => 0x1303,
        0x2568 => 0x3101,
        0x2569 => 0x3303,
        0x256a => 0x1313,
        0x256b => 0x3131,
        0x256c => 0x3333,
        0x2574 => 0x0001,
        0x2575 => 0x1000,
        0x2576 => 0x0100,
        0x2577 => 0x0010,
        0x2578 => 0x0002,
        0x2579 => 0x2000,
        0x257a => 0x0200,
        0x257b => 0x0020,
        _ => 0,
    }
}

fn box_draw(px: &mut [u32], stride: usize, clip: Rect, r: Rect, ch: char, c: Color) {
    let u = ch as u32;
    let mut bar = |b: Rect, c: Color| {
        let b = b.intersect(clip);
        if !b.is_empty() {
            fill(px, stride, b, c);
        }
    };
    let part = |n: i32, d: i32, total: i32| (total * n + d / 2) / d;
    match u {
        0x2580 => bar(Rect::new(r.x, r.y, r.w, part(1, 2, r.h)), c),
        0x2581..=0x2588 => {
            let h = part((u - 0x2580) as i32, 8, r.h);
            bar(Rect::new(r.x, r.bottom() - h, r.w, h), c);
        }
        0x2589..=0x258f => bar(Rect::new(r.x, r.y, part(8 - (u - 0x2588) as i32, 8, r.w), r.h), c),
        0x2590 => {
            let w = part(1, 2, r.w);
            bar(Rect::new(r.x + w, r.y, r.w - w, r.h), c);
        }
        0x2591..=0x2593 => bar(r, with_alpha(c, alpha_of(c) * (u - 0x2590) / 4)),
        0x2594 => bar(Rect::new(r.x, r.y, r.w, part(1, 8, r.h)), c),
        0x2595 => {
            let w = part(1, 8, r.w).max(1);
            bar(Rect::new(r.right() - w, r.y, w, r.h), c);
        }
        0x2596..=0x259f => {
            // Quadrantes: 1 cima-esquerda, 2 cima-direita, 4 baixo-esquerda, 8 baixo-direita.
            const Q: [u8; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];
            let q = Q[(u - 0x2596) as usize];
            let (hw, hh) = (part(1, 2, r.w), part(1, 2, r.h));
            if q & 1 != 0 {
                bar(Rect::new(r.x, r.y, hw, hh), c);
            }
            if q & 2 != 0 {
                bar(Rect::new(r.x + hw, r.y, r.w - hw, hh), c);
            }
            if q & 4 != 0 {
                bar(Rect::new(r.x, r.y + hh, hw, r.h - hh), c);
            }
            if q & 8 != 0 {
                bar(Rect::new(r.x + hw, r.y + hh, r.w - hw, r.h - hh), c);
            }
        }
        0x25a0 => {
            let s = (r.w - 1).min(r.h * 6 / 10);
            bar(r.centered(s, s), c);
        }
        0x2571..=0x2573 => {
            // Diagonais, ponto a ponto.
            for y in clip.y..clip.bottom() {
                for x in clip.x..clip.right() {
                    let fx = (x - r.x) as f32 + 0.5;
                    let fy = (y - r.y) as f32 + 0.5;
                    let k = r.w as f32 / r.h as f32;
                    let mut cov = 0.0f32;
                    let n = (1.0 + k * k).sqrt();
                    if u != 0x2572 {
                        cov = cov.max(1.0 - ((r.w as f32 - fy * k) - fx).abs() / n);
                    }
                    if u != 0x2571 {
                        cov = cov.max(1.0 - (fy * k - fx).abs() / n);
                    }
                    if cov > 0.0 {
                        let p = &mut px[y as usize * stride + x as usize];
                        *p = mix(*p, c, (cov * alpha_of(c) as f32) as u32);
                    }
                }
            }
        }
        _ => {
            let thin = (r.w / 8).max(1);
            let (cx, cy) = (r.x + (r.w - thin) / 2, r.y + (r.h - thin) / 2);
            if let 0x2504..=0x250b | 0x254c..=0x254f = u {
                // Tracejados.
                let (n, vert, heavy) = match u {
                    0x2504 => (3, false, false),
                    0x2505 => (3, false, true),
                    0x2506 => (3, true, false),
                    0x2507 => (3, true, true),
                    0x2508 => (4, false, false),
                    0x2509 => (4, false, true),
                    0x250a => (4, true, false),
                    0x250b => (4, true, true),
                    0x254c => (2, false, false),
                    0x254d => (2, false, true),
                    0x254e => (2, true, false),
                    _ => (2, true, true),
                };
                let w = if heavy { thin * 2 } else { thin };
                for i in 0..n {
                    if vert {
                        let (a, b) = (part(i, n, r.h), part(i + 1, n, r.h));
                        bar(Rect::new(cx, r.y + a, w, ((b - a) * 2 / 3).max(1)), c);
                    } else {
                        let (a, b) = (part(i, n, r.w), part(i + 1, n, r.w));
                        bar(Rect::new(r.x + a, cy, ((b - a) * 2 / 3).max(1), w), c);
                    }
                }
                return;
            }
            let l = lines_of(u);
            let (up, right, down, left) = (l >> 12 & 15, l >> 8 & 15, l >> 4 & 15, l & 15);
            if matches!(u, 0x256d..=0x2570) {
                // Cantos arredondados.
                let rad = (r.w / 2).min(r.h / 2) as f32;
                let (mx, my) = (cx as f32 + thin as f32 / 2.0, cy as f32 + thin as f32 / 2.0);
                let sx = if right > 0 { 1.0 } else { -1.0 };
                let sy = if down > 0 { 1.0 } else { -1.0 };
                let (ox, oy) = (mx + sx * rad, my + sy * rad);
                for y in clip.y..clip.bottom() {
                    for x in clip.x..clip.right() {
                        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                        let cov = if (fx - ox) * sx <= 0.0 && (fy - oy) * sy <= 0.0 {
                            thin as f32 / 2.0 + 0.5 - ((fx - ox).hypot(fy - oy) - rad).abs()
                        } else if (fx - ox) * sx > 0.0 && y >= cy && y < cy + thin || (fy - oy) * sy > 0.0 && x >= cx && x < cx + thin {
                            1.0
                        } else {
                            0.0
                        };
                        if cov > 0.0 {
                            let p = &mut px[y as usize * stride + x as usize];
                            *p = mix(*p, c, (cov.min(1.0) * alpha_of(c) as f32) as u32);
                        }
                    }
                }
                return;
            }
            let gap = thin.max(1);
            let mut arm = |weight: u16, vert: bool, a: i32, b: i32| {
                let (w, off): (i32, &[i32]) = match weight {
                    0 => return,
                    2 => (thin * 2, &[0]),
                    3 => (thin, &[-1, 1]),
                    _ => (thin, &[0]),
                };
                for o in off {
                    let o = o * gap;
                    if vert {
                        bar(Rect::new(cx + o - (w - thin) / 2, a, w, b - a), c);
                    } else {
                        bar(Rect::new(a, cy + o - (w - thin) / 2, b - a, w), c);
                    }
                }
            };
            // Nos traços duplos os braços avançam até a linha de fora, para fechar o canto.
            let ext = if up == 3 || down == 3 || left == 3 || right == 3 { gap } else { 0 };
            arm(up, true, r.y, cy + thin + ext);
            arm(down, true, cy - ext, r.bottom());
            arm(left, false, r.x, cx + thin + ext);
            arm(right, false, cx - ext, r.right());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_repinta_o_que_mudou() {
        let mut g = Gfx::new(960, 640).expect("gfx");
        let quadro = |g: &mut Gfx, x: i32| {
            g.begin();
            g.rect(Rect::new(0, 0, 960, 640), 0xff20_2020);
            g.rect(Rect::new(x, 10, 5, 5), 0xffff_0000);
            g.end()
        };
        assert!(!quadro(&mut g, 10).is_empty(), "o primeiro quadro pinta tudo");
        assert!(quadro(&mut g, 10).is_empty(), "quadro igual não pinta nada");
        let d = quadro(&mut g, 20);
        assert_eq!(d.len(), 1);
        assert!(d[0].w <= CELL_W && d[0].h <= CELL_H, "só a célula que mudou: {d:?}");
        let (_, _, px) = g.snapshot();
        assert_eq!(px[12 * 960 + 22], 0xffff_0000);
        assert_eq!(px[12 * 960 + 12], 0xff20_2020, "o rastro antigo some");
    }

    #[test]
    fn recorte_segura_o_desenho() {
        let mut g = Gfx::new(200, 100).expect("gfx");
        g.begin();
        g.rect(Rect::new(0, 0, 200, 100), 0xff00_0000);
        g.push_clip(Rect::new(10, 10, 20, 20));
        g.rect(Rect::new(0, 0, 200, 100), 0xffff_ffff);
        g.pop_clip();
        g.end();
        let (w, _, px) = g.snapshot();
        assert_eq!(px[(15 * w + 15) as usize], 0xffff_ffff);
        assert_eq!(px[(15 * w + 35) as usize], 0xff00_0000);
    }
}
