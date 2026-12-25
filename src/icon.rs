//! Ícones: lê o SVG embutido e desenha no tamanho certo, com cache.

use std::collections::HashMap;
use std::rc::Rc;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

include!(concat!(env!("OUT_DIR"), "/icones.rs"));

/// Índice na lista de ícones embutidos.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Icon(pub u16);

/// Desenho de um ícone de uma cor só: a cobertura de cada pixel.
pub struct Mask {
    pub size: u32,
    pub a: Vec<u8>,
}

/// Desenho com cores próprias (ícones de arquivo): BGRA pré-multiplicado.
pub struct Tinted {
    pub size: u32,
    pub px: Vec<u32>,
}

#[derive(Default)]
pub struct Icons {
    masks: HashMap<(u16, u16), Rc<Mask>>,
    tinted: HashMap<(u16, u16, bool), Rc<Tinted>>,
}

impl Icons {
    pub fn mask(&mut self, i: Icon, size: u32) -> Rc<Mask> {
        let key = (i.0, size as u16);
        if let Some(m) = self.masks.get(&key) {
            return m.clone();
        }
        let mut a = vec![0u8; (size * size) as usize];
        if let Some(pm) = render(ICONS[i.0 as usize].1, size, None) {
            for (d, p) in a.iter_mut().zip(pm.pixels()) {
                *d = p.alpha();
            }
        }
        let m = Rc::new(Mask { size, a });
        self.masks.insert(key, m.clone());
        m
    }

    pub fn tinted(&mut self, i: Icon, size: u32, dark: bool) -> Rc<Tinted> {
        let key = (i.0, size as u16, dark);
        if let Some(m) = self.tinted.get(&key) {
            return m.clone();
        }
        let mut px = vec![0u32; (size * size) as usize];
        if let Some(pm) = render(ICONS[i.0 as usize].1, size, Some(dark)) {
            for (d, p) in px.iter_mut().zip(pm.pixels()) {
                *d = (u32::from(p.alpha()) << 24) | (u32::from(p.red()) << 16) | (u32::from(p.green()) << 8) | u32::from(p.blue());
            }
        }
        let m = Rc::new(Tinted { size, px });
        self.tinted.insert(key, m.clone());
        m
    }
}

/// Os ícones de arquivo vêm na versão clara do Catppuccin; no tema escuro cada cor vira a irmã dela.
fn darken_palette(c: u32) -> u32 {
    const MAP: [(u32, u32); 25] = [
        (0xdc8a78, 0xf4dbd6),
        (0xdd7878, 0xf0c6c6),
        (0xea76cb, 0xf5bde6),
        (0x8839ef, 0xc6a0f6),
        (0xd20f39, 0xed8796),
        (0xe64553, 0xee99a0),
        (0xfe640b, 0xf5a97f),
        (0xdf8e1d, 0xeed49f),
        (0x40a02b, 0xa6da95),
        (0x179299, 0x8bd5ca),
        (0x04a5e5, 0x91d7e3),
        (0x209fb5, 0x7dc4e4),
        (0x1e66f5, 0x8aadf4),
        (0x7287fd, 0xb7bdf8),
        (0x4c4f69, 0xa5adcb),
        (0x5c5f77, 0xb8c0e0),
        (0x6c6f85, 0xa5adcb),
        (0x7c7f93, 0x939ab7),
        (0x8c8fa1, 0x8087a2),
        (0x9ca0b0, 0x6e738d),
        (0xacb0be, 0x5b6078),
        (0xbcc0cc, 0x494d64),
        (0xccd0da, 0x363a4f),
        (0xeff1f5, 0x24273a),
        (0xe6e9ef, 0x1e2030),
    ];
    MAP.iter().find(|m| m.0 == c).map_or(c, |m| m.1)
}

#[derive(Clone)]
struct Style {
    fill: Option<u32>,
    stroke: Option<u32>,
    width: f32,
    cap: LineCap,
    join: LineJoin,
    opacity: f32,
}

