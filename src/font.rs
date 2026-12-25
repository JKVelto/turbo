//! Letras. O DirectWrite resolve a forma do texto (espaço entre letras, fonte reserva, emoji)
//! e devolve o desenho de cada letra com ClearType. Aqui ficam só os caches e a mistura de cor.

use crate::geom::{Color, mix};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{BOOL, IUnknown, Interface, PCWSTR, Ref, Result, implement, w};

static UI_REGULAR: &[u8] = include_bytes!("../assets/fontes/IBMPlexSans-Regular.ttf");
static UI_SEMIBOLD: &[u8] = include_bytes!("../assets/fontes/IBMPlexSans-SemiBold.ttf");
static MONO_REGULAR: &[u8] = include_bytes!("../assets/fontes/Lilex-Regular.ttf");
static MONO_BOLD: &[u8] = include_bytes!("../assets/fontes/Lilex-Bold.ttf");

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Font {
    Ui,
    UiBold,
    Mono,
    MonoBold,
}

/// Uma letra já posicionada dentro de um texto.
#[derive(Clone, Copy)]
pub struct Placed {
    pub face: u16,
    pub gid: u16,
    pub x: f32,
    pub y: f32,
}

/// Um texto pronto para desenhar.
pub struct Shaped {
    pub id: u64,
    pub width: f32,
    pub glyphs: Vec<Placed>,
    /// Posição horizontal de cada caractere: (byte no texto, x).
    pub stops: Vec<(u32, f32)>,
    pub size: f32,
}

