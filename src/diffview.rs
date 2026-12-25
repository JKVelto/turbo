//! Tela de diferenças: o que mudou desde o último commit, ou o conteúdo de um commit.

use crate::editor::draw_spans;
use crate::font::Font;
use crate::geom::{Rect, with_alpha};
use crate::git::{self, Commit, FileDiff, Line, Place, Side, Staged, Status};
use crate::icon;
use crate::pop::Acts;
use crate::syntax::{self, Lang, Spans, State};
use crate::ui::{Align, Check, Look, Scroll, Style, Ui, vk};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// Tudo o que ainda não virou commit.
    Work,
    Commit(String),
    Stash(String),
}

pub struct Loaded {
    pub files: Vec<File>,
    pub info: Option<Info>,
}

pub struct Info {
    pub commit: Commit,
    pub body: String,
}

pub struct File {
    pub d: FileDiff,
    lang: &'static Lang,
    /// Estado do realce no começo de cada linha de cada trecho.
    states: Vec<Vec<State>>,
    pub hunks_staged: Vec<bool>,
}

impl File {
    fn new(d: FileDiff, cached: Option<&FileDiff>) -> Self {
        let name = d.path.rsplit('/').next().unwrap_or("");
        let lang = syntax::for_path(name);
        let mut sp = Spans::new();
        let states = d
            .hunks
            .iter()
            .map(|h| {
                let (mut old, mut new) = (0, 0);
                h.lines
                    .iter()
                    .map(|l| {
                        let st = if l.side == Side::Del { old } else { new };
                        let after = syntax::paint(lang, &l.text, st, &mut sp);
                        if l.side != Side::Add {
                            old = after;
                        }
                        if l.side != Side::Del {
                            new = after;
                        }
                        st
                    })
                    .collect()
            })
            .collect();
        let hunks_staged = d.hunks.iter().map(|h| cached.is_some_and(|c| c.hunks.iter().any(|x| x.old == h.old && x.lines == h.lines))).collect();
        Self { d, lang, states, hunks_staged }
    }

    /// Nasceu ou sumiu inteiro: não há com o que comparar, então ocupa a largura toda.
    fn whole(&self) -> bool {
        self.d.from.is_none() && matches!(self.d.mark, 'A' | 'D')
    }
}