/// `tint`: `None` pinta tudo de preto (só interessa a cobertura).
fn render(svg: &str, size: u32, tint: Option<bool>) -> Option<Pixmap> {
    let mut pm = Pixmap::new(size, size)?;
    let mut vb = [0.0f32, 0.0, 24.0, 24.0];
    let mut stack = vec![Style { fill: Some(0), stroke: None, width: 1.0, cap: LineCap::Butt, join: LineJoin::Miter, opacity: 1.0 }];
    let mut rest = svg;
    while let Some(start) = rest.find('<') {
        let Some(end) = rest[start..].find('>') else { break };
        let tag = &rest[start + 1..start + end];
        rest = &rest[start + end + 1..];
        if tag.starts_with('/') {
            if tag == "/g" || tag == "/svg" {
                stack.pop();
            }
            continue;
        }
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        let name_end = tag.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(tag.len());
        let name = &tag[..name_end];
        let mut st = stack.last()?.clone();
        for (k, v) in attrs(&tag[name_end..]) {
            match k {
                "viewBox" => {
                    let n = numbers(v);
                    if n.len() == 4 {
                        vb = [n[0], n[1], n[2], n[3]];
                    }
                }
                "fill" => st.fill = color(v, st.fill),
                "stroke" => st.stroke = color(v, st.stroke),
                "stroke-width" => st.width = v.parse().unwrap_or(st.width),
                "opacity" | "fill-opacity" | "stroke-opacity" => st.opacity *= v.parse().unwrap_or(1.0),
                "stroke-linecap" => {
                    st.cap = match v {
                        "round" => LineCap::Round,
                        "square" => LineCap::Square,
                        _ => LineCap::Butt,
                    }
                }
                "stroke-linejoin" => {
                    st.join = match v {
                        "round" => LineJoin::Round,
                        "bevel" => LineJoin::Bevel,
                        _ => LineJoin::Miter,
                    }
                }
                _ => {}
            }
        }
        let empty = tag.ends_with('/');
        match name {
            "svg" | "g" if !empty => stack.push(st),
            _ => {
                if let Some(path) = shape(name, &tag[name_end..]) {
                    let k = size as f32 / vb[2].max(vb[3]);
                    let ts = Transform::from_row(k, 0.0, 0.0, k, -vb[0] * k, -vb[1] * k);
                    let paint = |c: u32| {
                        let c = match tint {
                            None => 0,
                            Some(false) => c,
                            Some(true) => darken_palette(c),
                        };
                        let mut p = Paint::default();
                        p.set_color_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, (st.opacity * 255.0) as u8);
                        p.anti_alias = true;
                        p
                    };
                    if let Some(c) = st.fill {
                        pm.fill_path(&path, &paint(c), FillRule::Winding, ts, None);
                    }
                    if let Some(c) = st.stroke {
                        let stroke = Stroke { width: st.width, line_cap: st.cap, line_join: st.join, ..Stroke::default() };
                        pm.stroke_path(&path, &paint(c), &stroke, ts, None);
                    }
                }
            }
        }
    }
    Some(pm)
}

fn color(v: &str, inherit: Option<u32>) -> Option<u32> {
    match v {
        "none" => None,
        "currentColor" => Some(0),
        "inherit" => inherit,
        _ => {
            let h = v.strip_prefix('#')?;
            if h.len() == 3 {
                let n = u32::from_str_radix(h, 16).ok()?;
                let (r, g, b) = (n >> 8 & 15, n >> 4 & 15, n & 15);
                return Some((r * 17) << 16 | (g * 17) << 8 | (b * 17));
            }
            u32::from_str_radix(h.get(..6)?, 16).ok()
        }
    }
}

fn attrs(s: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = s;
    std::iter::from_fn(move || {
        let eq = rest.find('=')?;
        let key = rest[..eq].trim_matches(|c: char| c.is_whitespace() || c == '/');
        let after = rest[eq + 1..].trim_start();
        let q = after.chars().next()?;
        let body = &after[1..];
        let close = body.find(q)?;
        rest = &body[close + 1..];
        Some((key, &body[..close]))
    })
}

