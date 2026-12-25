//! Editor de texto: simples, rápido e com o que se usa todo dia.

use crate::geom::{Color, Rect, with_alpha};
use crate::gfx::Picture;
use crate::icon;
use crate::syntax::{self, Lang, Spans, State, Tok};
use crate::sys;
use crate::text::{Pos, Text, char_cells, pos};
use crate::ui::{Align, Cursor, Field, Key, LEFT, Look, RIGHT, Scroll, Ui, edit_key, vk};
use regex::{Regex, RegexBuilder};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

const TOO_BIG: u64 = 40 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Enc {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// Windows 1252: arquivos antigos do Brasil.
    Ansi,
}

impl Enc {
    pub fn name(self) -> &'static str {
        match self {
            Enc::Utf8 => "UTF-8",
            Enc::Utf8Bom => "UTF-8 com BOM",
            Enc::Utf16Le => "UTF-16 LE",
            Enc::Utf16Be => "UTF-16 BE",
            Enc::Ansi => "Windows 1252",
        }
    }
}

/// Os caracteres 0x80 a 0x9f do Windows 1252; o resto é igual ao Unicode.
const ANSI: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š',
    '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

/// `None`: não é texto.
pub fn decode(b: &[u8]) -> Option<(String, Enc)> {
    if let Some(r) = b.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return Some((String::from_utf8_lossy(r).into_owned(), Enc::Utf8Bom));
    }
    let wide = |r: &[u8], big: bool| {
        let u: Vec<u16> = r.as_chunks::<2>().0.iter().map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&u)
    };
    if let Some(r) = b.strip_prefix(&[0xff, 0xfe]) {
        return Some((wide(r, false), Enc::Utf16Le));
    }
    if let Some(r) = b.strip_prefix(&[0xfe, 0xff]) {
        return Some((wide(r, true), Enc::Utf16Be));
    }
    if b.iter().take(16000).any(|c| *c == 0) {
        return None;
    }
    if let Ok(s) = std::str::from_utf8(b) {
        return Some((s.to_owned(), Enc::Utf8));
    }
    let s = b.iter().map(|&c| if (0x80..0xa0).contains(&c) { ANSI[c as usize - 0x80] } else { c as char }).collect();
    Some((s, Enc::Ansi))
}

pub fn encode(s: &str, e: Enc) -> (Vec<u8>, Enc) {
    match e {
        Enc::Utf8 => (s.as_bytes().to_vec(), e),
        Enc::Utf8Bom => ([&[0xef, 0xbb, 0xbf], s.as_bytes()].concat(), e),
        Enc::Utf16Le => (std::iter::once(0xfeffu16).chain(s.encode_utf16()).flat_map(u16::to_le_bytes).collect(), e),
        Enc::Utf16Be => (std::iter::once(0xfeffu16).chain(s.encode_utf16()).flat_map(u16::to_be_bytes).collect(), e),
        Enc::Ansi => {
            let mut out = Vec::with_capacity(s.len());
            for c in s.chars() {
                let v = c as u32;
                if v < 0x80 || (0xa0..0x100).contains(&v) {
                    out.push(v as u8);
                } else if let Some(i) = ANSI.iter().position(|a| *a == c) {
                    out.push(0x80 + i as u8);
                } else {
                    // Entrou uma letra que não existe no formato antigo: passa o arquivo para UTF-8 em vez de perdê-la.
                    return (s.as_bytes().to_vec(), Enc::Utf8);
                }
            }
            (out, e)
        }
    }
}

pub enum Body {
    Text,
    Picture { pic: Option<Rc<Picture>>, size: (u32, u32), fit: (i32, i32) },
    Binary(u64),
    Big(u64),
    Missing(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Added,
    Changed,
    /// Sumiram linhas logo acima desta.
    Gone,
}

pub enum Asked {
    Nothing,
    Focus,
    Menu,
}

/// Um trecho em conflito: as linhas das marcas que o git deixou no arquivo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Clash {
    /// "<<<<<<<"
    top: usize,
    /// "|||||||", quando o git mostra também como era antes.
    base: Option<usize>,
    /// "======="
    mid: usize,
    /// ">>>>>>>"
    end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Mark,
    Up,
    Before,
    Down,
}

impl Clash {
    fn part(&self, l: usize) -> Option<Part> {
        if l < self.top || l > self.end {
            None
        } else if [self.top, self.mid, self.end].contains(&l) || self.base == Some(l) {
            Some(Part::Mark)
        } else if l > self.mid {
            Some(Part::Down)
        } else {
            Some(if self.base.is_some_and(|b| l > b) { Part::Before } else { Part::Up })
        }
    }
}

fn find_clashes(lines: &[String]) -> Vec<Clash> {
    let is = |s: &str, m: &str| s.strip_prefix(m).is_some_and(|r| r.is_empty() || r.starts_with(' '));
    let mut out = Vec::new();
    let mut open: Option<(usize, Option<usize>, Option<usize>)> = None;
    for (i, s) in lines.iter().enumerate() {
        if !matches!(s.as_bytes().first(), Some(b'<' | b'|' | b'=' | b'>')) {
            continue;
        }
        if is(s, "<<<<<<<") {
            open = Some((i, None, None));
        } else if let Some((top, base, mid)) = &mut open {
            if mid.is_none() && base.is_none() && is(s, "|||||||") {
                *base = Some(i);
            } else if mid.is_none() && is(s, "=======") {
                *mid = Some(i);
            } else if let Some(m) = *mid
                && is(s, ">>>>>>>")
            {
                out.push(Clash { top: *top, base: *base, mid: m, end: i });
                open = None;
            }
        }
    }
    out
}

#[derive(Clone, Copy)]
struct Row {
    l: u32,
    a: u32,
    b: u32,
}