impl Shaped {
    pub fn x_at(&self, byte: usize) -> f32 {
        for &(b, x) in &self.stops {
            if b as usize >= byte {
                return x;
            }
        }
        self.width
    }
    pub fn byte_at(&self, x: f32) -> usize {
        for (i, &(b, sx)) in self.stops.iter().enumerate() {
            let next = self.stops.get(i + 1).map_or(self.width, |n| n.1);
            if x < (sx + next) / 2.0 {
                return b as usize;
            }
        }
        usize::MAX
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: u16,
    gid: u16,
    size_q: u16,
    sub: u8,
    italic: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Empty,
    /// Três coberturas por pixel (vermelho, verde, azul).
    Lcd,
    /// Emoji: BGRA pré-multiplicado.
    Color,
}

#[derive(Clone, Copy, Debug)]
pub struct Bitmap {
    pub off: u32,
    pub w: u16,
    pub h: u16,
    pub l: i16,
    pub t: i16,
    pub kind: Kind,
}

#[derive(Clone, Copy)]
pub struct MonoGlyph {
    pub face: u16,
    pub gid: u16,
    pub size_q: u16,
    pub dx: i16,
}

struct MonoTable {
    size_q: u16,
    bold: bool,
    ascii: [Option<MonoGlyph>; 128],
    other: HashMap<(char, bool), MonoGlyph>,
}

/// Símbolos comuns que o Unicode manda desenhar coloridos mesmo sem pedir. Os outros são letra, na cor do texto.
fn born_color(c: char) -> bool {
    matches!(c as u32,
        0x231a..=0x231b | 0x23e9..=0x23ec | 0x23f0 | 0x23f3 | 0x25fd..=0x25fe | 0x2614..=0x2615 | 0x2648..=0x2653
        | 0x267f | 0x2693 | 0x26a1 | 0x26aa..=0x26ab | 0x26bd..=0x26be | 0x26c4..=0x26c5 | 0x26ce | 0x26d4 | 0x26ea
        | 0x26f2..=0x26f3 | 0x26f5 | 0x26fa | 0x26fd | 0x2705 | 0x270a..=0x270b | 0x2728 | 0x274c | 0x274e
        | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27b0 | 0x27bf | 0x2b1b..=0x2b1c | 0x2b50 | 0x2b55 | 0x1f000..)
}

/// Correção de cobertura para uma cor de letra: a mesma conta que o Windows faz.
pub struct Lut(pub [[u8; 256]; 3]);

struct CachedShape {
    shape: Rc<Shaped>,
    used: u32,
}

pub struct Fonts {
    dw: IDWriteFactory5,
    _loader: IDWriteInMemoryFontFileLoader,
    coll: IDWriteFontCollection1,
    faces: Vec<IDWriteFontFace>,
    face_color: Vec<bool>,
    face_ids: HashMap<usize, u16>,
    mono_faces: [u16; 2],
    /// Fontes do Windows com os símbolos: em uma cor só e coloridos.
    symbols: [Option<Option<u16>>; 2],
    formats: HashMap<(Font, u16), IDWriteTextFormat>,
    shapes: HashMap<(Font, u16, Box<str>), CachedShape>,
    frame: u32,
    next_id: u64,
    glyphs: HashMap<GlyphKey, Bitmap>,
    pub arena: Vec<u8>,
    mono: Vec<MonoTable>,
    luts: HashMap<Color, Rc<Lut>>,
    gamma: [f32; 4],
    contrast: f32,
}

const SUB: f32 = 4.0;

pub fn quant(size: f32) -> u16 {
    (size * 8.0).round().clamp(8.0, 8000.0) as u16
}
pub fn unquant(q: u16) -> f32 {
    f32::from(q) / 8.0
}

impl Fonts {
    pub fn new() -> Result<Self> {
        unsafe {
            let dw: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?;
            let loader = dw.CreateInMemoryFontFileLoader()?;
            dw.RegisterFontFileLoader(&loader)?;
            let builder: IDWriteFontSetBuilder1 = dw.CreateFontSetBuilder()?;
            for data in [UI_REGULAR, UI_SEMIBOLD, MONO_REGULAR, MONO_BOLD] {
                let f = loader.CreateInMemoryFontFileReference(&dw, data.as_ptr().cast(), data.len() as u32, None::<&IUnknown>)?;
                builder.AddFontFile(&f)?;
            }
            let set = builder.CreateFontSet()?;
            let coll = dw.CreateFontCollectionFromFontSet(&set)?;
            let params: IDWriteRenderingParams = dw.CreateRenderingParams()?;
            let gamma = gamma_ratios(params.GetGamma());
            let contrast = params.GetEnhancedContrast();
            let mut me = Self {
                dw,
                _loader: loader,
                coll,
                faces: Vec::new(),
                face_color: Vec::new(),
                face_ids: HashMap::new(),
                mono_faces: [0, 0],
                symbols: [None; 2],
                formats: HashMap::new(),
                shapes: HashMap::new(),
                frame: 0,
                next_id: 1,
                glyphs: HashMap::new(),
                arena: Vec::new(),
                mono: Vec::new(),
                luts: HashMap::new(),
                gamma,
                contrast,
            };
            me.mono_faces = [me.open_face(w!("Lilex"), DWRITE_FONT_WEIGHT_NORMAL)?, me.open_face(w!("Lilex"), DWRITE_FONT_WEIGHT_BOLD)?];
            Ok(me)
        }
    }

    unsafe fn open_face(&mut self, family: PCWSTR, weight: DWRITE_FONT_WEIGHT) -> Result<u16> {
        unsafe {
            let mut idx = 0;
            let mut exists = BOOL(0);
            self.coll.FindFamilyName(family, &mut idx, &mut exists)?;
            let fam: IDWriteFontFamily = self.coll.cast::<IDWriteFontCollection>()?.GetFontFamily(idx)?;
            let font = fam.GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?;
            let face = font.CreateFontFace()?;
            Ok(self.face_id(&face))
        }
    }

    fn face_id(&mut self, face: &IDWriteFontFace) -> u16 {
        let ptr = face.as_raw() as usize;
        if let Some(&id) = self.face_ids.get(&ptr) {
            return id;
        }
        // O Windows pode devolver outro objeto para a mesma fonte: compara antes de guardar mais um.
        if let Ok(f5) = face.cast::<IDWriteFontFace5>() {
            for (i, old) in self.faces.iter().enumerate() {
                if unsafe { f5.Equals(old) }.as_bool() {
                    return i as u16;
                }
            }
        }
        let id = self.faces.len() as u16;
        let color = face.cast::<IDWriteFontFace2>().is_ok_and(|f| unsafe { f.IsColorFont() }.as_bool());
        self.faces.push(face.clone());
        self.face_color.push(color);
        self.face_ids.insert(ptr, id);
        id
    }