fn shape(name: &str, a: &str) -> Option<Path> {
    let get = |k: &str| attrs(a).find(|x| x.0 == k).map(|x| x.1);
    let num = |k: &str| get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let mut pb = PathBuilder::new();
    match name {
        "path" => path_data(&mut pb, get("d")?),
        "circle" => {
            let (cx, cy, r) = (num("cx"), num("cy"), num("r"));
            pb.push_circle(cx, cy, r);
        }
        "ellipse" => {
            let (cx, cy, rx, ry) = (num("cx"), num("cy"), num("rx"), num("ry"));
            pb.push_oval(tiny_skia::Rect::from_ltrb(cx - rx, cy - ry, cx + rx, cy + ry)?);
        }
        "line" => {
            pb.move_to(num("x1"), num("y1"));
            pb.line_to(num("x2"), num("y2"));
        }
        "polyline" | "polygon" => {
            let n = numbers(get("points")?);
            for (i, p) in n.as_chunks::<2>().0.iter().enumerate() {
                if i == 0 { pb.move_to(p[0], p[1]) } else { pb.line_to(p[0], p[1]) }
            }
            if name == "polygon" {
                pb.close();
            }
        }
        "rect" => {
            let (x, y, w, h) = (num("x"), num("y"), num("width"), num("height"));
            let mut rx = num("rx");
            if rx == 0.0 {
                rx = num("ry");
            }
            let r = rx.min(w / 2.0).min(h / 2.0);
            if r <= 0.0 {
                pb.push_rect(tiny_skia::Rect::from_xywh(x, y, w, h)?);
            } else {
                let k = r * 0.552_284_8;
                pb.move_to(x + r, y);
                pb.line_to(x + w - r, y);
                pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
                pb.line_to(x + w, y + h - r);
                pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
                pb.line_to(x + r, y + h);
                pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
                pb.line_to(x, y + r);
                pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
                pb.close();
            }
        }
        _ => return None,
    }
    pb.finish()
}

/// Lê números de um trecho de SVG, inclusive grudados ("1.5-2", ".5.5").
struct Nums<'a> {
    b: &'a [u8],
    i: usize,
}

impl Nums<'_> {
    fn skip(&mut self) {
        while self.i < self.b.len() && (self.b[self.i].is_ascii_whitespace() || self.b[self.i] == b',') {
            self.i += 1;
        }
    }
    fn next(&mut self) -> Option<f32> {
        self.skip();
        let s = self.i;
        let mut dot = false;
        let mut exp = false;
        while self.i < self.b.len() {
            match self.b[self.i] {
                b'+' | b'-' if self.i == s || (exp && matches!(self.b[self.i - 1], b'e' | b'E')) => {}
                b'0'..=b'9' => {}
                b'.' if !dot && !exp => dot = true,
                b'e' | b'E' if !exp && self.i > s => exp = true,
                _ => break,
            }
            self.i += 1;
        }
        std::str::from_utf8(&self.b[s..self.i]).ok()?.parse().ok()
    }
    /// Os sinais de um arco são um algarismo só e podem vir grudados: "0 01.5".
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let c = *self.b.get(self.i)?;
        self.i += 1;
        Some(c == b'1')
    }
}

fn numbers(s: &str) -> Vec<f32> {
    let mut n = Nums { b: s.as_bytes(), i: 0 };
    let mut out = Vec::new();
    while let Some(v) = n.next() {
        out.push(v);
    }
    out
}