pub struct Editor {
    pub path: PathBuf,
    pub body: Body,
    pub t: Text,
    pub lang: &'static Lang,
    pub sc: Scroll,
    pub hs: Scroll,
    pub wrap: bool,
    pub crlf: bool,
    pub enc: Enc,
    pub disk: Option<(SystemTime, u64)>,
    /// Mudou no disco enquanto havia alteração não salva aqui.
    pub conflict: bool,
    pub find: Option<Find>,
    states: Vec<State>,
    rows: Vec<Row>,
    rows_key: (u64, i32, bool),
    widest: usize,
    head: Option<Vec<String>>,
    marks: Vec<(u32, Mark)>,
    marks_key: u64,
    head_version: u64,
    follow: bool,
    center: bool,
    clashes: Vec<Clash>,
    clashes_key: Option<u64>,
    /// Já teve conflito marcado desde que abriu.
    pub had_clash: bool,
    /// Como chamar o lado de cima e o de baixo de um conflito.
    pub sides: [&'static str; 2],
}

#[derive(Default)]
pub struct Find {
    pub q: Field,
    pub rep: Field,
    pub replacing: bool,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    /// 0: procurar, 1: trocar, 2: foco no texto.
    pub at: u8,
    hits: Vec<(Pos, Pos)>,
    key: Option<(String, u64, bool, bool, bool)>,
    bad: bool,
}

impl Find {
    fn pattern(&self) -> Option<Regex> {
        make_regex(self.q.text(), self.case, self.word, self.regex)
    }
}

pub fn make_regex(q: &str, case: bool, word: bool, is_regex: bool) -> Option<Regex> {
    if q.is_empty() {
        return None;
    }
    let p = if is_regex { q.to_owned() } else { regex::escape(q) };
    let p = if word { format!(r"\b(?:{p})\b") } else { p };
    RegexBuilder::new(&p).case_insensitive(!case).size_limit(4 << 20).build().ok()
}

/// Grava por cima do que existe. Se falhar no meio, devolve o que havia.
fn overwrite(p: &Path, b: &[u8]) -> std::io::Result<()> {
    let old = std::fs::read(p).ok();
    std::fs::write(p, b).inspect_err(|_| {
        if let Some(o) = &old {
            let _ = std::fs::write(p, o);
        }
    })
}

fn stamp(p: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

impl Editor {
    pub fn open(path: &Path) -> Self {
        let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let mut e = Self {
            path: path.to_owned(),
            body: Body::Text,
            t: Text::new(""),
            lang: syntax::for_path(&name),
            sc: Scroll::default(),
            hs: Scroll::default(),
            wrap: false,
            crlf: false,
            enc: Enc::Utf8,
            disk: None,
            conflict: false,
            find: None,
            states: Vec::new(),
            rows: Vec::new(),
            rows_key: (0, 0, false),
            widest: 0,
            head: None,
            marks: Vec::new(),
            marks_key: 0,
            head_version: 0,
            follow: false,
            center: false,
            clashes: Vec::new(),
            clashes_key: None,
            had_clash: false,
            sides: ["o meu", "o que veio"],
        };
        e.wrap = matches!(e.lang.name, "Markdown" | "Texto");
        e.read();
        e
    }

    fn read(&mut self) {
        self.disk = stamp(&self.path);
        let ext = self.path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "ico" | "webp" | "tif" | "tiff" | "heic" | "avif") {
            self.body = Body::Picture { pic: None, size: (0, 0), fit: (0, 0) };
            return;
        }
        let size = self.disk.map_or(0, |d| d.1);
        if size > TOO_BIG {
            self.body = Body::Big(size);
            return;
        }
        match std::fs::read(&self.path) {
            Ok(b) => match decode(&b) {
                Some((s, enc)) => {
                    self.body = Body::Text;
                    self.enc = enc;
                    self.crlf = s.contains("\r\n");
                    let had = self.t.lines.len() > 1 || !self.t.lines[0].is_empty();
                    if had {
                        // Já estava aberto: troca como uma alteração, para o Ctrl+Z trazer de volta.
                        self.t.replace_all_text(&s.replace("\r\n", "\n"));
                    } else {
                        self.t.load(&s);
                        self.guess_indent();
                        // Arquivo em conflito já abre no primeiro trecho que falta decidir.
                        if self.clashes() > 0 {
                            self.go(self.clashes[0].top, 0);
                        }
                    }
                    self.t.mark_saved();
                }
                None => self.body = Body::Binary(b.len() as u64),
            },
            Err(e) => {
                self.body = Body::Missing(match e.kind() {
                    std::io::ErrorKind::NotFound => "Este arquivo não existe mais".into(),
                    std::io::ErrorKind::PermissionDenied => "O Windows não deixou abrir este arquivo".into(),
                    _ => format!("Não consegui abrir: {e}"),
                });
            }
        }
        self.conflict = false;
    }

    fn guess_indent(&mut self) {
        self.t.tab = self.lang.tab;
        let mut tabs = 0;
        let mut steps = [0usize; 9];
        let mut last = 0usize;
        for l in self.t.lines.iter().take(400).filter(|l| !l.trim().is_empty()) {
            if l.starts_with('\t') {
                tabs += 1;
                continue;
            }
            let n = l.len() - l.trim_start_matches(' ').len();
            let d = n.abs_diff(last);
            if (2..=8).contains(&d) {
                steps[d] += 1;
            }
            last = n;
        }
        if tabs > steps.iter().sum::<usize>() {
            self.t.hard_tabs = true;
        } else if let Some((n, c)) = steps.iter().enumerate().max_by_key(|x| x.1)
            && *c > 0
            && matches!(n, 2 | 3 | 4 | 8)
        {
            self.t.tab = n;
        }
    }

    pub fn name(&self) -> String {
        self.path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())
    }
    pub fn is_text(&self) -> bool {
        matches!(self.body, Body::Text)
    }
    pub fn dirty(&self) -> bool {
        self.is_text() && self.t.dirty()
    }

    /// O arquivo pode ter mudado por fora. Recarrega se não houver nada a perder.
    pub fn check_disk(&mut self) -> bool {
        let now = stamp(&self.path);
        if now == self.disk {
            return false;
        }
        if now.is_none() {
            // Sumiu: mantém o que está aberto; salvar cria de novo.
            self.disk = None;
            return true;
        }
        if self.dirty() {
            // Alguém pode ter gravado exatamente o que já está aqui.
            let same = std::fs::read(&self.path).ok().and_then(|b| decode(&b)).is_some_and(|(s, _)| s.replace("\r\n", "\n") == self.t.text());
            self.disk = now;
            if same {
                self.t.mark_saved();
            } else {
                self.conflict = true;
            }
            return true;
        }
        self.read();
        true
    }

    pub fn reload(&mut self) {
        self.read();
    }

    pub fn save(&mut self) -> Result<(), String> {
        let mut s = self.t.text();
        if self.crlf {
            s = s.replace('\n', "\r\n");
        }
        let (b, enc) = encode(&s, self.enc);
        if let Some(d) = self.path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let link = std::fs::symlink_metadata(&self.path).is_ok_and(|m| m.file_type().is_symlink());
        let r = if link { overwrite(&self.path, &b) } else { sys::write_atomic(&self.path, &b) };
        // Pasta em que não dá para criar arquivo, ou arquivo aberto em outro programa: grava por cima. Disco cheio, não.
        let r = r.or_else(|e| if e.kind() == std::io::ErrorKind::StorageFull { Err(e) } else { overwrite(&self.path, &b) });
        r.map_err(|e| match e.kind() {
            std::io::ErrorKind::StorageFull => "O disco está cheio. Nada foi gravado, e o arquivo continua como estava".to_owned(),
            std::io::ErrorKind::PermissionDenied => "O Windows não deixou gravar: o arquivo está protegido ou aberto em outro programa".to_owned(),
            _ => format!("Não consegui gravar: {e}"),
        })?;
        self.enc = enc;
        self.t.mark_saved();
        self.disk = stamp(&self.path);
        self.conflict = false;
        self.body = Body::Text;
        Ok(())
    }

    /// Põe de volta um texto que não chegou a ser salvo. O Ctrl+Z mostra como está no disco.
    pub fn bring_back(&mut self, s: &str) {
        self.body = Body::Text;
        self.t.replace_all_text(s);
    }

    /// Versão do último commit, para marcar ao lado o que mudou.
    pub fn set_head(&mut self, s: Option<&str>) {
        self.head = s.map(|s| s.lines().map(str::to_owned).collect());
        self.head_version += 1;
    }

    pub fn go(&mut self, l: usize, c: usize) {
        let l = l.min(self.t.lines.len() - 1);
        let b = self.t.lines[l].char_indices().nth(c).map_or(self.t.lines[l].len(), |x| x.0);
        self.t.set(pos(l, b), false);
        self.follow = true;
        self.center = true;
    }
    pub fn select(&mut self, a: Pos, b: Pos) {
        self.t.set(a, false);
        self.t.set(b, true);
        self.follow = true;
        self.center = true;
    }

    // ---- conflitos ----

    /// Quantos trechos ainda faltam decidir.
    pub fn clashes(&mut self) -> usize {
        if self.clashes_key != Some(self.t.version) {
            self.clashes_key = Some(self.t.version);
            self.clashes = find_clashes(&self.t.lines);
            self.had_clash |= !self.clashes.is_empty();
        }
        self.clashes.len()
    }

    /// Escolhe o que fica: 0 o lado de cima, 1 o de baixo, 2 os dois. Sem dizer qual trecho, vale para todos.
    pub fn resolve(&mut self, which: Option<usize>, keep: usize) {
        self.clashes();
        let picks: Vec<Clash> = match which {
            Some(n) => self.clashes.get(n).copied().into_iter().collect(),
            None => self.clashes.clone(),
        };
        let Some(first) = picks.first().map(|c| c.top) else { return };
        let lines = &self.t.lines;
        let spots: Vec<(Pos, Pos, String)> = picks
            .iter()
            .map(|c| {
                let (up, down) = (&lines[c.top + 1..c.base.unwrap_or(c.mid)], &lines[c.mid + 1..c.end]);
                let kept = match keep {
                    0 => up.to_vec(),
                    1 => down.to_vec(),
                    _ => [up, down].concat(),
                };
                let mut s = kept.join("\n");
                if c.end + 1 == lines.len() {
                    return (pos(c.top, 0), pos(c.end, lines[c.end].len()), s);
                }
                if !kept.is_empty() {
                    s.push('\n');
                }
                (pos(c.top, 0), pos(c.end + 1, 0), s)
            })
            .collect();
        self.t.replace_many(&spots);
        // Segue para o próximo que falta.
        self.clashes();
        match self.clashes.iter().find(|c| c.top >= first).or(self.clashes.first()).map(|c| c.top) {
            Some(l) => self.go(l, 0),
            None => {
                let p = self.t.clamp(pos(first, 0));
                self.t.set(p, false);
                self.follow = true;
            }
        }
    }