    fn format(&mut self, font: Font, q: u16) -> Result<IDWriteTextFormat> {
        if let Some(f) = self.formats.get(&(font, q)) {
            return Ok(f.clone());
        }
        let (family, weight) = match font {
            Font::Ui => (w!("IBM Plex Sans"), DWRITE_FONT_WEIGHT_NORMAL),
            Font::UiBold => (w!("IBM Plex Sans"), DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Font::Mono => (w!("Lilex"), DWRITE_FONT_WEIGHT_NORMAL),
            Font::MonoBold => (w!("Lilex"), DWRITE_FONT_WEIGHT_BOLD),
        };
        unsafe {
            let coll: IDWriteFontCollection = self.coll.cast()?;
            let f = self.dw.CreateTextFormat(family, &coll, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, unquant(q), w!("pt-br"))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            self.formats.insert((font, q), f.clone());
            Ok(f)
        }
    }

    /// Chamar uma vez por quadro: esquece textos que não aparecem há um bom tempo.
    pub fn tick(&mut self) {
        self.frame += 1;
        if self.shapes.len() > 6000 {
            let limit = self.frame.saturating_sub(30);
            self.shapes.retain(|_, s| s.used >= limit);
        }
        if self.arena.len() > 12 << 20 {
            self.glyphs.clear();
            self.arena.clear();
        }
        if self.luts.len() > 256 {
            self.luts.clear();
        }
    }

    pub fn shape(&mut self, font: Font, size: f32, text: &str) -> Rc<Shaped> {
        let q = quant(size);
        // Texto gigante numa linha só não cabe na tela mesmo.
        let mut text = text;
        if text.len() > 1200 {
            let mut end = 1200;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text = &text[..end];
        }
        let frame = self.frame;
        let key = (font, q, Box::<str>::from(text));
        if let Some(c) = self.shapes.get_mut(&key) {
            c.used = frame;
            return c.shape.clone();
        }
        let shape = Rc::new(self.shape_now(font, q, text));
        self.shapes.insert(key, CachedShape { shape: shape.clone(), used: frame });
        shape
    }

    fn shape_now(&mut self, font: Font, q: u16, text: &str) -> Shaped {
        let id = self.next_id;
        self.next_id += 1;
        let mut out = Shaped { id, width: 0.0, glyphs: Vec::new(), stops: Vec::new(), size: unquant(q) };
        if text.is_empty() {
            return out;
        }
        let mut wide: Vec<u16> = Vec::with_capacity(text.len());
        let mut byte_of: Vec<u32> = Vec::with_capacity(text.len());
        for (b, ch) in text.char_indices() {
            let ch = match ch {
                // Inverte a ordem das letras: "foto[sinal]gpj.exe" apareceria como "fotoexe.jpg".
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => char::REPLACEMENT_CHARACTER,
                c if c.is_control() => ' ',
                c => c,
            };
            let mut buf = [0u16; 2];
            for u in ch.encode_utf16(&mut buf) {
                wide.push(*u);
                byte_of.push(b as u32);
            }
        }
        let Ok(format) = self.format(font, q) else { return out };
        let runs = Rc::new(RefCell::new(Vec::<RunOut>::new()));
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&wide, &format, 1.0e6, 1.0e4) else { return out };
            let renderer: IDWriteTextRenderer = Collector { runs: runs.clone() }.into();
            if layout.Draw(None, &renderer, 0.0, 0.0).is_err() {
                return out;
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            out.width = m.widthIncludingTrailingWhitespace;
        }
        let runs = std::mem::take(&mut *runs.borrow_mut());
        let mut last_stop = u32::MAX;
        for r in runs {
            let face = self.face_id(&r.face);
            // Fonte reserva pode vir com tamanho próprio; aqui ela segue o tamanho do texto.
            let mut x = r.x;
            let mut xs = Vec::with_capacity(r.gids.len() + 1);
            for (i, &gid) in r.gids.iter().enumerate() {
                let adv = r.advances[i];
                let (ox, oy) = r.offsets.get(i).copied().unwrap_or((0.0, 0.0));
                if r.rtl {
                    x -= adv;
                }
                xs.push(x);
                out.glyphs.push(Placed { face, gid, x: x + if r.rtl { -ox } else { ox }, y: -oy });
                if !r.rtl {
                    x += adv;
                }
            }
            for (i, &g) in r.clusters.iter().enumerate() {
                let b = byte_of.get(r.text_pos + i).copied().unwrap_or(0);
                if b != last_stop {
                    out.stops.push((b, xs.get(g as usize).copied().unwrap_or(x)));
                    last_stop = b;
                }
            }
        }
        out.stops.sort_by_key(|s| s.0);
        out
    }