fn path_data(pb: &mut PathBuilder, d: &str) {
    let mut n = Nums { b: d.as_bytes(), i: 0 };
    let (mut x, mut y, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let (mut px, mut py) = (0.0f32, 0.0f32); // último ponto de controle, para S e T
    let mut last = b' ';
    let mut cmd = b' ';
    loop {
        n.skip();
        let Some(&c) = n.b.get(n.i) else { break };
        if c.is_ascii_alphabetic() {
            cmd = c;
            n.i += 1;
        } else if cmd == b'M' {
            cmd = b'L';
        } else if cmd == b'm' {
            cmd = b'l';
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        let up = cmd.to_ascii_uppercase();
        let ok = (|| {
            match up {
                b'M' => {
                    x = ox + n.next()?;
                    y = oy + n.next()?;
                    (sx, sy) = (x, y);
                    pb.move_to(x, y);
                }
                b'L' => {
                    x = ox + n.next()?;
                    y = oy + n.next()?;
                    pb.line_to(x, y);
                }
                b'H' => {
                    x = ox + n.next()?;
                    pb.line_to(x, y);
                }
                b'V' => {
                    y = oy + n.next()?;
                    pb.line_to(x, y);
                }
                b'C' | b'S' => {
                    let (x1, y1) = if up == b'C' {
                        (ox + n.next()?, oy + n.next()?)
                    } else if matches!(last, b'C' | b'S') {
                        (2.0 * x - px, 2.0 * y - py)
                    } else {
                        (x, y)
                    };
                    let (x2, y2) = (ox + n.next()?, oy + n.next()?);
                    (x, y) = (ox + n.next()?, oy + n.next()?);
                    (px, py) = (x2, y2);
                    pb.cubic_to(x1, y1, x2, y2, x, y);
                }
                b'Q' | b'T' => {
                    let (x1, y1) = if up == b'Q' {
                        (ox + n.next()?, oy + n.next()?)
                    } else if matches!(last, b'Q' | b'T') {
                        (2.0 * x - px, 2.0 * y - py)
                    } else {
                        (x, y)
                    };
                    (x, y) = (ox + n.next()?, oy + n.next()?);
                    (px, py) = (x1, y1);
                    pb.quad_to(x1, y1, x, y);
                }
                b'A' => {
                    let (rx, ry, rot) = (n.next()?, n.next()?, n.next()?);
                    let (large, sweep) = (n.flag()?, n.flag()?);
                    let (nx, ny) = (ox + n.next()?, oy + n.next()?);
                    arc(pb, (x, y), (rx, ry), rot, large, sweep, (nx, ny));
                    (x, y) = (nx, ny);
                }
                b'Z' => {
                    pb.close();
                    (x, y) = (sx, sy);
                }
                _ => return None,
            }
            Some(())
        })();
        if ok.is_none() {
            break;
        }
        last = up;
    }
}

/// Arco de SVG convertido em curvas (contas do apêndice B.2.4 da especificação).
fn arc(pb: &mut PathBuilder, (x0, y0): (f32, f32), (rx, ry): (f32, f32), rot: f32, large: bool, sweep: bool, (x1, y1): (f32, f32)) {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-6 || ry < 1e-6 {
        pb.line_to(x1, y1);
        return;
    }
    let (sin, cos) = rot.to_radians().sin_cos();
    let (dx, dy) = ((x0 - x1) / 2.0, (y0 - y1) / 2.0);
    let (xp, yp) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let l = (xp / rx).powi(2) + (yp / ry).powi(2);
    if l > 1.0 {
        rx *= l.sqrt();
        ry *= l.sqrt();
    }
    let num = (rx * ry).powi(2) - (rx * yp).powi(2) - (ry * xp).powi(2);
    let den = (rx * yp).powi(2) + (ry * xp).powi(2);
    let mut k = if den > 0.0 { (num / den).max(0.0).sqrt() } else { 0.0 };
    if large == sweep {
        k = -k;
    }
    let (cxp, cyp) = (k * rx * yp / ry, -k * ry * xp / rx);
    let (cx, cy) = (cos * cxp - sin * cyp + (x0 + x1) / 2.0, sin * cxp + cos * cyp + (y0 + y1) / 2.0);
    let a0 = ((yp - cyp) / ry).atan2((xp - cxp) / rx);
    let a1 = ((-yp - cyp) / ry).atan2((-xp - cxp) / rx);
    let mut da = a1 - a0;
    if sweep && da < 0.0 {
        da += std::f32::consts::TAU;
    } else if !sweep && da > 0.0 {
        da -= std::f32::consts::TAU;
    }
    let steps = (da.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as i32;
    let step = da / steps as f32;
    let t = 4.0 / 3.0 * (step / 4.0).tan();
    let at = |a: f32| {
        let (s, c) = a.sin_cos();
        (c, s)
    };
    let map = |u: f32, v: f32| (cx + cos * rx * u - sin * ry * v, cy + sin * rx * u + cos * ry * v);
    for i in 0..steps {
        let (c0, s0) = at(a0 + step * i as f32);
        let (c1, s1) = at(a0 + step * (i + 1) as f32);
        let p1 = map(c0 - t * s0, s0 + t * c0);
        let p2 = map(c1 + t * s1, s1 - t * c1);
        let p = map(c1, s1);
        pb.cubic_to(p1.0, p1.1, p2.0, p2.1, p.0, p.1);
    }
}

/// Ícone de um arquivo pelo nome. Os desenhos são do Catppuccin, os mesmos do tema usado no Zed.
pub fn for_file(name: &str) -> Icon {
    let low = name.to_lowercase();
    let by_name = match low.as_str() {
        "package.json" => Some(A_PACKAGE_JSON),
        "package-lock.json" => Some(A_NPM_LOCK),
        "pnpm-lock.yaml" => Some(A_PNPM_LOCK),
        "pnpm-workspace.yaml" => Some(A_PNPM),
        "bun.lock" | "bun.lockb" => Some(A_BUN_LOCK),
        "cargo.toml" => Some(A_CARGO),
        "cargo.lock" => Some(A_CARGO_LOCK),
        "dockerfile" | ".dockerignore" => Some(A_DOCKER),
        "docker-compose.yml" | "docker-compose.yaml" | "compose.yml" | "compose.yaml" => Some(A_DOCKER_COMPOSE),
        "license" | "license.txt" | "license.md" | "licenca" | "licenca.txt" => Some(A_LICENSE),
        "readme" | "readme.md" | "leia-me.md" | "leiame.md" => Some(A_README),
        "makefile" => Some(A_MAKEFILE),
        "claude.md" | "agents.md" => Some(A_MARKDOWN),
        "vercel.json" => Some(A_VERCEL),
        "turbo.json" => Some(A_TURBO),
        _ if low.starts_with(".git") => Some(A_GIT),
        _ if low.starts_with(".env") => Some(A_ENV),
        _ if low.starts_with("tsconfig") => Some(A_TYPESCRIPT_CONFIG),
        _ if low.starts_with("vite.config") => Some(A_VITE),
        _ if low.starts_with("tailwind.config") => Some(A_TAILWIND),
        _ if low.starts_with("next.config") => Some(A_NEXT),
        _ if low.contains("eslint") => Some(A_ESLINT),
        _ if low.contains("prettier") => Some(A_PRETTIER),
        _ if low.ends_with(".d.ts") => Some(A_TYPESCRIPT_DEF),
        _ if low.contains(".test.") || low.contains(".spec.") => Some(A_TYPESCRIPT_TEST),
        _ => None,
    };
    if let Some(i) = by_name {
        return i;
    }
    match low.rsplit_once('.').map_or("", |x| x.1) {
        "ts" | "mts" | "cts" => A_TYPESCRIPT,
        "tsx" => A_TYPESCRIPT_REACT,
        "js" | "mjs" | "cjs" => A_JAVASCRIPT,
        "jsx" => A_JAVASCRIPT_REACT,
        "rs" => A_RUST,
        "json" | "jsonc" | "json5" => A_JSON,
        "md" | "markdown" => A_MARKDOWN,
        "mdx" => A_MARKDOWN_MDX,
        "html" | "htm" => A_HTML,
        "css" => A_CSS,
        "scss" | "sass" | "less" => A_SASS,
        "py" | "pyw" | "ipynb" => A_PYTHON,
        "go" => A_GO,
        "java" => A_JAVA,
        "kt" | "kts" => A_KOTLIN,
        "swift" => A_SWIFT,
        "php" => A_PHP,
        "rb" => A_RUBY,
        "c" => A_C,
        "h" => A_C_HEADER,
        "cpp" | "cc" | "cxx" => A_CPP,
        "hpp" | "hh" => A_CPP_HEADER,
        "cs" => A_CSHARP,
        "dart" => A_DART,
        "lua" => A_LUA,
        "vue" => A_VUE,
        "svelte" => A_SVELTE,
        "astro" => A_ASTRO,
        "sql" | "db" | "sqlite" | "sqlite3" => A_DATABASE,
        "prisma" => A_PRISMA,
        "graphql" | "gql" => A_GRAPHQL,
        "toml" => A_TOML,
        "yml" | "yaml" => A_YAML,
        "xml" | "plist" => A_XML,
        "svg" => A_SVG,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "bmp" | "avif" | "tif" | "tiff" | "heic" => A_IMAGE,
        "mp4" | "mov" | "mkv" | "webm" | "avi" => A_VIDEO,
        "mp3" | "wav" | "ogg" | "flac" | "m4a" | "opus" => A_AUDIO,
        "pdf" => A_PDF,
        "zip" | "rar" | "7z" | "gz" | "tar" | "tgz" => A_ZIP,
        "doc" | "docx" | "odt" => A_MS_WORD,
        "xls" | "xlsx" | "ods" => A_MS_EXCEL,
        "ppt" | "pptx" => A_MS_POWERPOINT,
        "csv" | "tsv" => A_CSV,
        "sh" | "bash" | "zsh" => A_BASH,
        "bat" | "cmd" => A_BATCH,
        "ps1" | "psm1" => A_POWERSHELL,
        "exe" | "msi" | "dll" => A_EXE,
        "ttf" | "otf" | "woff" | "woff2" => A_FONT,
        "lock" => A_LOCK,
        "log" => A_LOG,
        "key" | "pem" | "pub" => A_KEY,
        "ini" | "cfg" | "conf" => A_CONFIG,
        "url" | "webloc" => A_URL,
        "diff" | "patch" => A_DIFF,
        "txt" | "text" => A_TEXT,
        _ => A_FILE,
    }
}

pub fn for_folder(name: &str, open: bool) -> Icon {
    let low = name.to_lowercase();
    let (shut, opened) = match low.trim_start_matches('.') {
        "src" | "source" => (A_FOLDER_SRC, A_FOLDER_SRC_OPEN),
        "github" => (A_FOLDER_GITHUB, A_FOLDER_GITHUB_OPEN),
        "git" => (A_FOLDER_GIT, A_FOLDER_GIT_OPEN),
        "node_modules" => (A_FOLDER_NODE, A_FOLDER_NODE_OPEN),
        "docs" | "doc" | "documentos" => (A_FOLDER_DOCS, A_FOLDER_DOCS_OPEN),
        "test" | "tests" | "testes" | "__tests__" => (A_FOLDER_TESTS, A_FOLDER_TESTS_OPEN),
        "assets" => (A_FOLDER_ASSETS, A_FOLDER_ASSETS_OPEN),
        "images" | "img" | "imagens" | "icons" | "icones" => (A_FOLDER_IMAGES, A_FOLDER_IMAGES_OPEN),
        "public" => (A_FOLDER_PUBLIC, A_FOLDER_PUBLIC_OPEN),
        "components" => (A_FOLDER_COMPONENTS, A_FOLDER_COMPONENTS_OPEN),
        "dist" | "build" | "out" | "target" => (A_FOLDER_DIST, A_FOLDER_DIST_OPEN),
        "scripts" => (A_FOLDER_SCRIPTS, A_FOLDER_SCRIPTS_OPEN),
        "config" | "claude" | "vscode" | "zed" => (A_FOLDER_CONFIG, A_FOLDER_CONFIG_OPEN),
        "packages" => (A_FOLDER_PACKAGES, A_FOLDER_PACKAGES_OPEN),
        "convex" | "database" | "db" => (A_FOLDER_DATABASE, A_FOLDER_DATABASE_OPEN),
        "app" | "apps" => (A_FOLDER_APP, A_FOLDER_APP_OPEN),
        "lib" | "libs" => (A_FOLDER_LIB, A_FOLDER_LIB_OPEN),
        "hooks" => (A_FOLDER_HOOKS, A_FOLDER_HOOKS_OPEN),
        "styles" => (A_FOLDER_STYLES, A_FOLDER_STYLES_OPEN),
        "server" => (A_FOLDER_SERVER, A_FOLDER_SERVER_OPEN),
        "types" => (A_FOLDER_TYPES, A_FOLDER_TYPES_OPEN),
        "utils" => (A_FOLDER_UTILS, A_FOLDER_UTILS_OPEN),
        "fonts" | "fontes" => (A_FOLDER_FONTS, A_FOLDER_FONTS_OPEN),
        "videos" | "video" => (A_FOLDER_VIDEO, A_FOLDER_VIDEO_OPEN),
        _ => (A_FOLDER, A_FOLDER_OPEN),
    };
    if open { opened } else { shut }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_icone_embutido_desenha_alguma_coisa() {
        let mut ic = Icons::default();
        for (i, (name, _)) in ICONS.iter().enumerate() {
            let m = ic.mask(Icon(i as u16), 32);
            assert!(m.a.iter().any(|&v| v > 0), "ícone vazio: {name}");
        }
    }

    #[test]
    fn numeros_grudados_do_svg() {
        assert_eq!(numbers("1.5-2,.5.5 1e1"), vec![1.5, -2.0, 0.5, 0.5, 10.0]);
    }

    #[test]
    fn icone_de_arquivo_pelo_nome() {
        assert_eq!(for_file("App.TSX"), A_TYPESCRIPT_REACT);
        assert_eq!(for_file("Cargo.lock"), A_CARGO_LOCK);
        assert_eq!(for_file("sem-extensao"), A_FILE);
        assert_eq!(for_folder(".github", false), A_FOLDER_GITHUB);
    }
}