    pub fn next_clash(&mut self) {
        self.clashes();
        let l = self.t.cur.l;
        if let Some(c) = self.clashes.iter().find(|c| c.top > l).or(self.clashes.first()) {
            self.go(c.top, 0);
        }
    }

    fn part_of(&self, l: usize) -> Option<(usize, Part)> {
        let i = self.clashes.partition_point(|c| c.end < l);
        Some((i, self.clashes.get(i)?.part(l)?))
    }

    // ---- procurar ----

    pub fn open_find(&mut self, replacing: bool) {
        let sel = self.t.sel_text();
        let f = self.find.get_or_insert_with(Find::default);
        f.replacing = replacing || f.replacing;
        if !sel.is_empty() && !sel.contains('\n') {
            f.q.set(&sel);
        }
        f.q.select_all();
        f.at = 0;
        f.key = None;
    }

    fn refresh_hits(&mut self) {
        let Some(f) = &mut self.find else { return };
        let key = (f.q.text().to_owned(), self.t.version, f.case, f.word, f.regex);
        if f.key.as_ref() == Some(&key) {
            return;
        }
        f.key = Some(key);
        f.hits.clear();
        let re = f.pattern();
        f.bad = re.is_none() && !f.q.is_empty();
        let Some(re) = re else { return };
        for (l, s) in self.t.lines.iter().enumerate() {
            for m in re.find_iter(s).filter(|m| !m.is_empty()) {
                f.hits.push((pos(l, m.start()), pos(l, m.end())));
            }
            if f.hits.len() > 20_000 {
                break;
            }
        }
    }

    pub fn find_next(&mut self, back: bool) {
        self.refresh_hits();
        let Some(f) = &self.find else { return };
        if f.hits.is_empty() {
            return;
        }
        let (a, b) = self.t.sel();
        let hit = if back {
            f.hits.iter().rev().find(|h| h.0 < a).or(f.hits.last())
        } else {
            f.hits.iter().find(|h| h.0 >= b && (h.0, h.1) != (a, b)).or(f.hits.first())
        };
        if let Some(&(x, y)) = hit {
            self.select(x, y);
        }
    }

    fn replace(&mut self, all: bool) {
        self.refresh_hits();
        let Some(f) = &self.find else { return };
        let Some(re) = f.pattern() else { return };
        let to = f.rep.text().to_owned();
        let is_regex = f.regex;
        let swap = |s: &str| if is_regex { re.replace(s, to.as_str()).into_owned() } else { to.clone() };
        if all {
            let spots: Vec<_> = f.hits.iter().map(|&(a, b)| (a, b, swap(&self.t.slice(a, b)))).collect();
            self.t.replace_many(&spots);
            return;
        }
        let (a, b) = self.t.sel();
        if f.hits.contains(&(a, b)) {
            let s = swap(&self.t.slice(a, b));
            self.t.insert(&s);
        }
        self.find_next(false);
    }

    // ---- teclas ----

    fn keys(&mut self, ui: &mut Ui, page: usize) {
        let before = (self.t.cur, self.t.anchor, self.t.version);
        if !ui.inp.text.is_empty() {
            let s = std::mem::take(&mut ui.inp.text);
            for c in s.chars() {
                self.t.type_char(c);
            }
        }
        if let Some(k) = ui.inp.key
            && self.key(k, page)
        {
            ui.inp.key = None;
        }
        if before != (self.t.cur, self.t.anchor, self.t.version) {
            self.follow = true;
        }
    }

    fn key(&mut self, k: Key, page: usize) -> bool {
        let (c, s, a) = (k.m.ctrl, k.m.shift, k.m.alt);
        let t = &mut self.t;
        match k.vk {
            vk::ENTER if !c && !a => t.newline(),
            vk::ENTER if c && !s => {
                let e = pos(t.cur.l, usize::MAX);
                t.set(e, false);
                t.newline();
            }
            vk::TAB if s && !c && !a => t.outdent(),
            vk::TAB if !c && !a => t.indent(),
            vk::UP | vk::DOWN if a && !c => {
                if s {
                    t.duplicate_lines();
                } else {
                    t.move_lines(k.vk == vk::DOWN);
                }
            }
            vk::UP | vk::DOWN if c && !a => {
                // Ctrl com setas rola sem mexer no cursor.
                self.sc.to += if k.vk == vk::UP { -24.0 } else { 24.0 };
                return true;
            }
            vk::UP | vk::DOWN if !a => self.vertical(if k.vk == vk::UP { -1 } else { 1 }, s),
            vk::PGUP | vk::PGDN if !a && !c => self.vertical(if k.vk == vk::PGUP { -(page as i32) } else { page as i32 }, s),
            vk::ESC if t.has_sel() => {
                let p = t.cur;
                t.set(p, false);
            }
            vk::SLASH if c => t.toggle_comment(self.lang.mark),
            _ if c && s && k.vk == u16::from(b'K') => t.delete_lines(),
            _ if c && s && k.vk == u16::from(b'D') => t.duplicate_lines(),
            _ if c && !s && k.vk == u16::from(b'L') => {
                let l = t.cur.l;
                t.select_line(l);
            }
            _ if c && !s && k.vk == u16::from(b'D') => {
                if t.has_sel() {
                    let q = t.sel_text();
                    if !q.contains('\n') {
                        self.next_same(&q);
                    }
                } else {
                    let p = t.cur;
                    t.select_word(p);
                }
            }
            _ => return edit_key(t, k, false),
        }
        true
    }

    /// Vai para a próxima ocorrência igual ao que está selecionado.
    fn next_same(&mut self, q: &str) {
        let from = self.t.sel().1;
        let n = self.t.lines.len();
        for i in 0..=n {
            let l = (from.l + i) % n;
            let c = if i == 0 { from.c } else { 0 };
            if let Some(x) = self.t.lines[l][c..].find(q) {
                self.select(pos(l, c + x), pos(l, c + x + q.len()));
                return;
            }
        }
    }

    fn vertical(&mut self, d: i32, keep: bool) {
        let row = self.row_of(self.t.cur) as i32;
        let r = self.row(row as usize);
        let col = self.t.cells(self.t.cur) - self.t.cells(pos(r.l as usize, r.a as usize));
        let goal = self.t.goal.unwrap_or(col);
        let to = row + d;
        let p = if to < 0 {
            pos(0, 0)
        } else if to >= self.row_count() as i32 {
            self.t.end()
        } else {
            let r = self.row(to as usize);
            let start = self.t.cells(pos(r.l as usize, r.a as usize));
            let c = self.t.at_cells(r.l as usize, (start + goal) as f32).clamp(r.a as usize, r.b as usize);
            pos(r.l as usize, c)
        };
        self.t.set(p, keep);
        self.t.goal = Some(goal);
    }

    // ---- linhas da tela ----

    fn row_count(&self) -> usize {
        if self.rows.is_empty() { self.t.lines.len() } else { self.rows.len() }
    }
    fn row(&self, i: usize) -> Row {
        if self.rows.is_empty() {
            let i = i.min(self.t.lines.len() - 1);
            return Row { l: i as u32, a: 0, b: self.t.lines[i].len() as u32 };
        }
        self.rows[i.min(self.rows.len() - 1)]
    }
    fn row_of(&self, p: Pos) -> usize {
        if self.rows.is_empty() {
            return p.l;
        }
        let i = self.rows.partition_point(|r| (r.l as usize, r.a as usize) <= (p.l, p.c));
        i.saturating_sub(1)
    }