    /// Subida, descida e largura de coluna da fonte de código, em pixels.
    pub fn mono_metrics(&self, size: f32) -> (f32, f32, f32) {
        let face = &self.faces[self.mono_faces[0] as usize];
        unsafe {
            let mut m = DWRITE_FONT_METRICS::default();
            face.GetMetrics(&mut m);
            let mut gid = 0u16;
            let _ = face.GetGlyphIndices(&u32::from('0'), 1, &mut gid);
            let mut gm = DWRITE_GLYPH_METRICS::default();
            let _ = face.GetDesignGlyphMetrics(&gid, 1, &mut gm, false);
            let k = size / f32::from(m.designUnitsPerEm);
            (f32::from(m.ascent) * k, f32::from(m.descent) * k, gm.advanceWidth as f32 * k)
        }
    }

    /// Letra da fonte de código para uma coluna (ou duas, em caractere largo).
    /// `color`: o texto pediu o desenho colorido, com o sinal que vem depois do símbolo.
    pub fn mono_glyph(&mut self, ch: char, bold: bool, size: f32, cell_px: i32, color: bool) -> MonoGlyph {
        let q = quant(size);
        let ti = match self.mono.iter().position(|t| t.size_q == q && t.bold == bold) {
            Some(i) => i,
            None => {
                self.mono.push(MonoTable { size_q: q, bold, ascii: [None; 128], other: HashMap::new() });
                self.mono.len() - 1
            }
        };
        let code = ch as u32;
        if code < 128 {
            if let Some(g) = self.mono[ti].ascii[code as usize] {
                return g;
            }
        } else if let Some(g) = self.mono[ti].other.get(&(ch, color)) {
            return *g;
        }
        let g = self.find_mono(ch, bold, size, cell_px, color);
        if code < 128 {
            self.mono[ti].ascii[code as usize] = Some(g);
        } else {
            self.mono[ti].other.insert((ch, color), g);
        }
        g
    }

    fn symbol_face(&mut self, color: bool) -> Option<u16> {
        if let Some(f) = self.symbols[usize::from(color)] {
            return f;
        }
        let face = unsafe {
            let find = || -> Result<IDWriteFontFace> {
                let mut coll = None;
                self.dw.GetSystemFontCollection(false, &mut coll, false)?;
                let coll: IDWriteFontCollection = coll.ok_or_else(windows::core::Error::empty)?.cast()?;
                let (mut idx, mut exists) = (0, BOOL(0));
                coll.FindFamilyName(if color { w!("Segoe UI Emoji") } else { w!("Segoe UI Symbol") }, &mut idx, &mut exists)?;
                coll.GetFontFamily(idx)?.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?.CreateFontFace()
            };
            find().ok()
        };
        let id = face.map(|f| self.face_id(&f));
        self.symbols[usize::from(color)] = Some(id);
        id
    }

    /// O símbolo na fonte certa, colorido ou não, e a largura dele. `None` se ela não tem.
    fn symbol(&mut self, ch: char, size: f32, color: bool) -> Option<(u16, u16, f32)> {
        let face = self.symbol_face(color)?;
        let f = &self.faces[face as usize];
        unsafe {
            let mut gid = 0u16;
            f.GetGlyphIndices(&(ch as u32), 1, &mut gid).ok()?;
            let mut m = DWRITE_FONT_METRICS::default();
            f.GetMetrics(&mut m);
            let mut gm = DWRITE_GLYPH_METRICS::default();
            f.GetDesignGlyphMetrics(&gid, 1, &mut gm, false).ok()?;
            (gid != 0).then(|| (face, gid, gm.advanceWidth as f32 * size / f32::from(m.designUnitsPerEm)))
        }
    }