/// Lê as diferenças em segundo plano.
pub fn load(p: &Place, what: &What, st: &Status) -> git::Res<Loaded> {
    match what {
        What::Work => {
            let files = git::diff_work(p, st, None)?;
            let cached = if st.staged() > 0 { git::diff_cached(p, st).unwrap_or_default() } else { Vec::new() };
            let mut files: Vec<File> = files
                .into_iter()
                .map(|d| {
                    let c = cached.iter().find(|c| c.path == d.path);
                    File::new(d, c)
                })
                .collect();
            // Na mesma ordem do painel ao lado.
            let place: HashMap<&str, (u8, usize)> = st.files.iter().enumerate().map(|(i, f)| (f.path.as_str(), (crate::side::section(f.kind), i))).collect();
            files.sort_by_key(|f| place.get(f.d.path.as_str()).copied().unwrap_or((9, 0)));
            Ok(Loaded { files, info: None })
        }
        What::Commit(id) | What::Stash(id) => {
            let c = if matches!(what, What::Stash(_)) { git::show_stash(p, id)? } else { git::show(p, id)? };
            let files = c.files.into_iter().map(|d| File::new(d, None)).collect();
            Ok(Loaded { files, info: Some(Info { commit: c.commit, body: c.body }) })
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Info,
    File,
    Hunk(u32),
    /// Uma linha de cada lado (índices dentro do trecho).
    Pair(u32, Option<u32>, Option<u32>),
    Line(u32, u32),
    Note,
    Gap,
}

#[derive(Clone, Copy, Debug)]
struct Row {
    kind: Kind,
    f: u32,
    y: i32,
    h: i32,
}

pub struct DiffView {
    pub what: What,
    pub title: String,
    pub files: Vec<File>,
    pub info: Option<Info>,
    pub loading: bool,
    pub fail: Option<String>,
    rows: Vec<Row>,
    key: Option<(bool, i32, i32)>,
    sc: Scroll,
    hs: Scroll,
    folded: HashSet<String>,
    /// Arquivo para onde rolar assim que os dados chegarem.
    want: Option<String>,
    /// Versão da situação que já foi lida.
    pub seen: u64,
    pub focused_file: Option<String>,
}

impl DiffView {
    pub fn new(what: What, title: impl Into<String>) -> Self {
        Self {
            what,
            title: title.into(),
            files: Vec::new(),
            info: None,
            loading: true,
            fail: None,
            rows: Vec::new(),
            key: None,
            sc: Scroll::default(),
            hs: Scroll::default(),
            folded: HashSet::new(),
            want: None,
            seen: 0,
            focused_file: None,
        }
    }

    pub fn set(&mut self, l: Loaded) {
        // Mantém o olho no mesmo lugar quando a lista é relida.
        let anchor = self.rows.iter().rev().find(|r| (r.y as f32) <= self.sc.to + 1.0).map(|r| {
            let path = self.files.get(r.f as usize).map(|f| f.d.path.clone()).unwrap_or_default();
            let start = self.rows.iter().find(|x| x.f == r.f && x.kind == Kind::File).map_or(0, |x| x.y);
            (path, self.sc.to - start as f32)
        });
        let first = self.files.is_empty();
        self.files = l.files;
        self.info = l.info;
        self.loading = false;
        self.fail = None;
        let old = self.key.take();
        if let Some((split, lh, k)) = old {
            self.layout(split, lh, k);
            if let Some((path, d)) = anchor.filter(|_| !first)
                && let Some(y) = self.file_y(&path)
            {
                self.sc.jump((y as f32 + d).max(0.0));
            }
        }
        if let Some(w) = self.want.take() {
            self.reveal(&w);
        }
    }

    fn file_y(&self, path: &str) -> Option<i32> {
        let i = self.files.iter().position(|f| f.d.path == path)? as u32;
        self.rows.iter().find(|r| r.f == i && r.kind == Kind::File).map(|r| r.y)
    }

    /// Rola até o arquivo.
    pub fn reveal(&mut self, path: &str) {
        self.focused_file = Some(path.to_owned());
        if self.folded.remove(path)
            && let Some((s, lh, k)) = self.key.take()
        {
            self.layout(s, lh, k);
        }
        match self.file_y(path) {
            Some(y) => self.sc.to = y as f32,
            None => self.want = Some(path.to_owned()),
        }
    }

    pub fn totals(&self) -> (u32, u32) {
        self.files.iter().fold((0, 0), |t, f| (t.0 + f.d.add, t.1 + f.d.del))
    }

    fn layout(&mut self, split: bool, lh: i32, unit: i32) {
        let key = (split, lh, unit);
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        self.rows.clear();
        let s = |v: i32| v * unit / 100;
        let mut y = 0;
        let mut push = |rows: &mut Vec<Row>, kind, f, h| {
            rows.push(Row { kind, f, y, h });
            y += h;
        };
        if let Some(i) = &self.info {
            let lines = i.body.lines().count() as i32;
            push(&mut self.rows, Kind::Info, 0, s(74) + if lines > 0 { lines * s(19) + s(10) } else { 0 });
        }
        for (n, f) in self.files.iter().enumerate() {
            let n = n as u32;
            push(&mut self.rows, Kind::File, n, s(36));
            if self.folded.contains(&f.d.path) {
                push(&mut self.rows, Kind::Gap, n, s(6));
                continue;
            }
            if f.d.binary || f.d.cut || f.d.hunks.is_empty() {
                push(&mut self.rows, Kind::Note, n, s(34));
            }
            let whole = f.whole();
            for (hn, h) in f.d.hunks.iter().enumerate() {
                let hn = hn as u32;
                if !whole {
                    push(&mut self.rows, Kind::Hunk(hn), n, s(26));
                }
                if !split || whole {
                    for i in 0..h.lines.len() as u32 {
                        push(&mut self.rows, Kind::Line(hn, i), n, lh);
                    }
                    continue;
                }
                // Põe lado a lado o que saiu e o que entrou no lugar.
                let mut i = 0;
                while i < h.lines.len() {
                    if h.lines[i].side == Side::Same {
                        push(&mut self.rows, Kind::Pair(hn, Some(i as u32), Some(i as u32)), n, lh);
                        i += 1;
                        continue;
                    }
                    let d0 = i;
                    while i < h.lines.len() && h.lines[i].side == Side::Del {
                        i += 1;
                    }
                    let a0 = i;
                    while i < h.lines.len() && h.lines[i].side == Side::Add {
                        i += 1;
                    }
                    let (dels, adds) = (a0 - d0, i - a0);
                    for k in 0..dels.max(adds) {
                        let l = (k < dels).then_some((d0 + k) as u32);
                        let r = (k < adds).then_some((a0 + k) as u32);
                        push(&mut self.rows, Kind::Pair(hn, l, r), n, lh);
                    }
                }
            }
            push(&mut self.rows, Kind::Gap, n, s(14));
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, acts: &mut Acts, r: Rect, focused: bool, split: bool, size: f32, st: Option<&Status>) {
        ui.g.rect(r, ui.t.paper);
        let mut r = r;
        let bar = r.cut_top(ui.s(36));
        self.toolbar(ui, acts, bar, split);
        if let Some(f) = &self.fail {
            let s = ui.st(ui.t.error);
            let f = f.clone();
            ui.text_in(r, &f, s, Align::Center);
            return;
        }
        if self.files.is_empty() && self.info.is_none() {
            let s = ui.st(ui.t.muted);
            if self.loading {
                ui.spinner(r.centered(ui.s(20), ui.s(20)), ui.t.muted);
            } else {
                ui.icon(Rect { h: r.h - ui.s(50), ..r }, icon::I_CIRCLE_CHECK, 28, ui.t.ok);
                ui.text_in(r, "Nada mudou desde o último commit", s, Align::Center);
            }
            return;
        }
        let px = size * ui.k;
        let (asc, desc, col) = ui.g.fonts.mono_metrics(px);
        let cw = col.round().max(1.0) as i32;
        let lh = (px * 1.45).round() as i32;
        let base = ((lh as f32 - asc - desc) / 2.0 + asc).round() as i32;
        // Janela estreita: duas colunas não cabem.
        let split = split && r.w > ui.s(620);
        self.layout(split, lh, (ui.k * 100.0).round() as i32);
        // O arquivo pedido antes de haver o que mostrar: agora dá para ir até ele.
        if !self.loading
            && let Some(w) = self.want.take()
            && let Some(y) = self.file_y(&w)
        {
            self.sc.jump(y as f32);
        }
        let content = self.rows.last().map_or(0, |r| r.y + r.h) + ui.s(40);

        if focused {
            let page = r.h as f32 * 0.9;
            let step = (lh * 3) as f32;
            for (k, d) in [(vk::DOWN, step), (vk::UP, -step), (vk::PGDN, page), (vk::PGUP, -page), (vk::SPACE, page)] {
                if ui.inp.plain(k) {
                    self.sc.to += d;
                }
            }
            if ui.inp.plain(vk::HOME) {
                self.sc.to = 0.0;
            }
            if ui.inp.plain(vk::END) {
                self.sc.to = content as f32;
            }
            ui.inp.text.clear();
        }
        if ui.inp.mods.shift && ui.over(r) && ui.inp.wheel != 0.0 {
            ui.inp.hwheel -= ui.inp.wheel;
            ui.inp.wheel = 0.0;
        }
        if ui.over(r) && ui.inp.hwheel != 0.0 {
            self.hs.to += ui.inp.hwheel * 60.0;
            ui.inp.hwheel = 0.0;
        }
        let left = ui.glide(&mut self.hs, (240 * cw) as f32);
        let top = ui.scroll(&mut self.sc, r, content);
        let work = self.what == What::Work;
        let t = ui.t.clone();
        let digits =
            self.files.iter().flat_map(|f| f.d.hunks.last()).map(|h| h.old.max(h.new) + h.lines.len() as u32).max().unwrap_or(1).to_string().len().max(3)
                as i32;
        let num_w = digits * cw + ui.s(14);
        let mut spans = Spans::new();
        let first = self.rows.partition_point(|x| x.y + x.h <= top);
        ui.g.push_clip(r);
        let mut fold = None;
        for i in first..self.rows.len() {
            let row = self.rows[i];
            let y = r.y + row.y - top;
            if y >= r.bottom() {
                break;
            }
            let b = Rect::new(r.x, y, r.w - ui.s(10), row.h);
            let f = self.files.get(row.f as usize);
            match row.kind {
                Kind::Info => self.draw_info(ui, acts, b),
                Kind::File => {
                    if self.file_head(ui, acts, b, row.f as usize, st, work, false) {
                        fold = Some(row.f as usize);
                    }
                }
                Kind::Gap => {}
                Kind::Note => {
                    let Some(f) = f else { continue };
                    let msg = if f.d.binary {
                        "Arquivo que não é texto"
                    } else if f.d.cut {
                        "Mudança grande demais: mostrando só o começo"
                    } else if f.d.from.is_some() {
                        "Só mudou de nome ou de lugar"
                    } else {
                        "Arquivo vazio"
                    };
                    let s = ui.small(t.muted);
                    ui.text_in(b.inset(ui.s(16), 0), msg, s, Align::Left);
                }
                Kind::Hunk(h) => {
                    let Some(f) = f else { continue };
                    self.hunk_head(ui, acts, b, f, h as usize, work);
                }
                Kind::Pair(h, l, rr) => {
                    let Some(f) = f else { continue };
                    let lines = &f.d.hunks[h as usize].lines;
                    let half = b.w / 2;
                    let same = l == rr;
                    // Onde exatamente a linha mudou, quando há uma de cada lado.
                    let words = match (l, rr) {
                        (Some(a), Some(c)) if !same => changed_words(&lines[a as usize].text, &lines[c as usize].text),
                        _ => None,
                    };
                    for (side, idx) in [(0, l), (1, rr)] {
                        let c = Rect::new(b.x + side * half, y, half - (1 - side), lh);
                        let Some(idx) = idx else {
                            ui.g.rect(c, t.diff_void);
                            continue;
                        };
                        let line = &lines[idx as usize];
                        let (bg, strong) = if same {
                            (0, 0)
                        } else if side == 0 {
                            (t.diff_del, t.diff_del_word)
                        } else {
                            (t.diff_add, t.diff_add_word)
                        };
                        ui.g.rect(c, bg);
                        let n = if side == 0 { line.old } else { line.new };
                        self.number(ui, c.x, y + base, n, num_w - ui.s(8), cw, px, !same);
                        ui.g.push_clip(Rect::new(c.x + num_w, y, c.w - num_w, lh));
                        let x = c.x + num_w + ui.s(6) - left;
                        for w in words.iter().flat_map(|w| if side == 0 { &w.0 } else { &w.1 }) {
                            mark(ui, &line.text, *w, x, y, cw, lh, f.lang.tab, strong);
                        }
                        syntax::paint(f.lang, &line.text, f.states[h as usize][idx as usize], &mut spans);
                        draw_spans(ui, &line.text, (0, line.text.len()), &spans, x, y + base, cw, px, f.lang.tab, None);
                        ui.g.pop_clip();
                    }
                    ui.g.rect(Rect::new(b.x + half - 1, y, 1, lh), t.border_soft);
                }
                Kind::Line(h, idx) => {
                    let Some(f) = f else { continue };
                    let line = &f.d.hunks[h as usize].lines[idx as usize];
                    let (bg, sign, sc) = match line.side {
                        Side::Same => (0, " ", t.faint),
                        Side::Add => (t.diff_add, "+", t.added),
                        Side::Del => (t.diff_del, "-", t.deleted),
                    };
                    ui.g.rect(b, bg);
                    let on = line.side != Side::Same;
                    let x = if f.whole() {
                        self.number(ui, b.x, y + base, line.old.max(line.new), num_w - ui.s(8), cw, px, on);
                        b.x + num_w + ui.s(4)
                    } else {
                        self.number(ui, b.x, y + base, line.old, num_w - ui.s(8), cw, px, on);
                        self.number(ui, b.x + num_w, y + base, line.new, num_w - ui.s(8), cw, px, on);
                        b.x + num_w * 2 + ui.s(4)
                    };
                    ui.g.mono(x, y + base, cw, px, sign, sc, false, false);
                    let area = Rect::new(x + cw * 2, y, b.right() - x - cw * 2, lh);
                    ui.g.push_clip(area);
                    let lines = &f.d.hunks[h as usize].lines;
                    if let Some(k) = partner(lines, idx as usize) {
                        let del = line.side == Side::Del;
                        let (old, new) = if del { (line, &lines[k]) } else { (&lines[k], line) };
                        for w in changed_words(&old.text, &new.text).iter().flat_map(|w| if del { &w.0 } else { &w.1 }) {
                            mark(ui, &line.text, *w, area.x - left, y, cw, lh, f.lang.tab, if del { t.diff_del_word } else { t.diff_add_word });
                        }
                    }
                    syntax::paint(f.lang, &line.text, f.states[h as usize][idx as usize], &mut spans);
                    draw_spans(ui, &line.text, (0, line.text.len()), &spans, area.x - left, y + base, cw, px, f.lang.tab, None);
                    ui.g.pop_clip();
                }
            }
        }
        // Cabeçalho do arquivo fica preso no alto enquanto se rola dentro dele.
        if let Some(row) = self.rows.get(first)
            && !matches!(row.kind, Kind::Info | Kind::Gap)
            && (row.kind != Kind::File || row.y < top)
        {
            let next = self.rows[first..].iter().find(|x| x.f != row.f).map_or(i32::MAX, |x| r.y + x.y - top);
            let h = ui.s(36);
            let b = Rect::new(r.x, r.y.min(next - h), r.w - ui.s(10), h);
            ui.enter(b);
            if self.file_head(ui, acts, b, row.f as usize, st, work, true) {
                fold = Some(row.f as usize);
            }
            ui.leave();
        }
        ui.g.pop_clip();
        ui.scrollbar(0x00d1_ff01, &mut self.sc, r, content);
        if let Some(f) = fold.and_then(|f| self.files.get(f)) {
            let p = f.d.path.clone();
            if !self.folded.remove(&p) {
                self.folded.insert(p.clone());
            }
            if let Some((s, lh, k)) = self.key.take() {
                self.layout(s, lh, k);
            }
            if let Some(y) = self.file_y(&p)
                && (y as f32) < self.sc.pos
            {
                self.sc.jump(y as f32);
            }
            ui.again = true;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn number(&self, ui: &mut Ui, x: i32, base: i32, n: u32, w: i32, cw: i32, px: f32, on: bool) {
        if n == 0 {
            return;
        }
        let s = n.to_string();
        let c = if on { ui.t.muted } else { ui.t.gutter };
        ui.g.mono(x + w - s.len() as i32 * cw, base, cw, px, &s, c, false, false);
    }

    fn toolbar(&self, ui: &mut Ui, acts: &mut Acts, bar: Rect, split: bool) {
        ui.g.rect(bar, ui.t.paper);
        ui.g.rect(Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), ui.t.border_soft);
        let mut b = bar.inset(ui.s(12), 0);
        let icon_b = b.cut_right(ui.s(28)).centered(ui.s(26), ui.s(24));
        let (ic, tip) = if split { (icon::I_ROWS_2, "Ver em uma coluna só") } else { (icon::I_COLUMNS_2, "Ver lado a lado") };
        if ui.icon_btn(icon_b, ic, false, tip, "") {
            acts.add(move |a| {
                a.set.split_diff = !split;
                a.set.save();
            });
        }
        let (add, del) = self.totals();
        let n = self.files.len();
        let st = ui.st(ui.t.muted);
        let label = if n == 1 { "1 arquivo".to_owned() } else { format!("{n} arquivos") };
        let w = ui.text_in(b, &label, st, Align::Left);
        let mut x = b.x + w + ui.s(12);
        for (n, sign, c) in [(add, '+', ui.t.added), (del, '−', ui.t.deleted)] {
            if n > 0 {
                x += ui.text(x, b.cy(), &format!("{sign}{n}"), Style { color: c, ..st }) + ui.s(8);
            }
        }
        if self.loading && n > 0 {
            ui.spinner(Rect::new(x + ui.s(4), b.y, ui.s(20), b.h), ui.t.muted);
        }
    }

    fn draw_info(&self, ui: &mut Ui, acts: &mut Acts, b: Rect) {
        let Some(i) = &self.info else { return };
        let mut a = b.inset(ui.s(16), ui.s(12));
        let st = Style { size: 16.0, ..ui.bold(ui.t.text) };
        let row = a.cut_top(ui.s(24));
        ui.text_in(row, &i.commit.subject, st, Align::Left);
        let mut row = a.cut_top(ui.s(24));
        let sm = ui.st(ui.t.muted);
        let c = ui.t.person(&i.commit.author);
        ui.g.disc((row.x + ui.s(5)) as f32, row.cy() as f32, 4.0 * ui.k, c);
        row.cut_left(ui.s(16));
        let (y, m, d, hh, mm) = git::date_time(i.commit.when);
        let line = format!("{}   {d:02}/{m:02}/{y} às {hh:02}:{mm:02}", i.commit.author);
        let w = ui.text_in(row, &line, sm, Align::Left);
        row.cut_left(w + ui.s(14));
        let hash = i.commit.short().to_owned();
        let mono = Style { font: Font::Mono, size: 12.0, color: ui.t.accent };
        let hw = ui.width(&hash, mono) + ui.s(12);
        let hb = row.cut_left(hw).centered(hw, ui.s(20));
        if ui.over(hb) {
            ui.g.round(hb, ui.s(3), ui.t.hover);
            ui.cursor = crate::ui::Cursor::Hand;
        }
        ui.text_in(hb, &hash, mono, Align::Center);
        ui.tip(hb, "Copiar o código do commit", "");
        if ui.clicked(hb) {
            let id = i.commit.id.clone();
            acts.add(move |a| {
                crate::sys::clipboard_set(&id);
                a.good("Código do commit copiado");
            });
        }
        if !i.body.is_empty() {
            a.cut_top(ui.s(4));
            for l in i.body.lines() {
                let row = a.cut_top(ui.s(19));
                ui.text_in(row, l, sm, Align::Left);
            }
        }
    }

    /// Devolve `true` se pediram para dobrar ou abrir o arquivo.
    #[allow(clippy::too_many_arguments)]
    fn file_head(&self, ui: &mut Ui, acts: &mut Acts, b: Rect, i: usize, st: Option<&Status>, work: bool, stuck: bool) -> bool {
        let Some(f) = self.files.get(i) else { return false };
        let path = f.d.path.clone();
        ui.g.rect(b, ui.t.panel);
        ui.g.rect(Rect::new(b.x, b.y, b.w, 1), ui.t.border_soft);
        ui.g.rect(Rect::new(b.x, b.bottom() - 1, b.w, 1), ui.t.border_soft);
        if stuck {
            ui.g.rect(Rect::new(b.x, b.bottom(), b.w, ui.s(3)), 0x1000_0000);
        }
        let mut a = b.inset(ui.s(8), 0);
        let mut held = false;
        if work && let Some(c) = st.and_then(|s| s.files.iter().find(|x| x.path == path)) {
            let k = match c.staged {
                Staged::No => Check::Off,
                Staged::Part => Check::Part,
                Staged::Yes => Check::On,
            };
            let cb = a.cut_right(ui.s(28));
            ui.tip(cb, if k == Check::On { "Tirar do próximo commit" } else { "Pôr no próximo commit" }, "");
            held |= ui.over(cb);
            if ui.checkbox(cb, k) {
                let p = path.clone();
                acts.add(move |a| a.stage_paths(vec![p], k != Check::On));
            }
            let db = a.cut_right(ui.s(28)).centered(ui.s(24), ui.s(24));
            held |= ui.over(db);
            if ui.icon_btn(db, icon::I_ROTATE_CCW, false, "Desfazer as mudanças deste arquivo", "") {
                let p = path.clone();
                acts.add(move |a| a.ask_discard(vec![p]));
            }
        }
        let ob = a.cut_right(ui.s(28)).centered(ui.s(24), ui.s(24));
        held |= ui.over(ob);
        if f.d.mark != 'D' && ui.icon_btn(ob, icon::I_ARROW_UP_RIGHT, false, "Abrir o arquivo", "") {
            let p = path.clone();
            let line = f.d.hunks.first().map(|h| h.new.max(1) as usize - 1 + h.lines.iter().position(|l| l.side != Side::Same).unwrap_or(0));
            acts.add(move |a| a.open_rel(&p, line));
        }
        let fold = self.folded.contains(&path);
        let small = ui.st(ui.t.muted);
        for (n, c, sign) in [(f.d.del, ui.t.deleted, "−"), (f.d.add, ui.t.added, "+")] {
            if n > 0 {
                let s = format!("{sign}{n}");
                let w = ui.width(&s, small);
                ui.text(a.right() - w, a.cy(), &s, Style { color: c, ..small });
                a.w -= w + ui.s(8);
            }
        }
        ui.icon(a.cut_left(ui.s(18)), if fold { icon::I_CHEVRON_RIGHT } else { icon::I_CHEVRON_DOWN }, 14, ui.t.muted);
        a.cut_left(ui.s(4));
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", &path));
        ui.file_icon(a.cut_left(ui.s(18)), icon::for_file(name), false);
        a.cut_left(ui.s(6));
        let c = match f.d.mark {
            'A' => ui.t.added,
            'D' => ui.t.deleted,
            _ => ui.t.text,
        };
        let w = ui.text_in(a, name, ui.bold(c), Align::Left);
        a.cut_left(w + ui.s(8));
        let dir = match &f.d.from {
            Some(from) => format!("{dir}   era {from}"),
            None => dir.to_owned(),
        };
        ui.text_tail(a, &dir, small);
        !held && ui.clicked(b)
    }

    fn hunk_head(&self, ui: &mut Ui, acts: &mut Acts, b: Rect, f: &File, h: usize, work: bool) {
        ui.g.rect(b, ui.t.line_now);
        let hunk = &f.d.hunks[h];
        let mono = Style { font: Font::Mono, size: 12.0, color: ui.t.faint };
        let line = hunk.lines.iter().find(|l| l.side != Side::Same).map_or(hunk.new, |l| l.new.max(l.old));
        let label = format!("linha {line}   {}", hunk.title);
        let mut a = b.inset(ui.s(14), 0);
        let staged = f.hunks_staged.get(h).copied().unwrap_or(false);
        if work && f.d.from.is_none() && f.d.mark == 'M' {
            if ui.over(b) || staged {
                let text = if staged { "Tirar do commit" } else { "Pôr no commit" };
                let w = ui.button_w(text, false, 12.0);
                let patch = git::hunk_patch(&f.d, hunk);
                if ui.button(a.cut_right(w).centered(w, ui.s(20)), text, None, Look::Ghost, true) {
                    let p = patch.clone();
                    acts.add(move |a| a.stage_hunk(p, !staged));
                }
                if !staged {
                    let w = ui.button_w("Desfazer", false, 12.0);
                    if ui.button(a.cut_right(w).centered(w, ui.s(20)), "Desfazer", None, Look::Ghost, true) {
                        let path = f.d.path.clone();
                        acts.add(move |a| a.discard_hunk(path, patch));
                    }
                }
            }
            if staged {
                ui.g.rect(Rect::new(b.x, b.y, ui.s(3), b.h), with_alpha(ui.t.accent, 200));
            }
        }
        ui.text_in(a, &label, mono, Align::Left);
    }
}

#[allow(clippy::too_many_arguments)]
fn mark(ui: &mut Ui, s: &str, (a, b): (usize, usize), x: i32, y: i32, cw: i32, lh: i32, tab: usize, c: u32) {
    let col = |n: usize| s[..n].chars().fold(0usize, |col, c| col + crate::text::char_cells(c, col, tab)) as i32;
    let (p, q) = (col(a), col(b));
    if q > p {
        ui.g.round(Rect::new(x + p * cw, y + 1, (q - p) * cw, lh - 2), ui.s(2), c);
    }
}

type Span = (usize, usize);

/// Uma linha cortada em palavras, espaços e sinais.
fn pieces(s: &str) -> Vec<Span> {
    let kind = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        }
    };
    let mut out: Vec<Span> = Vec::new();
    let mut last = 2;
    for (i, c) in s.char_indices() {
        let k = kind(c);
        match out.last_mut() {
            Some(p) if k == last && k < 2 => p.1 = i + c.len_utf8(),
            _ => out.push((i, i + c.len_utf8())),
        }
        last = k;
    }
    out
}

/// Na coluna única, a linha que saiu e a que entrou no lugar dela: a primeira com a primeira, a segunda com a segunda.
fn partner(lines: &[Line], i: usize) -> Option<usize> {
    let side = lines[i].side;
    let back = |to: usize, s: Side| lines[..to].iter().rev().take(500).take_while(|l| l.side == s).count();
    let k = back(i, side);
    let at = match side {
        Side::Same => return None,
        Side::Del => i + lines[i..].iter().take(500).take_while(|l| l.side == Side::Del).count() + k,
        Side::Add => {
            let gone = back(i - k, Side::Del);
            if k >= gone {
                return None;
            }
            i - gone
        }
    };
    let want = if side == Side::Del { Side::Add } else { Side::Del };
    // Só vale se estiver mesmo no bloco vizinho, sem linha igual no meio.
    let near = lines.get(at).is_some_and(|l| l.side == want) && lines[i.min(at)..=i.max(at)].iter().all(|l| l.side != Side::Same);
    near.then_some(at)
}

/// As palavras que mudaram entre duas linhas parecidas, de cada lado. `None` se quase tudo mudou.
fn changed_words(a: &str, b: &str) -> Option<(Vec<Span>, Vec<Span>)> {
    let (pa, pb) = (pieces(a), pieces(b));
    let same = |x: &Span, y: &Span| a[x.0..x.1] == b[y.0..y.1];
    let pre = pa.iter().zip(&pb).take_while(|(x, y)| same(x, y)).count();
    let suf = pa[pre..].iter().rev().zip(pb[pre..].iter().rev()).take_while(|(x, y)| same(x, y)).count();
    let (ma, mb) = (&pa[pre..pa.len() - suf], &pb[pre..pb.len() - suf]);
    let (n, m) = (ma.len(), mb.len());
    let (mut ka, mut kb) = (vec![false; n], vec![false; m]);
    // A maior sequência em comum, palavra por palavra. Linha enorme fica só com o começo e o fim iguais.
    if n * m <= 16_000 {
        let w = m + 1;
        let mut t = vec![0u16; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                t[i * w + j] = if same(&ma[i], &mb[j]) { t[(i + 1) * w + j + 1] + 1 } else { t[(i + 1) * w + j].max(t[i * w + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if same(&ma[i], &mb[j]) {
                (ka[i], kb[j]) = (true, true);
                i += 1;
                j += 1;
            } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let ink = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count();
    let edge: usize = pa[..pre].iter().chain(&pa[pa.len() - suf..]).map(|p| ink(&a[p.0..p.1])).sum();
    let kept = edge + ma.iter().zip(&ka).filter(|x| *x.1).map(|(p, _)| ink(&a[p.0..p.1])).sum::<usize>();
    let longest = ink(a).max(ink(b));
    if longest == 0 || kept * 10 < longest * 3 {
        return None;
    }
    Some((joined(a, ma, &ka), joined(b, mb, &kb)))
}

/// Junta os pedaços vizinhos que mudaram, sem os espaços das pontas.
fn joined(s: &str, p: &[Span], keep: &[bool]) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut open = false;
    for (i, q) in p.iter().enumerate() {
        // Espaço igual entre duas palavras trocadas entra no mesmo bloco.
        let bridge = open && s[q.0..q.1].trim().is_empty() && keep.get(i + 1) == Some(&false);
        if keep[i] && !bridge {
            open = false;
            continue;
        }
        match out.last_mut() {
            Some(l) if open => l.1 = q.1,
            _ => out.push(*q),
        }
        open = true;
    }
    for q in &mut out {
        let t = &s[q.0..q.1];
        if !t.trim().is_empty() {
            *q = (q.0 + t.len() - t.trim_start().len(), q.1 - (t.len() - t.trim_end().len()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palavras_que_mudaram() {
        fn cut(a: &'static str, b: &'static str) -> Option<(Vec<&'static str>, Vec<&'static str>)> {
            changed_words(a, b).map(|(x, y)| (x.iter().map(|s| &a[s.0..s.1]).collect(), y.iter().map(|s| &b[s.0..s.1]).collect()))
        }
        assert_eq!(cut("const a = 1;", "const ação = 1;"), Some((vec!["a"], vec!["ação"])), "palavra inteira, nunca pela metade");
        assert_eq!(cut("x: 1, y: 2", "x: 3, y: 4"), Some((vec!["1", "2"], vec!["3", "4"])), "duas trocas na mesma linha");
        assert_eq!(cut("soma(itens)", "soma(itens) - desconto"), Some((vec![], vec!["- desconto"])));
        assert_eq!(cut("titulo: \"Loja velha\"", "titulo: \"Casa nova\""), Some((vec!["Loja velha"], vec!["Casa nova"])));
        assert_eq!(cut("  a();", "      a();"), Some((vec!["  "], vec!["      "])), "só o recuo");
        assert_eq!(cut("uma coisa", "outra totalmente diferente"), None);
    }

    #[test]
    fn acha_a_linha_que_entrou_no_lugar() {
        let l = |c: char| Line {
            side: if c == '-' {
                Side::Del
            } else if c == '+' {
                Side::Add
            } else {
                Side::Same
            },
            old: 0,
            new: 0,
            text: String::new(),
        };
        let of = |s: &str| (0..s.len()).map(|i| partner(&s.chars().map(l).collect::<Vec<_>>(), i)).collect::<Vec<_>>();
        assert_eq!(of(" --++ "), [None, Some(3), Some(4), Some(1), Some(2), None]);
        assert_eq!(of("--+ +"), [Some(2), None, Some(0), None, None], "sobrou uma linha apagada");
        assert_eq!(of("-+++"), [Some(1), Some(0), None, None], "entraram mais do que saíram");
        assert_eq!(of("+-"), [None, None], "o que entrou antes não é troca");
    }

    #[test]
    fn arquivo_novo_ocupa_a_largura_toda() {
        let raw = b"diff --git a/n.rs b/n.rs\nnew file mode 100644\n--- /dev/null\n+++ b/n.rs\n@@ -0,0 +1,2 @@\n+um\n+dois\n";
        let mut v = DiffView::new(What::Work, "");
        v.set(Loaded { files: git::parse_diff(raw).into_iter().map(|d| File::new(d, None)).collect(), info: None });
        v.layout(true, 20, 100);
        let kinds: Vec<_> = v.rows.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, [Kind::File, Kind::Line(0, 0), Kind::Line(0, 1), Kind::Gap]);
    }

    #[test]
    fn lado_a_lado_junta_o_que_saiu_e_o_que_entrou() {
        let raw = b"diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,4 +1,5 @@\n igual\n-um\n-dois\n+UM\n+DOIS\n+TRES\n fim\n";
        let mut v = DiffView::new(What::Work, "");
        v.set(Loaded { files: git::parse_diff(raw).into_iter().map(|d| File::new(d, None)).collect(), info: None });
        v.layout(true, 20, 100);
        let pairs: Vec<_> = v.rows.iter().filter_map(|r| if let Kind::Pair(_, l, r) = r.kind { Some((l, r)) } else { None }).collect();
        assert_eq!(pairs, [(Some(0), Some(0)), (Some(1), Some(3)), (Some(2), Some(4)), (None, Some(5)), (Some(6), Some(6))]);
        v.key = None;
        v.layout(false, 20, 100);
        assert_eq!(v.rows.iter().filter(|r| matches!(r.kind, Kind::Line(..))).count(), 7);
        // Dobrar esconde o miolo do arquivo.
        v.folded.insert("x.rs".into());
        v.key = None;
        v.layout(true, 20, 100);
        assert_eq!(v.rows.len(), 2);
    }
}