    fn layout(&mut self, cols: i32) {
        let wrap = self.wrap && self.t.lines.len() < 30_000;
        let key = (self.t.version, if wrap { cols } else { 0 }, wrap);
        if key == self.rows_key {
            return;
        }
        self.rows_key = key;
        self.rows.clear();
        self.widest = 0;
        let tab = self.t.tab;
        if !wrap {
            self.widest = self.t.lines.iter().map(|l| if l.is_ascii() && !l.contains('\t') { l.len() } else { self::cells(l, tab) }).max().unwrap_or(0);
            return;
        }
        let max = cols.max(20) as usize;
        for (l, s) in self.t.lines.iter().enumerate() {
            let l = l as u32;
            if s.len() <= max && s.is_ascii() && !s.contains('\t') {
                self.rows.push(Row { l, a: 0, b: s.len() as u32 });
                continue;
            }
            let (mut a, mut col, mut space) = (0usize, 0usize, None);
            for (i, c) in s.char_indices() {
                let w = char_cells(c, col, tab);
                if col + w > max && i > a {
                    let cut = space.filter(|x| *x > a).unwrap_or(i);
                    self.rows.push(Row { l, a: a as u32, b: cut as u32 });
                    a = cut;
                    space = None;
                    col = self::cells(&s[a..i], tab);
                }
                col += w;
                if c == ' ' || c == '-' {
                    space = Some(i + c.len_utf8());
                }
            }
            self.rows.push(Row { l, a: a as u32, b: s.len() as u32 });
        }
    }

    /// Estado do realce no começo da linha `l`.
    fn state_at(&mut self, l: usize) -> State {
        let keep = self.t.touched.min(self.t.lines.len());
        if self.t.touched != usize::MAX {
            self.states.truncate(keep + 1);
            self.t.touched = usize::MAX;
        }
        if self.states.is_empty() {
            self.states.push(0);
        }
        let mut sp = Spans::new();
        while self.states.len() <= l {
            let i = self.states.len() - 1;
            let st = syntax::paint(self.lang, &self.t.lines[i], self.states[i], &mut sp);
            self.states.push(st);
        }
        self.states[l]
    }

    fn refresh_marks(&mut self) {
        let key = self.t.version << 16 ^ self.head_version;
        if key == self.marks_key {
            return;
        }
        self.marks_key = key;
        self.marks.clear();
        let Some(h) = &self.head else { return };
        // O último "" é só a quebra de linha do fim do arquivo.
        let n = self.t.lines.len() - usize::from(self.t.lines.last().is_some_and(String::is_empty));
        for c in changes(h, &self.t.lines[..n]) {
            if c.b0 == c.b1 {
                self.marks.push((c.b0 as u32, Mark::Gone));
            } else {
                let k = if c.a0 == c.a1 { Mark::Added } else { Mark::Changed };
                self.marks.extend((c.b0..c.b1).map(|l| (l as u32, k)));
            }
        }
    }

    // ---- desenho ----