    fn find_mono(&mut self, ch: char, bold: bool, size: f32, cell_px: i32, color: bool) -> MonoGlyph {
        let q = quant(size);
        let face = self.mono_faces[usize::from(bold)];
        let mut gid = 0u16;
        unsafe {
            let _ = self.faces[face as usize].GetGlyphIndices(&(ch as u32), 1, &mut gid);
        }
        if gid != 0 && !color && !born_color(ch) {
            return MonoGlyph { face, gid, size_q: q, dx: 0 };
        }
        // A fonte não tem essa letra: o Windows diz qual tem, e ela é encaixada na coluna.
        let mut buf = [0u8; 4];
        let sh = self.shape_now(if bold { Font::MonoBold } else { Font::Mono }, q, ch.encode_utf8(&mut buf));
        let Some(g) = sh.glyphs.first() else { return MonoGlyph { face, gid: 0, size_q: q, dx: 0 } };
        let (mut face, mut gid, mut w) = (g.face, g.gid, sh.width);
        let vivid = color || born_color(ch);
        if self.face_color[face as usize] != vivid {
            (face, gid, w) = self.symbol(ch, size, vivid).unwrap_or((face, gid, w));
        }
        let cells = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1).max(1) as i32;
        let room = (cells * cell_px) as f32;
        let mut size_q = q;
        if w > room * 1.05 {
            let k = (room / w).max(0.6);
            size_q = quant(size * k);
            w *= k;
        }
        MonoGlyph { face, gid, size_q, dx: ((room - w) / 2.0).round() as i16 }
    }

    /// Desenho de uma letra; `frac` é a parte quebrada da posição horizontal.
    pub fn bitmap(&mut self, face: u16, gid: u16, size_q: u16, frac: f32, italic: bool) -> Bitmap {
        let sub = ((frac * SUB) as u8).min(SUB as u8 - 1);
        let key = GlyphKey { face, gid, size_q, sub, italic };
        if let Some(b) = self.glyphs.get(&key) {
            return *b;
        }
        let b = self.rasterize(key);
        self.glyphs.insert(key, b);
        b
    }

    fn rasterize(&mut self, k: GlyphKey) -> Bitmap {
        const EMPTY: Bitmap = Bitmap { off: 0, w: 0, h: 0, l: 0, t: 0, kind: Kind::Empty };
        let Some(face) = self.faces.get(k.face as usize).cloned() else { return EMPTY };
        let gid = k.gid;
        let adv = 0.0f32;
        let off = DWRITE_GLYPH_OFFSET::default();
        let mut run = DWRITE_GLYPH_RUN {
            fontFace: std::mem::ManuallyDrop::new(Some(face)),
            fontEmSize: unquant(k.size_q),
            glyphCount: 1,
            glyphIndices: &gid,
            glyphAdvances: &adv,
            glyphOffsets: &off,
            isSideways: BOOL(0),
            bidiLevel: 0,
        };
        let x = f32::from(k.sub) / SUB;
        let out = unsafe { if self.face_color[k.face as usize] { self.color_glyph(&run, x) } else { None }.or_else(|| self.lcd_glyph(&run, x, k.italic)) };
        // O campo é `ManuallyDrop`: devolve a referência da fonte que foi emprestada ao desenho.
        unsafe { std::mem::ManuallyDrop::drop(&mut run.fontFace) };
        out.unwrap_or(EMPTY)
    }