    pub fn draw(&mut self, ui: &mut Ui, r: Rect, focused: bool, size: f32) -> Asked {
        ui.g.rect(r, ui.t.paper);
        match &mut self.body {
            Body::Text => {}
            Body::Picture { pic, size, fit } => {
                draw_picture(ui, r, &self.path, pic, size, fit);
                return if ui.pressed(r) { Asked::Focus } else { Asked::Nothing };
            }
            other => {
                let (a, b) = match other {
                    Body::Binary(n) => ("Este arquivo não é texto".to_owned(), human(*n)),
                    Body::Big(n) => ("Arquivo grande demais para abrir aqui".to_owned(), human(*n)),
                    Body::Missing(m) => (m.clone(), String::new()),
                    _ => return Asked::Nothing,
                };
                let c = r.centered(ui.s(420), ui.s(60));
                let st = ui.st(ui.t.muted);
                ui.text_in(Rect { h: ui.s(24), ..c }, &a, st, Align::Center);
                let st = ui.small(ui.t.faint);
                ui.text_in(Rect { y: c.y + ui.s(24), h: ui.s(20), ..c }, &b, st, Align::Center);
                return if ui.pressed(r) { Asked::Focus } else { Asked::Nothing };
            }
        }

        let px = size * ui.k;
        let (asc, desc, col) = ui.g.fonts.mono_metrics(px);
        let cw = col.round().max(1.0) as i32;
        let lh = (px * 1.55).round() as i32;
        let base = ((lh as f32 - asc - desc) / 2.0 + asc).round() as i32;
        let digits = self.t.lines.len().to_string().len().max(3) as i32;
        let gutter = ui.s(14) + digits * cw + ui.s(16);
        let mut area = Rect::new(r.x + gutter, r.y, r.w - gutter - ui.s(12), r.h);

        // A busca fica por cima, no canto; as teclas dela vêm antes.
        let mut asked = Asked::Nothing;
        if let Some(a) = self.find_bar(ui, r, focused) {
            asked = a;
        }
        let find_focus = self.find.as_ref().is_some_and(|f| f.at < 2);
        self.layout(area.w / cw);
        let page = (r.h / lh).max(2) as usize - 1;
        if focused && !find_focus {
            self.keys(ui, page);
            self.layout(area.w / cw);
        }
        self.refresh_marks();
        self.refresh_hits();
        self.clashes();

        let content = self.row_count() as i32 * lh + (r.h - lh * 3).max(0);
        if self.center || self.follow {
            let row = self.row_of(self.t.cur) as f32;
            let lh = lh as f32;
            if self.center {
                let y = row * lh;
                if y < self.sc.to + lh || y + lh * 2.0 > self.sc.to + r.h as f32 {
                    self.sc.jump((y - r.h as f32 * 0.4).max(0.0));
                }
            } else {
                self.sc.reveal(row * lh - lh, (row + 2.0) * lh, r.h as f32);
            }
            let x = (self.t.cells(self.t.cur) as i32 * cw) as f32;
            if self.rows.is_empty() {
                self.hs.reveal(x - (cw * 4) as f32, x + (cw * 6) as f32, area.w as f32);
            }
            self.center = false;
            self.follow = false;
        }
        if ui.inp.mods.shift && ui.over(r) && ui.inp.wheel != 0.0 {
            ui.inp.hwheel -= ui.inp.wheel;
            ui.inp.wheel = 0.0;
        }
        if ui.over(r) && ui.inp.hwheel != 0.0 {
            self.hs.to += ui.inp.hwheel * 60.0;
            ui.inp.hwheel = 0.0;
        }
        let top = ui.scroll(&mut self.sc, r, content);
        let wide = if self.rows.is_empty() { ((self.widest as i32 + 4) * cw - area.w).max(0) } else { 0 };
        let left = ui.glide(&mut self.hs, wide as f32);

        self.mouse(ui, r, area, cw, lh, top, left, &mut asked);

        let first = (top / lh) as usize;
        let shown = (r.h / lh) as usize + 2;
        let (sa, sb) = self.t.sel();
        let has_sel = self.t.has_sel();
        let t = ui.t.clone();
        let mut spans = Spans::new();
        let mut painted: Option<u32> = None;
        ui.g.push_clip(r);
        let pair = if focused && !has_sel { self.pair() } else { None };
        for i in first..(first + shown).min(self.row_count()) {
            let row = self.row(i);
            let l = row.l as usize;
            let y = r.y + i as i32 * lh - top;
            if l == self.t.cur.l && !has_sel && focused {
                ui.g.rect(Rect::new(r.x, y, r.w, lh), t.line_now);
            }
            if let Some((n, p)) = self.part_of(l) {
                let k = &self.clashes[n];
                let c = match p {
                    Part::Up => with_alpha(t.accent, 26),
                    Part::Down => with_alpha(t.added, 30),
                    Part::Mark if l == k.top => with_alpha(t.accent, 66),
                    Part::Mark if l == k.end => with_alpha(t.added, 70),
                    Part::Before | Part::Mark => with_alpha(t.muted, 34),
                };
                ui.g.rect(Rect::new(r.x, y, r.w, lh), c);
            }
            // Número da linha e a marca do que mudou desde o último commit.
            if row.a == 0 {
                let c = if l == self.t.cur.l { t.gutter_now } else { t.gutter };
                let n = (l + 1).to_string();
                let x = r.x + gutter - ui.s(16) - n.len() as i32 * cw;
                ui.g.mono(x, y + base, cw, px, &n, c, false, false);
            }
            if let Ok(m) = self.marks.binary_search_by_key(&row.l, |m| m.0) {
                let (c, mr) = match self.marks[m].1 {
                    Mark::Added => (t.added, Rect::new(r.x, y, ui.s(3), lh)),
                    Mark::Changed => (t.modified, Rect::new(r.x, y, ui.s(3), lh)),
                    Mark::Gone => (t.deleted, Rect::new(r.x, y - ui.s(1), ui.s(8), ui.s(3))),
                };
                ui.g.rect(mr, c);
            }
        }
        area.x -= ui.s(2);
        area.w += ui.s(2);
        ui.g.push_clip(area);
        area.x += ui.s(2);
        let ox = area.x - left;
        // Lugar dos botões e das explicações de cada conflito à vista.
        let mut notes: Vec<(usize, usize, i32, i32)> = Vec::new();
        let on_hit = has_sel && self.find.as_ref().is_some_and(|f| f.hits.binary_search(&(sa, sb)).is_ok());
        for i in first..(first + shown).min(self.row_count()) {
            let row = self.row(i);
            let l = row.l as usize;
            let y = r.y + i as i32 * lh - top;
            let start = self.t.cells(pos(l, row.a as usize)) as i32;
            let x_of = |me: &Self, c: usize| ox + (me.t.cells(pos(l, c)) as i32 - start) * cw;
            // Guias de recuo.
            if row.a == 0 {
                let n = self.indent_of(l);
                let step = self.t.tab.max(1);
                for g in (step..n).step_by(step) {
                    ui.g.rect(Rect::new(ox + g as i32 * cw, y, 1, lh), t.guide);
                }
            }
            if let Some(f) = &self.find {
                let from = f.hits.partition_point(|h| h.1 <= pos(l, row.a as usize));
                for h in f.hits[from..].iter().take_while(|h| h.0.l == l && h.0.c < row.b as usize) {
                    let (a, b) = (x_of(self, h.0.c.max(row.a as usize)), x_of(self, h.1.c.min(row.b as usize)));
                    let now = on_hit && (h.0, h.1) == (sa, sb);
                    let hit = Rect::new(a, y + 1, b - a, lh - 2);
                    if now {
                        ui.g.round_border(hit, ui.s(2), t.find_now, with_alpha(t.find_now, 255), 1);
                    } else {
                        ui.g.round(hit, ui.s(2), t.find);
                    }
                }
            }
            if has_sel && !on_hit && sa.l <= l && sb.l >= l && (sa, sb) != (pos(l, row.b as usize), pos(l, row.b as usize)) {
                let a = if sa.l < l { row.a as usize } else { sa.c.clamp(row.a as usize, row.b as usize) };
                let b = if sb.l > l { row.b as usize } else { sb.c.clamp(row.a as usize, row.b as usize) };
                let (xa, mut xb) = (x_of(self, a), x_of(self, b));
                if sb.l > l && row.b as usize == self.t.lines[l].len() {
                    xb += cw / 2;
                }
                if xb > xa {
                    ui.g.rect(Rect::new(xa, y, xb - xa, lh), t.selection);
                }
            }
            if let Some(p) = pair {
                for q in [p.0, p.1] {
                    if q.l == l && (row.a as usize..row.b as usize).contains(&q.c) {
                        ui.g.round_border(Rect::new(x_of(self, q.c), y + 1, cw, lh - 2), ui.s(2), with_alpha(t.accent, 40), with_alpha(t.accent, 150), 1);
                    }
                }
            }
            if painted != Some(row.l) {
                let st = self.state_at(l);
                syntax::paint(self.lang, &self.t.lines[l], st, &mut spans);
                painted = Some(row.l);
            }
            let part = self.part_of(l);
            let solid = part.filter(|p| p.1 == Part::Mark).map(|_| t.muted);
            draw_spans(ui, &self.t.lines[l], (row.a as usize, row.b as usize), &spans, ox, y + base, cw, px, self.t.tab, solid);
            if let Some((n, Part::Mark)) = part
                && row.a == 0
                && l != self.clashes[n].end
            {
                notes.push((n, l, y, x_of(self, row.b as usize) + ui.s(20)));
            }
        }

        // Cursor de texto.
        let cur = self.t.cur;
        if focused && !find_focus {
            let i = self.row_of(cur);
            let row = self.row(i);
            let start = self.t.cells(pos(cur.l, row.a as usize)) as i32;
            let x = ox + (self.t.cells(cur) as i32 - start) * cw;
            let y = r.y + i as i32 * lh - top;
            let c = Rect::new(x - ui.s(1), y + ui.s(2), ui.s(2).max(1), lh - ui.s(4));
            if y >= r.y - lh && y < r.bottom() {
                ui.caret = Some(c);
            }
            if ui.blink() {
                ui.g.rect(c, t.accent);
            }
        }
        ui.g.pop_clip();
        for (n, l, y, x) in notes {
            if let Some(k) = self.clash_note(ui, r, n, l, y, x, lh) {
                self.resolve(Some(n), k);
                asked = Asked::Focus;
                ui.again = true;
                break;
            }
        }

        // Barra de rolagem, com as mudanças e os achados marcados nela.
        let track = Rect::new(r.right() - ui.s(10), r.y, ui.s(10), r.h);
        let total = self.row_count().max(1) as f32;
        let place = |l: u32| {
            track.y
                + (self.row_of(pos(l as usize, 0)) as f32 / total
                    * (r.h * r.h.min(content) / content.max(1)).max(r.h * (content - r.h + lh * 3).max(1) / content.max(1)) as f32) as i32
        };
        let mut last = i32::MIN;
        for &(l, m) in self.marks.iter().take(4000) {
            let y = place(l);
            if y != last {
                last = y;
                let c = match m {
                    Mark::Added => t.added,
                    Mark::Changed => t.modified,
                    Mark::Gone => t.deleted,
                };
                ui.g.rect(Rect::new(track.right() - ui.s(3), y, ui.s(3), ui.s(2).max(2)), with_alpha(c, 190));
            }
        }
        for c in &self.clashes {
            ui.g.rect(Rect::new(track.x, place(c.top as u32), track.w, ui.s(3)), t.conflict);
        }
        if let Some(f) = &self.find {
            last = i32::MIN;
            for h in f.hits.iter().take(4000) {
                let y = place(h.0.l as u32);
                if y != last {
                    last = y;
                    ui.g.rect(Rect::new(track.x, y, ui.s(4), ui.s(2).max(2)), with_alpha(t.find_now, 230));
                }
            }
        }
        ui.scrollbar(0x00ed_1704, &mut self.sc, r, content);
        ui.g.pop_clip();
        asked
    }

    /// Na linha de cada marca do git: os botões que decidem, ou de quem é cada parte. Devolve o lado escolhido.
    #[allow(clippy::too_many_arguments)]
    fn clash_note(&self, ui: &mut Ui, r: Rect, n: usize, l: usize, y: i32, x: i32, lh: i32) -> Option<usize> {
        let c = self.clashes.get(n)?;
        let [up, down] = self.sides;
        if l != c.top {
            let s = if Some(l) == c.base { "como era antes de mudar".to_owned() } else { format!("em cima, {up}. Embaixo, {down}") };
            let st = ui.small(ui.t.text);
            ui.text_in(Rect::new(x, y, r.right() - x, lh), &s, st, Align::Left);
            return None;
        }
        let labels = [format!("Ficar com {up}"), format!("Ficar com {down}"), "Ficar com os dois".to_owned()];
        let widths: Vec<i32> = labels.iter().map(|s| ui.button_w(s, false, 12.0)).collect();
        let gap = ui.s(6);
        let total = widths.iter().sum::<i32>() + gap * 2;
        let mut b = Rect::new(x.min(r.right() - ui.s(16) - total).max(r.x + ui.s(4)), y + 1, total, lh - 2);
        ui.enter(b);
        let mut out = None;
        for (i, s) in labels.iter().enumerate() {
            if ui.button(b.cut_left(widths[i]), s, None, Look::Soft, true) {
                out = Some(i);
            }
            b.cut_left(gap);
        }
        ui.leave();
        out
    }

    fn indent_of(&self, l: usize) -> usize {
        let blank = |i: usize| self.t.lines[i].trim().is_empty();
        let own = |i: usize| {
            let s = &self.t.lines[i];
            self::cells(&s[..s.len() - s.trim_start().len()], self.t.tab)
        };
        if !blank(l) {
            return own(l);
        }
        let n = self.t.lines.len();
        let up = (l.saturating_sub(40)..l).rev().find(|i| !blank(*i)).map_or(0, own);
        let down = (l + 1..(l + 40).min(n)).find(|i| !blank(*i)).map_or(0, own);
        up.min(down) + usize::from(up.min(down) > 0)
    }

    #[allow(clippy::too_many_arguments)]
    fn mouse(&mut self, ui: &mut Ui, r: Rect, area: Rect, cw: i32, lh: i32, top: i32, left: i32, asked: &mut Asked) {
        const ID: u64 = 0x00ed_1705;
        let zone = Rect { w: r.w - ui.s(12), ..r };
        if ui.over(zone) {
            ui.cursor = if ui.inp.mx < area.x - ui.s(4) { Cursor::Arrow } else { Cursor::Text };
        }
        let at = |me: &Self, mx: i32, my: i32| {
            let i = ((my - r.y + top).max(0) / lh) as usize;
            if i >= me.row_count() {
                return me.t.end();
            }
            let row = me.row(i);
            let start = me.t.cells(pos(row.l as usize, row.a as usize)) as f32;
            let want = start + (mx - area.x + left) as f32 / cw as f32;
            pos(row.l as usize, me.t.at_cells(row.l as usize, want).clamp(row.a as usize, row.b as usize))
        };
        let (mx, my) = (ui.inp.mx, ui.inp.my);
        if ui.pressed(zone) {
            *asked = Asked::Focus;
            if let Some(f) = &mut self.find {
                f.at = 2;
            }
            let p = at(self, mx, my);
            if mx < area.x - ui.s(4) {
                self.t.select_line(p.l);
            } else {
                match ui.inp.clicks {
                    2 => self.t.select_word(p),
                    3.. => self.t.select_line(p.l),
                    _ => {
                        self.t.set(p, ui.inp.mods.shift);
                        ui.drag = ID;
                    }
                }
            }
        } else if ui.drag == ID && ui.inp.down[LEFT] {
            let p = at(self, mx, my);
            if p != self.t.cur {
                self.t.set(p, true);
            }
            let d = if my < r.y { my - r.y } else { (my - r.bottom()).max(0) };
            if d != 0 {
                self.sc.jump((self.sc.pos + d as f32 * 0.6).max(0.0));
                ui.wake_at(ui.now + Duration::from_millis(16));
            }
        }
        if ui.inp.pressed[RIGHT] && ui.over(zone) {
            let p = at(self, mx, my);
            let (a, b) = self.t.sel();
            if !(self.t.has_sel() && p >= a && p <= b) {
                self.t.set(p, false);
            }
            if let Some(f) = &mut self.find {
                f.at = 2;
            }
            *asked = Asked::Menu;
        }
    }

    /// O par do parêntese encostado no cursor.
    fn pair(&self) -> Option<(Pos, Pos)> {
        let p = self.t.cur;
        let s = &self.t.lines[p.l];
        let after = s[p.c..].chars().next().filter(|c| "()[]{}".contains(*c)).map(|c| (p, c));
        let before = s[..p.c].chars().next_back().filter(|c| "()[]{}".contains(*c)).map(|c| (pos(p.l, p.c - 1), c));
        let (at, c) = after.or(before)?;
        let i = "([{)]}".find(c)?;
        let other = "([{)]}".as_bytes()[(i + 3) % 6];
        let c = c as u8;
        let mut depth = 0;
        if i < 3 {
            for (l, line) in self.t.lines.iter().enumerate().skip(at.l).take(3000) {
                let from = if l == at.l { at.c } else { 0 };
                for (k, b) in line.bytes().enumerate().skip(from) {
                    if b == c {
                        depth += 1;
                    } else if b == other {
                        depth -= 1;
                        if depth == 0 {
                            return Some((at, pos(l, k)));
                        }
                    }
                }
            }
        } else {
            for l in (at.l.saturating_sub(3000)..=at.l).rev() {
                let b = self.t.lines[l].as_bytes();
                let to = if l == at.l { at.c + 1 } else { b.len() };
                for k in (0..to).rev() {
                    if b[k] == c {
                        depth += 1;
                    } else if b[k] == other {
                        depth -= 1;
                        if depth == 0 {
                            return Some((at, pos(l, k)));
                        }
                    }
                }
            }
        }
        None
    }

    fn find_bar(&mut self, ui: &mut Ui, r: Rect, focused: bool) -> Option<Asked> {
        self.find.as_ref()?;
        let mut asked = None;
        if focused && self.find.as_ref().is_some_and(|f| f.at < 2) {
            if ui.inp.plain(vk::ENTER) {
                if self.find.as_ref().is_some_and(|f| f.at == 1) {
                    self.replace(false);
                } else {
                    self.find_next(false);
                }
            } else if ui.inp.take(vk::ENTER, false, true, false) {
                self.find_next(true);
            } else if ui.inp.take(vk::ENTER, true, false, true) {
                self.replace(true);
            } else if ui.inp.plain(vk::TAB) || ui.inp.take(vk::TAB, false, true, false) {
                let f = self.find.as_mut()?;
                f.at = u8::from(f.at == 0 && f.replacing);
            }
        }
        if focused && ui.inp.plain(vk::ESC) {
            if self.t.has_sel() || self.find.as_ref().is_some_and(|f| f.at < 2) {
                self.find = None;
                return Some(Asked::Focus);
            }
            ui.inp.key = None;
            self.find = None;
            return None;
        }
        self.refresh_hits();
        let sel = self.t.sel();
        let f = self.find.as_mut()?;
        let rows = if f.replacing { 2 } else { 1 };
        let (w, h) = (ui.s(430).min(r.w - ui.s(30)), ui.s(10 + 32 * rows));
        let b = Rect::new(r.right() - w - ui.s(18), r.y + ui.s(8), w, h);
        ui.enter(b);
        ui.panel_box(b, ui.s(6));
        let mut line = Rect::new(b.x + ui.s(6), b.y + ui.s(5), b.w - ui.s(12), ui.s(32));
        let mut row = line.cut_top(ui.s(32));
        if ui.icon_btn(
            row.cut_left(ui.s(24)).centered(ui.s(22), ui.s(22)),
            if f.replacing { icon::I_CHEVRON_DOWN } else { icon::I_CHEVRON_RIGHT },
            false,
            "Trocar por",
            "Ctrl+H",
        ) {
            f.replacing = !f.replacing;
            f.at = 0;
        }
        let close = ui.icon_btn(row.cut_right(ui.s(26)).centered(ui.s(24), ui.s(24)), icon::I_X, false, "Fechar", "Esc");
        let next = ui.icon_btn(row.cut_right(ui.s(26)).centered(ui.s(24), ui.s(24)), icon::I_ARROW_DOWN, false, "Próximo", "Enter");
        let prev = ui.icon_btn(row.cut_right(ui.s(26)).centered(ui.s(24), ui.s(24)), icon::I_ARROW_UP, false, "Anterior", "Shift+Enter");
        let n = f.hits.len();
        let now = f.hits.iter().position(|x| *x == sel).map_or(0, |i| i + 1);
        let label = if f.bad {
            "inválido".into()
        } else if n == 0 {
            "nada".into()
        } else if now > 0 {
            format!("{now} de {n}")
        } else {
            n.to_string()
        };
        let c = if f.bad || n == 0 && !f.q.is_empty() { ui.t.error } else { ui.t.muted };
        let st = ui.small(c);
        ui.text_in(row.cut_right(ui.s(68)), if f.q.is_empty() { "" } else { &label }, st, Align::Center);
        let mut boxed = row.centered(row.w - ui.s(4), ui.s(26));
        let border = if focused && f.at == 0 { ui.t.accent } else { ui.t.border };
        ui.g.round_border(boxed, ui.s(4), ui.t.paper, border, 1);
        let mut flag = |ui: &mut Ui, on: &mut bool, i, tip: &str| {
            let b = boxed.cut_right(ui.s(24)).centered(ui.s(20), ui.s(20));
            if ui.icon_btn(b, i, *on, tip, "") {
                *on = !*on;
            }
        };
        flag(ui, &mut f.regex, icon::I_REGEX, "Expressão regular");
        flag(ui, &mut f.word, icon::I_WHOLE_WORD, "Palavra inteira");
        flag(ui, &mut f.case, icon::I_CASE_SENSITIVE, "Diferenciar maiúsculas");
        let was = f.q.text().to_owned();
        if ui.field(boxed.inset(ui.s(8), ui.s(3)), &mut f.q, focused && f.at == 0, "Procurar neste arquivo", 14.0) {
            f.at = 0;
            asked = Some(Asked::Focus);
        }
        let typed = was != f.q.text();
        let (mut one, mut all) = (false, false);
        if f.replacing {
            let mut row = line.cut_top(ui.s(32));
            row.cut_left(ui.s(24));
            let wa = ui.button_w("Trocar todos", false, 12.0);
            all = ui.button(row.cut_right(wa).centered(wa, ui.s(24)), "Trocar todos", None, crate::ui::Look::Ghost, n > 0);
            let w1 = ui.button_w("Trocar", false, 12.0);
            one = ui.button(row.cut_right(w1).centered(w1, ui.s(24)), "Trocar", None, crate::ui::Look::Ghost, n > 0);
            let b2 = row.centered(row.w - ui.s(4), ui.s(26));
            let border = if focused && f.at == 1 { ui.t.accent } else { ui.t.border };
            ui.g.round_border(b2, ui.s(4), ui.t.paper, border, 1);
            if ui.field(b2.inset(ui.s(8), ui.s(3)), &mut f.rep, focused && f.at == 1, "Trocar por", 14.0) {
                f.at = 1;
                asked = Some(Asked::Focus);
            }
        }
        ui.leave();
        if typed {
            // Digitando: já mostra o primeiro achado a partir do cursor.
            let a = self.t.sel().0;
            self.t.set(a, false);
            self.find_next(false);
        }
        if next || prev {
            self.find_next(prev);
        }
        if one || all {
            self.replace(all);
        }
        if close {
            self.find = None;
            asked = Some(Asked::Focus);
        }
        asked
    }
}