    unsafe fn analyze(&self, run: &DWRITE_GLYPH_RUN, x: f32, italic: bool) -> Option<(RECT, Vec<u8>)> {
        unsafe {
            let shear = DWRITE_MATRIX { m11: 1.0, m12: 0.0, m21: -0.2, m22: 1.0, dx: 0.0, dy: 0.0 };
            let f3: &IDWriteFactory3 = &self.dw;
            let an = f3
                .CreateGlyphRunAnalysis(
                    run,
                    italic.then_some(&raw const shear),
                    DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
                    DWRITE_MEASURING_MODE_NATURAL,
                    DWRITE_GRID_FIT_MODE_DEFAULT,
                    DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE,
                    x,
                    0.0,
                )
                .ok()?;
            let b = an.GetAlphaTextureBounds(DWRITE_TEXTURE_CLEARTYPE_3x1).ok()?;
            let (w, h) = (b.right - b.left, b.bottom - b.top);
            if w <= 0 || h <= 0 || w > 2000 || h > 2000 {
                return None;
            }
            let mut buf = vec![0u8; (w * h * 3) as usize];
            an.CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &b, &mut buf).ok()?;
            Some((b, buf))
        }
    }

    unsafe fn lcd_glyph(&mut self, run: &DWRITE_GLYPH_RUN, x: f32, italic: bool) -> Option<Bitmap> {
        let (b, buf) = unsafe { self.analyze(run, x, italic) }?;
        let off = self.arena.len() as u32;
        self.arena.extend_from_slice(&buf);
        Some(Bitmap { off, w: (b.right - b.left) as u16, h: (b.bottom - b.top) as u16, l: b.left as i16, t: b.top as i16, kind: Kind::Lcd })
    }

    unsafe fn color_glyph(&mut self, run: &DWRITE_GLYPH_RUN, x: f32) -> Option<Bitmap> {
        unsafe {
            let f2: &IDWriteFactory2 = &self.dw;
            let en = f2.TranslateColorGlyphRun(x, 0.0, run, None, DWRITE_MEASURING_MODE_NATURAL, None, 0).ok()?;
            let mut layers: Vec<(RECT, Vec<u8>, Color)> = Vec::new();
            while en.MoveNext().ok()?.as_bool() {
                let r = en.GetCurrentRun().ok()?;
                let r = &*r;
                let c = r.runColor;
                let color = if r.paletteIndex == 0xffff {
                    0xff80_8080
                } else {
                    let f = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
                    (f(c.a) << 24) | (f(c.r) << 16) | (f(c.g) << 8) | f(c.b)
                };
                if let Some((b, buf)) = self.analyze(&r.glyphRun, r.baselineOriginX, false) {
                    layers.push((b, buf, color));
                }
            }
            let first = layers.first()?.0;
            let b = layers.iter().fold(first, |a, l| RECT {
                left: a.left.min(l.0.left),
                top: a.top.min(l.0.top),
                right: a.right.max(l.0.right),
                bottom: a.bottom.max(l.0.bottom),
            });
            let (w, h) = ((b.right - b.left) as usize, (b.bottom - b.top) as usize);
            let mut px = vec![0u8; w * h * 4];
            for (lb, buf, color) in &layers {
                let lw = (lb.right - lb.left) as usize;
                for ly in 0..(lb.bottom - lb.top) as usize {
                    for lx in 0..lw {
                        let i = (ly * lw + lx) * 3;
                        let cov = (u32::from(buf[i]) + u32::from(buf[i + 1]) + u32::from(buf[i + 2])) / 3;
                        let a = cov * (color >> 24) / 255;
                        if a == 0 {
                            continue;
                        }
                        let dx = lx + (lb.left - b.left) as usize;
                        let dy = ly + (lb.top - b.top) as usize;
                        let o = (dy * w + dx) * 4;
                        for (c, sh) in [(0usize, 0u32), (1, 8), (2, 16)] {
                            let s = (color >> sh) & 0xff;
                            px[o + c] = ((s * a + u32::from(px[o + c]) * (255 - a)) / 255) as u8;
                        }
                        px[o + 3] = (a + u32::from(px[o + 3]) * (255 - a) / 255) as u8;
                    }
                }
            }
            let off = self.arena.len() as u32;
            self.arena.extend_from_slice(&px);
            Some(Bitmap { off, w: w as u16, h: h as u16, l: b.left as i16, t: b.top as i16, kind: Kind::Color })
        }
    }

    pub fn lut(&mut self, c: Color) -> Rc<Lut> {
        if let Some(l) = self.luts.get(&c) {
            return l.clone();
        }
        let l = Rc::new(build_lut(c, self.gamma, self.contrast));
        self.luts.insert(c, l.clone());
        l
    }
}