fn draw_picture(ui: &mut Ui, r: Rect, path: &Path, pic: &mut Option<Rc<Picture>>, size: &mut (u32, u32), fit: &mut (i32, i32)) {
    let room = (r.w - ui.s(60), r.h - ui.s(90));
    if *fit != room && room.0 > 20 && room.1 > 20 {
        *fit = room;
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        (path, room, stamp(path)).hash(&mut h);
        *pic = sys::load_picture(path, room.0 as u32, room.1 as u32, h.finish()).ok().map(|(p, s)| {
            *size = s;
            Rc::new(p)
        });
    }
    let Some(p) = pic else {
        let st = ui.st(ui.t.muted);
        ui.text_in(r, "Não consegui mostrar esta imagem", st, Align::Center);
        return;
    };
    let b = Rect { h: r.h - ui.s(30), ..r }.centered(p.w, p.h);
    // Xadrez por baixo, para a parte transparente aparecer.
    let q = ui.s(8);
    ui.g.push_clip(b);
    ui.g.rect(b, ui.t.panel);
    for j in 0..=b.h / q {
        for i in (j % 2..=b.w / q).step_by(2) {
            ui.g.rect(Rect::new(b.x + i * q, b.y + j * q, q, q), ui.t.hover);
        }
    }
    ui.g.picture(b.x, b.y, p);
    ui.g.pop_clip();
    let st = ui.small(ui.t.muted);
    let len = stamp(path).map_or(0, |s| s.1);
    let label = format!("{} × {}   {}", size.0, size.1, human(len));
    ui.text_in(Rect::new(r.x, r.bottom() - ui.s(34), r.w, ui.s(24)), &label, st, Align::Center);
}

pub fn human(n: u64) -> String {
    let f = n as f64;
    let s = if n < 1024 {
        return format!("{n} bytes");
    } else if n < 1 << 20 {
        format!("{:.1} KB", f / 1024.0)
    } else if n < 1 << 30 {
        format!("{:.1} MB", f / 1_048_576.0)
    } else {
        format!("{:.1} GB", f / 1_073_741_824.0)
    };
    s.replace('.', ",")
}

fn cells(s: &str, tab: usize) -> usize {
    s.chars().fold(0, |col, c| col + char_cells(c, col, tab))
}

/// Escreve o pedaço `a..b` de uma linha com as cores já calculadas. `solid` força uma cor só.
#[allow(clippy::too_many_arguments)]
pub fn draw_spans(ui: &mut Ui, s: &str, (a, b): (usize, usize), spans: &Spans, x: i32, base: i32, cw: i32, px: f32, tab: usize, solid: Option<Color>) {
    let lead = if a == 0 { 0 } else { cells(&s[..a], tab) };
    let mut col = lead;
    let clip = ui.g.clip();
    let mut i = spans.iter().position(|p| p.0 as usize > a).unwrap_or(spans.len()).saturating_sub(1);
    let mut at = a;
    while at < b {
        let kind = spans.get(i).map_or(Tok::Plain, |p| if p.0 as usize <= at { p.1 } else { Tok::Plain });
        let next = if spans.get(i).is_some_and(|p| p.0 as usize > at) { spans[i].0 } else { spans.get(i + 1).map_or(u32::MAX, |p| p.0) };
        let end = (next as usize).min(b);
        if spans.get(i).is_some_and(|p| p.0 as usize <= at) {
            i += 1;
        }
        let color = solid.unwrap_or_else(|| kind.color(&ui.t));
        let (bold, italic) = (matches!(kind, Tok::Bold | Tok::Title), matches!(kind, Tok::Italic));
        for (n, piece) in s[at..end].split('\t').enumerate() {
            if n > 0 {
                col += tab - col % tab;
            }
            if piece.is_empty() {
                continue;
            }
            let px_x = x + (col - lead) as i32 * cw;
            if px_x > clip.right() {
                return;
            }
            // Linha comprida: manda só o que aparece.
            if piece.len() > 600 && piece.is_ascii() {
                let skip = ((clip.x - px_x) / cw - 1).clamp(0, piece.len() as i32) as usize;
                let take = (clip.w / cw + 4) as usize;
                let part = &piece[skip..(skip + take).min(piece.len())];
                ui.g.mono(px_x + skip as i32 * cw, base, cw, px, part, color, bold, italic);
            } else {
                ui.g.mono(px_x, base, cw, px, piece, color, bold, italic);
            }
            col += if piece.is_ascii() { piece.len() } else { cells(piece, tab) };
        }
        at = end;
    }
}

// ---- comparação de linhas ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delta {
    pub a0: usize,
    pub a1: usize,
    pub b0: usize,
    pub b1: usize,
}