/// Tabela de correção: cobertura crua -> cobertura com o contraste e a gama do Windows, por canal.
/// A conta é a do DirectWrite, documentada pela Microsoft no Windows Terminal (licença MIT).
fn build_lut(c: Color, g: [f32; 4], contrast: f32) -> Lut {
    let ch = [((c >> 16) & 0xff) as f32 / 255.0, ((c >> 8) & 0xff) as f32 / 255.0, (c & 0xff) as f32 / 255.0];
    let light = (ch[0] * -1.2 + ch[1] * -2.36 + ch[2] * -0.44 + 3.0).clamp(0.0, 1.0);
    let k = contrast * light;
    let alpha = (c >> 24) as f32 / 255.0;
    let mut out = [[0u8; 256]; 3];
    for (i, table) in out.iter_mut().enumerate() {
        for (v, slot) in table.iter_mut().enumerate() {
            let a = v as f32 / 255.0;
            let a = a * (k + 1.0) / (a * k + 1.0);
            let a = a + a * (1.0 - a) * ((g[0] * ch[i] + g[1]) * a + (g[2] * ch[i] + g[3]));
            *slot = (a.clamp(0.0, 1.0) * alpha * 255.0).round() as u8;
        }
    }
    Lut(out)
}

fn gamma_ratios(gamma: f32) -> [f32; 4] {
    const T: [[f32; 4]; 13] = [
        [0.0, 0.0, 0.0, 0.0],
        [0.0166, -0.0807, 0.2227, -0.0751],
        [0.0350, -0.1760, 0.4325, -0.1370],
        [0.0543, -0.2821, 0.6302, -0.1876],
        [0.0739, -0.3963, 0.8167, -0.2287],
        [0.0933, -0.5161, 0.9926, -0.2616],
        [0.1121, -0.6395, 1.1588, -0.2877],
        [0.1300, -0.7649, 1.3159, -0.3080],
        [0.1469, -0.8911, 1.4644, -0.3234],
        [0.1627, -1.0170, 1.6051, -0.3347],
        [0.1773, -1.1420, 1.7385, -0.3426],
        [0.1908, -1.2652, 1.8650, -0.3476],
        [0.2031, -1.3864, 1.9851, -0.3501],
    ];
    let i = ((gamma * 10.0 + 0.5) as i32).clamp(10, 22) as usize - 10;
    let n13 = 65536.0 / (255.0 * 255.0);
    let n24 = 256.0 / 255.0;
    [T[i][0] * n13, T[i][1] * n24, T[i][2] * n13, T[i][3] * n24]
}

/// Pinta um pixel com três coberturas independentes.
#[inline(always)]
pub fn blend_lcd(d: u32, s: u32, r: u32, g: u32, b: u32) -> u32 {
    if r == g && g == b {
        return mix(d, s, r);
    }
    let f = |sh: u32, a: u32| {
        let v = ((s >> sh) & 0xff) * a + ((d >> sh) & 0xff) * (255 - a) + 128;
        (((v + (v >> 8)) >> 8) & 0xff) << sh
    };
    0xff00_0000 | f(16, r) | f(8, g) | f(0, b)
}

struct RunOut {
    face: IDWriteFontFace,
    x: f32,
    rtl: bool,
    gids: Vec<u16>,
    advances: Vec<f32>,
    offsets: Vec<(f32, f32)>,
    clusters: Vec<u16>,
    text_pos: usize,
}

#[implement(IDWriteTextRenderer)]
struct Collector {
    runs: Rc<RefCell<Vec<RunOut>>>,
}

impl IDWritePixelSnapping_Impl for Collector_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const core::ffi::c_void) -> Result<BOOL> {
        Ok(BOOL(1))
    }
    fn GetCurrentTransform(&self, _: *const core::ffi::c_void, t: *mut DWRITE_MATRIX) -> Result<()> {
        unsafe { *t = DWRITE_MATRIX { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, dx: 0.0, dy: 0.0 } };
        Ok(())
    }
    fn GetPixelsPerDip(&self, _: *const core::ffi::c_void) -> Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for Collector_Impl {
    fn DrawGlyphRun(
        &self,
        _: *const core::ffi::c_void,
        x: f32,
        _y: f32,
        _: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        desc: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        unsafe {
            let r = &*run;
            let n = r.glyphCount as usize;
            let Some(face) = (*r.fontFace).clone() else { return Ok(()) };
            let gids = std::slice::from_raw_parts(r.glyphIndices, n).to_vec();
            let advances = if r.glyphAdvances.is_null() { vec![0.0; n] } else { std::slice::from_raw_parts(r.glyphAdvances, n).to_vec() };
            let offsets = if r.glyphOffsets.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(r.glyphOffsets, n).iter().map(|o| (o.advanceOffset, o.ascenderOffset)).collect()
            };
            let (clusters, text_pos) = if desc.is_null() || (*desc).clusterMap.is_null() {
                (Vec::new(), 0)
            } else {
                let d = &*desc;
                (std::slice::from_raw_parts(d.clusterMap, d.stringLength as usize).to_vec(), d.textPosition as usize)
            };
            self.runs.borrow_mut().push(RunOut { face, x, rtl: r.bidiLevel & 1 == 1, gids, advances, offsets, clusters, text_pos });
        }
        Ok(())
    }
    fn DrawUnderline(&self, _: *const core::ffi::c_void, _: f32, _: f32, _: *const DWRITE_UNDERLINE, _: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }
    fn DrawStrikethrough(&self, _: *const core::ffi::c_void, _: f32, _: f32, _: *const DWRITE_STRIKETHROUGH, _: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }
    fn DrawInlineObject(&self, _: *const core::ffi::c_void, _: f32, _: f32, _: Ref<IDWriteInlineObject>, _: BOOL, _: BOOL, _: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letras_tem_largura_e_posicao() {
        let mut f = Fonts::new().expect("DirectWrite");
        let s = f.shape(Font::Ui, 14.0, "Alterações");
        assert!(s.width > 40.0 && s.width < 120.0, "largura {}", s.width);
        assert_eq!(s.stops.len(), "Alterações".chars().count());
        assert_eq!(s.byte_at(0.0), 0);
        assert!(s.x_at(3) > s.x_at(1));
        // O mesmo texto volta do cache, sem trabalho novo.
        assert_eq!(f.shape(Font::Ui, 14.0, "Alterações").id, s.id);
    }

    #[test]
    fn fonte_de_codigo_tem_coluna_fixa() {
        let f = Fonts::new().expect("DirectWrite");
        let (_, _, w) = f.mono_metrics(15.0);
        assert!((w - 9.0).abs() < 0.01, "coluna {w}");
    }

    #[test]
    fn emoji_vira_desenho_colorido() {
        let mut f = Fonts::new().expect("DirectWrite");
        let mut kind = |c: char, color: bool| {
            let g = f.mono_glyph(c, false, 15.0, 9, color);
            let b = f.bitmap(g.face, g.gid, g.size_q, 0.0, false);
            assert!(b.w > 1 && b.h > 3, "{c} saiu vazio");
            b.kind
        };
        assert_eq!(kind('✅', false), Kind::Color);
        assert_eq!(kind('🚀', false), Kind::Color);
        assert_eq!(kind('❌', false), Kind::Color, "mesmo com desenho na fonte de código");
        assert_eq!(kind('❤', true), Kind::Color, "com o pedido de cor");
        for c in ['❤', '⚠', '⏺', '✔', '⏵', 'ℹ'] {
            assert_ne!(kind(c, false), Kind::Color, "{c} é letra, na cor do texto");
        }
    }

    #[test]
    fn correcao_de_cor_respeita_os_extremos() {
        for c in [0xff000000, 0xffffffff, 0xffdce0e5, 0xff242529] {
            let l = build_lut(c, gamma_ratios(1.8), 0.5);
            for curve in &l.0 {
                assert_eq!(curve[0], 0);
                assert_eq!(curve[255], 255);
                assert!(curve.windows(2).all(|w| w[0] <= w[1]), "tem que ser crescente");
            }
        }
    }
}