/// Que linhas mudaram de `a` para `b` (algoritmo de Myers, com limite para arquivo muito diferente).
pub fn changes(a: &[String], b: &[String]) -> Vec<Delta> {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (x, y) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let (n, m) = (x.len() as i32, y.len() as i32);
    if n == 0 && m == 0 {
        return Vec::new();
    }
    let whole = vec![Delta { a0: pre, a1: a.len() - suf, b0: pre, b1: b.len() - suf }];
    if n == 0 || m == 0 {
        return whole;
    }
    let limit = (n + m).min(1200);
    let off = limit + 1;
    let mut v = vec![0i32; (2 * limit + 3) as usize];
    let mut trace: Vec<Vec<i32>> = Vec::new();
    let mut found = false;
    'outer: for d in 0..=limit {
        trace.push(v[(off - d - 1) as usize..=(off + d + 1) as usize].to_vec());
        for k in (-d..=d).step_by(2) {
            let i = (off + k) as usize;
            let mut p = if k == -d || k != d && v[i - 1] < v[i + 1] { v[i + 1] } else { v[i - 1] + 1 };
            while p < n && p - k < m && x[p as usize] == y[(p - k) as usize] {
                p += 1;
            }
            v[i] = p;
            if p >= n && p - k >= m {
                found = true;
                break 'outer;
            }
        }
    }
    if !found {
        return whole;
    }
    // Volta pelo caminho juntando o que é vizinho.
    let mut out: Vec<Delta> = Vec::new();
    let (mut px, mut py) = (n, m);
    for d in (1..trace.len() as i32).rev() {
        let t = &trace[d as usize];
        let at = |k: i32| t[(k + d + 1) as usize];
        let k = px - py;
        let down = k == -d || k != d && at(k - 1) < at(k + 1);
        let pk = if down { k + 1 } else { k - 1 };
        let sx = at(pk);
        let sy = sx - pk;
        let (ex, ey) = if down { (sx, sy + 1) } else { (sx + 1, sy) };
        let (a0, a1, b0, b1) = (pre + sx as usize, pre + ex as usize, pre + sy as usize, pre + ey as usize);
        match out.last_mut() {
            Some(l) if l.a0 == a1 && l.b0 == b1 => {
                l.a0 = a0;
                l.b0 = b0;
            }
            _ => out.push(Delta { a0, a1, b0, b1 }),
        }
        (px, py) = (sx, sy);
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split(' ').filter(|s| !s.is_empty()).map(str::to_owned).collect()
    }

    #[test]
    fn compara_linhas() {
        assert!(changes(&v("a b c"), &v("a b c")).is_empty());
        assert_eq!(changes(&v("a b c"), &v("a X c")), vec![Delta { a0: 1, a1: 2, b0: 1, b1: 2 }]);
        assert_eq!(changes(&v("a b c"), &v("a c")), vec![Delta { a0: 1, a1: 2, b0: 1, b1: 1 }]);
        assert_eq!(changes(&v("a c"), &v("a b c d")), vec![Delta { a0: 1, a1: 1, b0: 1, b1: 2 }, Delta { a0: 2, a1: 2, b0: 3, b1: 4 }]);
    }

    /// Aplicar as mudanças achadas tem de reconstruir o outro lado, sempre.
    #[test]
    fn comparacao_reconstroi() {
        let mut seed = 3u64;
        let mut rnd = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        for _ in 0..400 {
            let a: Vec<String> = (0..rnd(30)).map(|_| rnd(6).to_string()).collect();
            let b: Vec<String> = (0..rnd(30)).map(|_| rnd(6).to_string()).collect();
            let mut out = Vec::new();
            let mut at = 0;
            for c in changes(&a, &b) {
                out.extend_from_slice(&a[at..c.a0]);
                assert_eq!(out.len(), c.b0);
                out.extend_from_slice(&b[c.b0..c.b1]);
                at = c.a1;
            }
            out.extend_from_slice(&a[at..]);
            assert_eq!(out, b, "de {a:?}");
        }
    }

    #[test]
    fn formatos_de_texto_vao_e_voltam() {
        for (b, enc) in [
            ("ação".as_bytes().to_vec(), Enc::Utf8),
            (vec![0xef, 0xbb, 0xbf, b'a'], Enc::Utf8Bom),
            (vec![b'a', 0xe7, 0xe3, b'o', b' ', 0x80, 0x93], Enc::Ansi),
            (vec![0xff, 0xfe, b'a', 0, 0xe7, 0], Enc::Utf16Le),
            (vec![0xfe, 0xff, 0, b'a'], Enc::Utf16Be),
        ] {
            let (s, e) = decode(&b).unwrap();
            assert_eq!(e, enc);
            assert_eq!(encode(&s, e).0, b);
        }
        assert_eq!(decode(&[b'a', 0xe7, 0xe3, b'o']).unwrap().0, "ação");
        assert!(decode(&[1, 0, 2, 3]).is_none());
        assert_eq!(encode("ação 😀", Enc::Ansi).1, Enc::Utf8, "não perde letra: muda de formato");
    }

    #[test]
    fn quebra_de_linha_na_tela_nao_perde_nada() {
        let mut e = Editor::open(Path::new("nao-existe.md"));
        e.t.load("uma linha bem comprida que precisa quebrar em varias partes para caber\n\ncurta\npalavragrandedemaisparacaberemumalinhaso");
        e.wrap = true;
        e.layout(20);
        for (l, s) in e.t.lines.iter().enumerate() {
            let parts: String = e.rows.iter().filter(|r| r.l as usize == l).map(|r| &s[r.a as usize..r.b as usize]).collect();
            assert_eq!(&parts, s);
        }
        assert!(e.rows.iter().all(|r| r.b - r.a <= 21));
        assert_eq!(e.row_of(pos(1, 0)), e.rows.iter().position(|r| r.l == 1).unwrap());
    }

    #[test]
    fn salvar_mantem_formato_e_percebe_mudanca_de_fora() {
        let d = std::env::temp_dir().join(format!("turbo-editor-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("a.txt");
        std::fs::write(&f, [b"um\r\na\xe7\xe3o\r\n".as_slice()].concat()).unwrap();
        let mut e = Editor::open(&f);
        assert!(e.crlf && e.enc == Enc::Ansi);
        assert_eq!(e.t.lines, ["um", "ação", ""]);
        e.t.insert("x");
        assert!(e.dirty());
        e.save().unwrap();
        assert!(!e.dirty());
        assert_eq!(std::fs::read(&f).unwrap(), b"xum\r\na\xe7\xe3o\r\n");
        assert!(!e.check_disk());
        std::fs::write(&f, "novo de fora\n").unwrap();
        assert!(e.check_disk());
        assert_eq!(e.t.lines[0], "novo de fora");
        e.t.insert("y");
        std::fs::write(&f, "outra vez de fora\n").unwrap();
        assert!(e.check_disk() && e.conflict, "com mudança aqui e lá, não joga nada fora");
        assert!(e.t.lines[0].contains('y'));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn conflito_se_resolve_e_volta() {
        let raw = "a\n<<<<<<< HEAD\nmeu 1\nmeu 2\n=======\ndele\n>>>>>>> origin/main\nb\n<<<<<<< HEAD\n||||||| antes\nvelho\n=======\nnovo\n>>>>>>> x";
        let mut e = Editor::open(Path::new("x.rs"));
        e.t.load(raw);
        assert_eq!(e.clashes(), 2);
        assert_eq!(e.clashes[1], Clash { top: 8, base: Some(9), mid: 11, end: 13 });
        let parts: Vec<_> = (0..14).map(|l| e.part_of(l).map(|p| p.1)).collect();
        use Part::{Before, Down, Mark, Up};
        assert_eq!(
            parts,
            [
                None,
                Some(Mark),
                Some(Up),
                Some(Up),
                Some(Mark),
                Some(Down),
                Some(Mark),
                None,
                Some(Mark),
                Some(Mark),
                Some(Before),
                Some(Mark),
                Some(Down),
                Some(Mark)
            ]
        );
        e.resolve(Some(0), 0);
        assert_eq!(e.t.lines[..4], ["a", "meu 1", "meu 2", "b"]);
        assert_eq!((e.clashes(), e.t.cur.l), (1, 4), "o cursor já vai para o que falta");
        e.resolve(Some(0), 0);
        assert_eq!(e.t.text(), "a\nmeu 1\nmeu 2\nb\n", "o meu lado estava vazio");
        assert!(e.clashes() == 0 && e.had_clash);
        e.t.undo();
        e.t.undo();
        assert_eq!(e.t.text(), raw);
        e.resolve(None, 2);
        assert_eq!(e.t.text(), "a\nmeu 1\nmeu 2\ndele\nb\nnovo");
        e.t.undo();
        e.resolve(None, 1);
        assert_eq!(e.t.text(), "a\ndele\nb\nnovo");
        // Marca pela metade não é conflito, e título de Markdown também não.
        e.t.load("Título\n=======\n<<<<<<< a\nx\n>>>>>>> b\n<<<<<<<<\n");
        assert_eq!(e.clashes(), 0);
    }

    #[test]
    fn procurar_e_trocar() {
        let mut e = Editor::open(Path::new("x.rs"));
        e.t.load("um dois um\nUM tres");
        e.find = Some(Find::default());
        e.find.as_mut().unwrap().q.set("um");
        e.refresh_hits();
        assert_eq!(e.find.as_ref().unwrap().hits.len(), 3);
        e.find.as_mut().unwrap().case = true;
        e.refresh_hits();
        assert_eq!(e.find.as_ref().unwrap().hits.len(), 2);
        e.find.as_mut().unwrap().rep.set("1");
        e.replace(true);
        assert_eq!(e.t.text(), "1 dois 1\nUM tres");
        e.t.undo();
        assert_eq!(e.t.text(), "um dois um\nUM tres");
    }
}
