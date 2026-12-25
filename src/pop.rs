//! O que aparece por cima: menus, a paleta (Ctrl+Shift+P), perguntas e avisos.

use crate::app::App;
use crate::geom::{Color, Rect, with_alpha};
use crate::icon::{self, Icon};
use crate::ui::{Align, Field, LEFT, Look, MIDDLE, RIGHT, Raw, Scroll, Style, Ui, vk};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Ação para depois do quadro: quem desenha não mexe no programa enquanto desenha.
pub type Do = Box<dyn FnOnce(&mut App)>;
pub type Again = Rc<dyn Fn(&mut App)>;

#[derive(Default)]
pub struct Acts(pub Vec<Do>);
impl Acts {
    pub fn add(&mut self, f: impl FnOnce(&mut App) + 'static) {
        self.0.push(Box::new(f));
    }
}

// ---- menu ----

pub struct MenuItem {
    label: String,
    keys: String,
    icon: Option<Icon>,
    act: Option<Do>,
    checked: bool,
    danger: bool,
    sep: bool,
}

pub struct Menu {
    at: (i32, i32),
    /// Abre para cima a partir do ponto.
    pub up: bool,
    /// O ponto é o canto direito.
    pub from_right: bool,
    items: Vec<MenuItem>,
    hot: Option<usize>,
    fresh: bool,
}

impl Menu {
    pub fn new(x: i32, y: i32) -> Self {
        Self { at: (x, y), up: false, from_right: false, items: Vec::new(), hot: None, fresh: true }
    }
    pub fn upward(mut self) -> Self {
        self.up = true;
        self
    }
    pub fn right(mut self) -> Self {
        self.from_right = true;
        self
    }
    pub fn item(mut self, label: impl Into<String>, keys: &str, i: Icon, f: impl FnOnce(&mut App) + 'static) -> Self {
        self.items.push(MenuItem { label: label.into(), keys: keys.into(), icon: Some(i), act: Some(Box::new(f)), checked: false, danger: false, sep: false });
        self
    }
    pub fn plain(self, label: impl Into<String>, keys: &str, f: impl FnOnce(&mut App) + 'static) -> Self {
        let mut m = self.item(label, keys, icon::I_DOT, f);
        if let Some(i) = m.items.last_mut() {
            i.icon = None;
        }
        m
    }
    /// Opção com marca de ligada.
    pub fn check(self, label: impl Into<String>, on: bool, f: impl FnOnce(&mut App) + 'static) -> Self {
        let mut m = self.plain(label, "", f);
        if let Some(i) = m.items.last_mut() {
            i.checked = on;
        }
        m
    }
    pub fn danger(mut self) -> Self {
        if let Some(i) = self.items.last_mut() {
            i.danger = true;
        }
        self
    }
    /// O último item só fica disponível se `ok`.
    pub fn only_if(mut self, ok: bool) -> Self {
        if !ok && let Some(i) = self.items.last_mut() {
            i.act = None;
        }
        self
    }
    pub fn sep(mut self) -> Self {
        if self.items.last().is_some_and(|i| !i.sep) {
            self.items.push(MenuItem { label: String::new(), keys: String::new(), icon: None, act: None, checked: false, danger: false, sep: true });
        }
        self
    }

    /// Devolve `false` quando o menu deve sumir.
    pub fn draw(&mut self, ui: &mut Ui, acts: &mut Acts) -> bool {
        if self.items.last().is_some_and(|i| i.sep) {
            self.items.pop();
        }
        let (rh, sh, pad) = (ui.s(28), ui.s(9), ui.s(4));
        let icons = self.items.iter().any(|i| i.icon.is_some() || i.checked);
        let st = ui.st(ui.t.text);
        let sk = ui.small(ui.t.faint);
        let mut w = ui.s(180);
        for i in &self.items {
            let k = if i.keys.is_empty() { 0 } else { ui.width(&i.keys, sk) + ui.s(24) };
            w = w.max(ui.width(&i.label, st) + k + 2 * (pad + ui.s(8)) + if icons { ui.s(24) } else { 0 });
        }
        let w = w.min(ui.g.w - ui.s(20));
        let h = pad * 2 + self.items.iter().map(|i| if i.sep { sh } else { rh }).sum::<i32>();
        let x = if self.from_right { self.at.0 - w } else { self.at.0 };
        let y = if self.up { self.at.1 - h } else { self.at.1 };
        let x = x.min(ui.g.w - w - ui.s(6)).max(ui.s(6));
        let y = y.min(ui.g.h - h - ui.s(6)).max(ui.s(6));
        let r = Rect::new(x, y, w, h);
        // Cobre a tela toda: o primeiro clique fora só fecha o menu.
        ui.enter(Rect::new(0, 0, ui.g.w, ui.g.h));
        ui.panel_box(r, ui.s(6));

        let usable: Vec<usize> = (0..self.items.len()).filter(|i| self.items[*i].act.is_some()).collect();
        let step = |hot: Option<usize>, d: i32| {
            let n = usable.len() as i32;
            if n == 0 {
                return None;
            }
            let at = hot.and_then(|h| usable.iter().position(|u| *u == h));
            let i = match at {
                Some(a) => (a as i32 + d).rem_euclid(n),
                None if d > 0 => 0,
                None => n - 1,
            };
            Some(usable[i as usize])
        };
        if ui.inp.plain(vk::DOWN) {
            self.hot = step(self.hot, 1);
        }
        if ui.inp.plain(vk::UP) {
            self.hot = step(self.hot, -1);
        }
        let mut go = if ui.inp.plain(vk::ENTER) { self.hot } else { None };
        let mut keep = !ui.inp.plain(vk::ESC);
        let mut yy = r.y + pad;
        for (n, i) in self.items.iter().enumerate() {
            if i.sep {
                ui.g.rect(Rect::new(r.x + ui.s(6), yy + sh / 2, r.w - ui.s(12), 1), ui.t.border);
                yy += sh;
                continue;
            }
            let b = Rect::new(r.x + pad, yy, r.w - pad * 2, rh);
            yy += rh;
            let on = i.act.is_some();
            if on && ui.over(b) {
                if ui.inp.mouse_in && !self.fresh {
                    self.hot = Some(n);
                }
                if ui.inp.released[LEFT] && !self.fresh {
                    go = Some(n);
                }
            }
            if on && self.hot == Some(n) {
                ui.g.round(b, ui.s(4), ui.t.hover);
            }
            let fg = if !on {
                ui.t.faint
            } else if i.danger {
                ui.t.error
            } else {
                ui.t.text
            };
            let mut x = b.x + ui.s(8);
            if icons {
                let ir = Rect::new(x, b.y, ui.s(14), b.h);
                if i.checked {
                    ui.icon(ir, icon::I_CHECK, 14, ui.t.accent);
                } else if let Some(ic) = i.icon {
                    let c = if on && !i.danger { ui.t.muted } else { fg };
                    ui.icon(ir, ic, 14, c);
                }
                x += ui.s(24);
            }
            let kw = ui.keycap(b.right() - ui.s(8), b.cy(), &i.keys);
            let st = Style { color: fg, ..st };
            ui.text_in(Rect::new(x, b.y, b.right() - ui.s(8) - kw - x, b.h), &i.label, st, Align::Left);
        }
        if ui.inp.pressed.iter().any(|p| *p) && !r.contains(ui.inp.mx, ui.inp.my) && !self.fresh {
            keep = false;
        }
        if !ui.inp.down.iter().any(|d| *d) {
            self.fresh = false;
        }
        ui.leave();
        if let Some(n) = go
            && let Some(f) = self.items[n].act.take()
        {
            acts.0.push(f);
            return false;
        }
        keep
    }
}

// ---- paleta ----

#[derive(Clone)]
pub struct Item {
    pub icon: Option<Icon>,
    pub color: Option<Color>,
    /// Ícone de arquivo colorido no lugar do comum.
    pub file: Option<Icon>,
    pub title: String,
    pub sub: String,
    pub right: String,
    pub act: Again,
    /// Botões que aparecem ao passar o mouse: ícone, dica e ação.
    pub extra: Vec<(Icon, String, Again)>,
    pub checked: bool,
}

impl Item {
    pub fn new(title: impl Into<String>, act: impl Fn(&mut App) + 'static) -> Self {
        Self {
            icon: None,
            color: None,
            file: None,
            title: title.into(),
            sub: String::new(),
            right: String::new(),
            act: Rc::new(act),
            extra: Vec::new(),
            checked: false,
        }
    }
    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }
    pub fn color(mut self, c: Color) -> Self {
        self.color = Some(c);
        self
    }
    pub fn file(mut self, i: Icon) -> Self {
        self.file = Some(i);
        self
    }
    pub fn sub(mut self, s: impl Into<String>) -> Self {
        self.sub = s.into();
        self
    }
    pub fn right(mut self, s: impl Into<String>) -> Self {
        self.right = s.into();
        self
    }
    pub fn extra(mut self, i: Icon, tip: &str, f: impl Fn(&mut App) + 'static) -> Self {
        self.extra.push((i, tip.into(), Rc::new(f)));
        self
    }
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = on;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Commands,
    Files,
    Branches,
    Worktrees,
    Stashes,
    Scripts,
    Line,
    Other,
}

type FromText = Rc<dyn Fn(&str) -> Option<Item>>;

pub struct Picker {
    pub kind: Pick,
    /// Quem pediu. Resposta atrasada de outro pedido não entra nesta lista.
    pub tag: u64,
    pub f: Field,
    pub hint: String,
    pub items: Vec<Item>,
    pub tabs: Vec<(Pick, &'static str)>,
    /// Uma linha a mais, feita com o que foi digitado ("Criar ramo ...").
    pub from_text: Option<FromText>,
    pub tall: bool,
    pub loading: bool,
    pub empty: String,
    pub foot: String,
    shown: Vec<(usize, Vec<u32>)>,
    built: Option<Item>,
    key: Option<(String, usize)>,
    pub at: usize,
    sc: Scroll,
    moved: Option<(i32, i32)>,
}

pub enum PickOut {
    Keep,
    Close,
    Tab(Pick),
}

impl Picker {
    pub fn new(kind: Pick, hint: &str, items: Vec<Item>) -> Self {
        Self {
            kind,
            tag: 0,
            f: Field::default(),
            hint: hint.into(),
            items,
            tabs: Vec::new(),
            from_text: None,
            tall: false,
            loading: false,
            empty: "Nada encontrado".into(),
            foot: String::new(),
            shown: Vec::new(),
            built: None,
            key: None,
            at: 0,
            sc: Scroll::default(),
            moved: None,
        }
    }

    pub fn set_items(&mut self, items: Vec<Item>) {
        self.items = items;
        self.loading = false;
        self.key = None;
    }

    fn filter(&mut self) {
        let key = (self.f.text().to_owned(), self.items.len());
        if self.key.as_ref() == Some(&key) {
            return;
        }
        let typed = self.key.as_ref().is_some_and(|k| k.0 != key.0);
        let q = key.0.trim().to_owned();
        self.key = Some(key);
        self.shown.clear();
        if q.is_empty() {
            self.shown.extend((0..self.items.len()).map(|i| (i, Vec::new())));
        } else {
            let q = Query::new(&q);
            let mut v: Vec<(i32, usize, Vec<u32>)> = self
                .items
                .iter()
                .enumerate()
                .filter_map(|(i, it)| {
                    if let Some((s, m)) = q.score(&it.title) {
                        return Some((s + 40, i, m));
                    }
                    // Também vale achar pela segunda linha (pasta, autor, atalho).
                    q.score(&format!("{} {} {}", it.sub, it.title, it.right)).map(|(s, _)| (s, i, Vec::new()))
                })
                .collect();
            v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            self.shown.extend(v.into_iter().map(|x| (x.1, x.2)));
        }
        self.built = self.from_text.as_ref().and_then(|f| f(&q));
        if typed {
            self.at = 0;
            self.sc.jump(0.0);
        }
        self.at = self.at.min(self.len().saturating_sub(1));
    }

    fn len(&self) -> usize {
        self.shown.len() + usize::from(self.built.is_some())
    }
    fn get(&self, i: usize) -> Option<&Item> {
        self.shown.get(i).map(|s| &self.items[s.0]).or_else(|| self.built.as_ref().filter(|_| i == self.shown.len()))
    }

    pub fn draw(&mut self, ui: &mut Ui, acts: &mut Acts) -> PickOut {
        self.filter();
        let w = ui.s(620).min(ui.g.w - ui.s(40));
        let head = ui.s(44);
        let tabs_h = if self.tabs.is_empty() { 0 } else { ui.s(34) };
        let foot_h = if self.foot.is_empty() { 0 } else { ui.s(28) };
        let rh = if self.tall { ui.s(46) } else { ui.s(30) };
        let room = ui.g.h - ui.s(150) - head - tabs_h - foot_h;
        let list_h = if self.len() == 0 { ui.s(56) } else { (self.len() as i32 * rh).min(room.min(ui.s(460)) / rh * rh) };
        let h = head + tabs_h + list_h + foot_h + ui.s(8);
        let r = Rect::new((ui.g.w - w) / 2, ui.s(64), w, h);
        ui.enter(Rect::new(0, 0, ui.g.w, ui.g.h));
        ui.panel_box(r, ui.s(8));
        let mut out = PickOut::Keep;

        // Teclas de andar pela lista.
        let page = (list_h / rh).max(1) as usize;
        let n = self.len();
        let was = self.at;
        if n > 0 {
            if ui.inp.plain(vk::DOWN) || ui.inp.take(u16::from(b'N'), true, false, false) {
                self.at = (self.at + 1) % n;
            } else if ui.inp.plain(vk::UP) || ui.inp.take(u16::from(b'P'), true, false, false) && self.kind != Pick::Files {
                self.at = (self.at + n - 1) % n;
            } else if ui.inp.plain(vk::PGDN) {
                self.at = (self.at + page).min(n - 1);
            } else if ui.inp.plain(vk::PGUP) {
                self.at = self.at.saturating_sub(page);
            }
        }
        if self.at != was {
            self.sc.reveal((self.at as i32 * rh) as f32, ((self.at as i32 + 1) * rh) as f32, list_h as f32);
            self.moved = Some((ui.inp.mx, ui.inp.my));
        }
        if ui.inp.plain(vk::ESC) {
            out = PickOut::Close;
        }
        let mut go = if ui.inp.plain(vk::ENTER) { Some(self.at) } else { None };
        if !self.tabs.is_empty() {
            let i = self.tabs.iter().position(|t| t.0 == self.kind).unwrap_or(0);
            let k = self.tabs.len();
            if ui.inp.plain(vk::TAB) {
                out = PickOut::Tab(self.tabs[(i + 1) % k].0);
            } else if ui.inp.take(vk::TAB, false, true, false) {
                out = PickOut::Tab(self.tabs[(i + k - 1) % k].0);
            }
        }

        let mut area = r;
        let mut top = area.cut_top(head);
        ui.icon(top.cut_left(ui.s(40)), icon::I_SEARCH, 15, ui.t.muted);
        if self.loading {
            ui.spinner(top.cut_right(ui.s(40)), ui.t.muted);
        }
        top.cut_right(ui.s(12));
        let hint = self.hint.clone();
        ui.field(top.centered(top.w, ui.s(28)), &mut self.f, true, &hint, 15.0);
        ui.g.rect(Rect::new(r.x, r.y + head - 1, r.w, 1), ui.t.border_soft);
        if tabs_h > 0 {
            let mut bar = area.cut_top(tabs_h);
            bar.cut_left(ui.s(8));
            for &(k, name) in &self.tabs {
                let st = ui.st(if k == self.kind { ui.t.text } else { ui.t.muted });
                let tw = ui.width(name, st) + ui.s(20);
                let b = bar.cut_left(tw);
                if ui.over(b) {
                    ui.cursor = crate::ui::Cursor::Hand;
                }
                ui.text_in(b, name, st, Align::Center);
                if k == self.kind {
                    ui.g.rect(Rect::new(b.x + ui.s(8), b.bottom() - ui.s(2), b.w - ui.s(16), ui.s(2)), ui.t.accent);
                } else if ui.clicked(b) {
                    out = PickOut::Tab(k);
                }
            }
            ui.g.rect(Rect::new(r.x, area.y - 1, r.w, 1), ui.t.border_soft);
        }
        if foot_h > 0 {
            let f = area.cut_bottom(foot_h);
            ui.g.rect(Rect::new(r.x, f.y, r.w, 1), ui.t.border_soft);
            let st = ui.small(ui.t.faint);
            let foot = self.foot.clone();
            ui.text_in(f.inset(ui.s(12), 0), &foot, st, Align::Left);
        }
        area.cut_top(ui.s(4));
        let list = Rect { h: list_h, ..area };
        if n == 0 {
            let st = ui.st(ui.t.muted);
            let msg = if self.loading { "Procurando…".to_owned() } else { self.empty.clone() };
            ui.text_in(list, &msg, st, Align::Center);
        }
        let content = n as i32 * rh;
        let off = ui.scroll(&mut self.sc, list, content);
        ui.g.push_clip(list);
        // O mouse parado não rouba a escolha de quem está usando as setas.
        let mouse_moves = self.moved.is_none_or(|m| m != (ui.inp.mx, ui.inp.my));
        if mouse_moves {
            self.moved = None;
        }
        let first = (off / rh) as usize;
        for i in first..(first + page + 2).min(n) {
            let b = Rect::new(list.x + ui.s(4), list.y + i as i32 * rh - off, list.w - ui.s(8), rh);
            if ui.over(b) && list.contains(ui.inp.mx, ui.inp.my) {
                if mouse_moves {
                    self.at = i;
                }
                ui.cursor = crate::ui::Cursor::Hand;
            }
            let Some(it) = self.get(i).cloned() else { continue };
            let hits = self.shown.get(i).map(|s| s.1.clone()).unwrap_or_default();
            if self.at == i {
                ui.g.round(b, ui.s(5), ui.t.hover);
            }
            let mut c = b.inset(ui.s(8), 0);
            if let Some(ic) = it.file {
                ui.file_icon(c.cut_left(ui.s(18)), ic, false);
                c.cut_left(ui.s(6));
            } else if let Some(ic) = it.icon {
                let col = it.color.unwrap_or(ui.t.muted);
                ui.icon(c.cut_left(ui.s(18)), ic, 15, col);
                c.cut_left(ui.s(6));
            }
            let mut on_extra = false;
            if self.at == i || ui.over(b) {
                for (ic, tip, f) in it.extra.iter().rev() {
                    let x = c.cut_right(ui.s(26)).centered(ui.s(24), ui.s(24));
                    on_extra |= ui.over(x);
                    if ui.icon_btn(x, *ic, false, tip, "") {
                        let f = f.clone();
                        acts.add(move |a| f(a));
                    }
                }
            }
            if it.checked {
                ui.icon(c.cut_right(ui.s(22)), icon::I_CHECK, 14, ui.t.accent);
            }
            self.line(ui, &it, c, &hits, rh);
            if ui.clicked(b) && list.contains(ui.inp.mx, ui.inp.my) && !on_extra {
                go = Some(i);
            }
        }
        ui.g.pop_clip();
        ui.scrollbar(0x00d1_0001, &mut self.sc, list, content);
        if ui.inp.pressed[LEFT] && !r.contains(ui.inp.mx, ui.inp.my) || ui.inp.pressed[RIGHT] || ui.inp.pressed[MIDDLE] {
            out = PickOut::Close;
        }
        ui.leave();
        if let Some(it) = go.and_then(|g| self.get(g)) {
            let f = it.act.clone();
            acts.add(move |a| f(a));
            return PickOut::Close;
        }
        out
    }

    fn line(&self, ui: &mut Ui, it: &Item, mut c: Rect, hits: &[u32], rh: i32) {
        let small = ui.small(ui.t.faint);
        if !it.right.is_empty() {
            let w = ui.width(&it.right, small).min(c.w / 2);
            let r = if self.tall { Rect { h: rh / 2 + ui.s(3), ..c } } else { c };
            ui.text_in(Rect::new(r.right() - w, r.y, w, r.h), &it.right, small, Align::Right);
            c.w -= w + ui.s(10);
        }
        let st = ui.st(ui.t.text);
        if self.tall {
            let top = Rect::new(c.x, c.y + ui.s(5), c.w, ui.s(19));
            lit_text(ui, top, &it.title, hits, st);
            ui.text_in(Rect::new(c.x, c.y + ui.s(24), c.w, ui.s(17)), &it.sub, small, Align::Left);
        } else {
            let w = lit_text(ui, c, &it.title, hits, st);
            if !it.sub.is_empty() {
                let x = c.x + w + ui.s(8);
                ui.text_tail(Rect::new(x, c.y, c.right() - x, c.h), &it.sub, small);
            }
        }
    }
}

/// Texto com as letras achadas em destaque.
fn lit_text(ui: &mut Ui, r: Rect, s: &str, hits: &[u32], st: Style) -> i32 {
    if !hits.is_empty() {
        let sh = ui.shape(s, st);
        let color = with_alpha(ui.t.accent, 46);
        for &h in hits {
            let a = h as usize;
            let b = a + s[a..].chars().next().map_or(1, char::len_utf8);
            let (x0, x1) = (sh.x_at(a) as i32, sh.x_at(b) as i32);
            if x1 <= r.w {
                ui.g.rect(Rect::new(r.x + x0, r.cy() - ui.s(8), x1 - x0, ui.s(17)), color);
            }
        }
    }
    ui.text_in(r, s, st, Align::Left)
}

// ---- procurar aproximado ----

/// Tira acento e maiúscula: "configuracao" acha "Configuração".
pub fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        '\\' => '/',
        c => c,
    }
}

pub struct Query(Vec<Vec<char>>);

impl Query {
    pub fn new(q: &str) -> Self {
        Self(q.split_whitespace().map(|w| w.chars().map(fold).collect()).collect())
    }

    /// Nota e posições (em bytes) das letras achadas. Cada palavra procurada precisa aparecer.
    pub fn score(&self, s: &str) -> Option<(i32, Vec<u32>)> {
        let hay: Vec<(usize, char, char)> = s.char_indices().map(|(i, c)| (i, fold(c), c)).collect();
        let base = hay.iter().rposition(|c| c.1 == '/').map_or(0, |i| i + 1);
        let mut total = 0;
        let mut hits = Vec::new();
        for w in &self.0 {
            let (sc, pos) = one(&hay, w, base)?;
            total += sc;
            hits.extend(pos.into_iter().map(|p| hay[p].0 as u32));
        }
        hits.sort_unstable();
        hits.dedup();
        Some((total - hay.len() as i32 / 8, hits))
    }
}

fn starts_word(h: &[(usize, char, char)], i: usize) -> bool {
    i == 0 || {
        let (p, c) = (h[i - 1].2, h[i].2);
        !p.is_alphanumeric() || c.is_uppercase() && p.is_lowercase() || c.is_ascii_digit() != p.is_ascii_digit()
    }
}

fn one(h: &[(usize, char, char)], w: &[char], base: usize) -> Option<(i32, Vec<usize>)> {
    // Pedaço inteiro vale mais que letras espalhadas.
    let mut best: Option<(i32, usize)> = None;
    if w.len() <= h.len() {
        for i in 0..=h.len() - w.len() {
            if h[i..i + w.len()].iter().zip(w).all(|(a, b)| a.1 == *b) {
                let mut sc = 100 + w.len() as i32 * 12;
                if starts_word(h, i) {
                    sc += 60;
                }
                if i >= base {
                    sc += 40;
                }
                if i == base || i == 0 {
                    sc += 30;
                }
                if i + w.len() == h.len() || h[i + w.len()].2 == '.' {
                    sc += 15;
                }
                if best.is_none_or(|b| sc > b.0) {
                    best = Some((sc, i));
                }
            }
        }
    }
    if let Some((sc, i)) = best {
        return Some((sc, (i..i + w.len()).collect()));
    }
    if w.len() < 2 {
        return None;
    }
    // Letras em ordem, preferindo começo de palavra: "cv" acha "ConexaoView".
    let mut pos = Vec::with_capacity(w.len());
    let mut at = 0;
    let mut sc = 0;
    for &c in w {
        let next = (at..h.len()).find(|&i| h[i].1 == c)?;
        let word = (next..h.len()).find(|&i| h[i].1 == c && starts_word(h, i));
        let follow = pos.last().is_some_and(|p| p + 1 == next);
        let i = if follow { next } else { word.unwrap_or(next) };
        // Se pular para o começo de palavra deixar o resto sem lugar, fica com o mais perto.
        let i = if i != next && !rest_fits(h, w, pos.len() + 1, i + 1) { next } else { i };
        sc += if follow {
            14
        } else if starts_word(h, i) {
            12
        } else {
            1
        } - ((i - at) as i32 / 6).min(6);
        pos.push(i);
        at = i + 1;
    }
    // Espalhado demais não é o que a pessoa quis.
    (sc >= w.len() as i32 * 4).then_some((sc, pos))
}

fn rest_fits(h: &[(usize, char, char)], w: &[char], from: usize, mut at: usize) -> bool {
    for &c in &w[from..] {
        match (at..h.len()).find(|&i| h[i].1 == c) {
            Some(i) => at = i + 1,
            None => return false,
        }
    }
    true
}

// ---- perguntas ----

type Answer = Box<dyn FnOnce(&mut App, &str)>;

pub struct Modal {
    title: String,
    body: String,
    detail: Raw,
    field: Option<(Field, String)>,
    buttons: Vec<(String, Look, Option<Answer>)>,
    icon: Option<(Icon, bool)>,
    fresh: bool,
}

impl Modal {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self { title: title.into(), body: body.into(), detail: Raw::default(), field: None, buttons: Vec::new(), icon: None, fresh: true }
    }
    pub fn warn(mut self) -> Self {
        self.icon = Some((icon::I_TRIANGLE_EXCLAMATION_POINT, true));
        self
    }
    /// Texto técnico, em caixa rolável.
    pub fn detail(mut self, s: &str) -> Self {
        self.detail = Raw::new(s);
        self
    }
    pub fn field(mut self, value: &str, hint: &str) -> Self {
        let mut f = Field::new(value);
        f.select_all();
        self.field = Some((f, hint.into()));
        self
    }
    pub fn button(mut self, label: impl Into<String>, look: Look, f: impl FnOnce(&mut App, &str) + 'static) -> Self {
        self.buttons.push((label.into(), look, Some(Box::new(f))));
        self
    }
    /// Botão que só fecha.
    pub fn cancel(mut self, label: &str) -> Self {
        self.buttons.push((label.into(), Look::Soft, None));
        self
    }

    /// Devolve `false` quando deve sumir.
    pub fn draw(&mut self, ui: &mut Ui, acts: &mut Acts) -> bool {
        let w = ui.s(460).min(ui.g.w - ui.s(40));
        let pad = ui.s(20);
        let st_title = Style { size: 16.0, ..ui.bold(ui.t.text) };
        let lead = if self.icon.is_some() { ui.s(28) } else { 0 };
        let title = ui.wrap_most(&self.title, st_title, w - pad * 2 - lead, 6);
        let title_h = title.len().max(1) as i32 * ui.s(24);
        let field_h = if self.field.is_some() { ui.s(44) } else { 0 };
        let fixed = pad * 2 + title_h + ui.s(8) + field_h + ui.s(16) + ui.s(32);
        // Texto comprido nunca empurra os botões para fora da janela.
        let room = (ui.g.h - ui.s(20) - fixed).max(0);
        let st = ui.st(ui.t.muted);
        let line_h = ui.s(21);
        let lines = ui.wrap_most(&self.body, st, w - pad * 2, ((room - ui.s(6)) / line_h).max(1) as usize);
        let body_h = if self.body.is_empty() { 0 } else { lines.len() as i32 * line_h + ui.s(6) };
        let detail_h = if self.detail.is_empty() {
            0
        } else {
            let most = ui.s(170).max(ui.g.h * 2 / 5);
            (ui.raw_h(&mut self.detail, w - pad * 2 - ui.s(24)).min(most) + ui.s(16)).min((room - body_h).max(ui.s(52)))
        };
        let h = fixed + body_h + detail_h;
        let r = Rect::new((ui.g.w - w) / 2, ((ui.g.h - h) / 3).max(ui.s(10)), w, h);
        let all = Rect::new(0, 0, ui.g.w, ui.g.h);
        ui.enter(all);
        ui.g.rect(all, if ui.t.dark { 0x7000_0000 } else { 0x3800_0000 });
        ui.panel_box(r, ui.s(8));
        let mut a = r.inset(pad, pad);
        let mut top = a.cut_top(title_h);
        if let Some((i, bad)) = self.icon {
            let c = if bad { ui.t.warn } else { ui.t.accent };
            ui.icon(Rect { w: ui.s(20), h: ui.s(24), ..top }, i, 18, c);
            top.cut_left(lead);
        }
        for l in &title {
            ui.text_in(top.cut_top(ui.s(24)), l, st_title, Align::Left);
        }
        a.cut_top(ui.s(8));
        for l in &lines {
            if body_h > 0 {
                let row = a.cut_top(line_h);
                ui.text_in(row, l, st, Align::Left);
            }
        }
        if body_h > 0 {
            a.cut_top(ui.s(6));
        }
        if detail_h > 0 {
            let b = a.cut_top(detail_h);
            ui.g.round_border(b, ui.s(4), ui.t.paper, ui.t.border, 1);
            let mut view = b.inset(ui.s(10), ui.s(8));
            view.cut_right(ui.s(4));
            ui.raw(0x00d1_0002, view, &mut self.detail);
        }
        if let Some((f, hint)) = &mut self.field {
            let b = a.cut_top(ui.s(44)).centered(w - pad * 2, ui.s(32));
            ui.g.round_border(b, ui.s(4), ui.t.paper, ui.t.accent, 1);
            let hint = hint.clone();
            ui.field(b.inset(ui.s(10), ui.s(4)), f, true, &hint, 14.0);
        }
        // O principal é o último, na direita.
        let mut row = Rect::new(r.x + pad, r.bottom() - pad - ui.s(32), r.w - pad * 2, ui.s(32));
        let ready = self.field.as_ref().is_none_or(|f| !f.0.text().trim().is_empty());
        let mut hit = None;
        let n = self.buttons.len();
        for i in (0..n).rev() {
            let (label, look) = (self.buttons[i].0.clone(), self.buttons[i].1);
            let bw = (ui.button_w(&label, false, 14.0) + ui.s(16)).max(ui.s(84));
            let b = row.cut_right(bw);
            row.cut_right(ui.s(8));
            let main = matches!(look, Look::Primary | Look::Danger);
            if ui.button(b, &label, None, look, !main || ready) && !self.fresh {
                hit = Some(i);
            }
        }
        let mut keep = true;
        if ui.inp.plain(vk::ENTER) && ready {
            hit = (0..n).rev().find(|i| self.buttons[*i].2.is_some());
        }
        if ui.inp.plain(vk::ESC) {
            keep = false;
        }
        if !ui.inp.down[LEFT] {
            self.fresh = false;
        }
        ui.leave();
        if let Some(i) = hit {
            if let Some(f) = self.buttons[i].2.take() {
                let s = self.field.as_ref().map_or(String::new(), |f| f.0.text().trim().to_owned());
                acts.add(move |a| f(a, &s));
            }
            return false;
        }
        keep
    }
}

// ---- avisos ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Good,
    Info,
    Bad,
}

pub struct Toast {
    pub tone: Tone,
    pub title: String,
    pub detail: String,
    /// Texto técnico: fica atrás do "Ver tudo".
    raw: String,
    pub action: Option<(String, Do)>,
    until: Instant,
}

impl Toast {
    pub fn new(tone: Tone, title: impl Into<String>) -> Self {
        let secs = if tone == Tone::Bad { 14 } else { 5 };
        Self { tone, title: title.into(), detail: String::new(), raw: String::new(), action: None, until: Instant::now() + Duration::from_secs(secs) }
    }
    pub fn detail(mut self, s: impl Into<String>) -> Self {
        self.detail = s.into();
        if !self.detail.is_empty() {
            self.until += Duration::from_secs(4);
        }
        self
    }
    pub fn raw(mut self, s: impl Into<String>) -> Self {
        self.raw = s.into();
        self
    }
    pub fn action(mut self, label: &str, f: impl FnOnce(&mut App) + 'static) -> Self {
        self.action = Some((label.into(), Box::new(f)));
        self.until += Duration::from_secs(8);
        self
    }
}

/// Desenha os avisos empilhados no canto de baixo, à direita.
pub fn draw_toasts(list: &mut Vec<Toast>, ui: &mut Ui, acts: &mut Acts, bottom: i32) {
    let w = ui.s(380).min(ui.g.w - ui.s(40));
    let mut y = bottom - ui.s(12);
    let mut gone = None;
    for i in (0..list.len()).rev() {
        let t = &mut list[i];
        let st = ui.st(ui.t.text);
        let sd = ui.small(ui.t.muted);
        let text_w = w - ui.s(76);
        let title = ui.wrap_most(&t.title, st, text_w, 5);
        // Três linhas bastam aqui: o resto aparece em "Ver tudo".
        let part = t.detail.char_indices().nth(600).map_or(t.detail.as_str(), |(i, _)| &t.detail[..i]);
        let mut detail = if part.is_empty() { Vec::new() } else { ui.wrap(part, sd, text_w) };
        let more = !t.raw.is_empty() || detail.len() > 3;
        if detail.len() > 3 {
            detail.truncate(3);
            if let Some(l) = detail.last_mut() {
                l.push('…');
            }
        }
        let act_h = if t.action.is_some() || more { ui.s(34) } else { 0 };
        let h = ui.s(22) + title.len() as i32 * ui.s(20) + detail.len() as i32 * ui.s(17) + act_h;
        y -= h;
        let r = Rect::new(ui.g.w - w - ui.s(16), y, w, h);
        y -= ui.s(8);
        if r.y < ui.s(40) {
            break;
        }
        ui.enter(r);
        ui.panel_box(r, ui.s(6));
        let (ic, c) = match t.tone {
            Tone::Good => (icon::I_CIRCLE_CHECK, ui.t.ok),
            Tone::Info => (icon::I_INFO, ui.t.accent),
            Tone::Bad => (icon::I_CIRCLE_X, ui.t.error),
        };
        ui.g.rect(Rect::new(r.x + 1, r.y + ui.s(6), ui.s(3), r.h - ui.s(12)), c);
        ui.icon(Rect::new(r.x + ui.s(12), r.y + ui.s(11), ui.s(18), ui.s(20)), ic, 16, c);
        let mut a = Rect::new(r.x + ui.s(38), r.y + ui.s(11), text_w, h);
        for l in &title {
            let row = a.cut_top(ui.s(20));
            ui.text_in(row, l, st, Align::Left);
        }
        for l in &detail {
            let row = a.cut_top(ui.s(17));
            ui.text_in(row, l, sd, Align::Left);
        }
        if act_h > 0 {
            a.cut_top(ui.s(6));
            let mut row = Rect { h: ui.s(24), ..a };
            if let Some((label, _)) = &t.action {
                let bw = ui.button_w(label, false, 12.0) + ui.s(6);
                let label = label.clone();
                if ui.button(row.cut_left(bw), &label, None, Look::Soft, true)
                    && let Some((_, f)) = t.action.take()
                {
                    acts.0.push(f);
                    gone = Some(i);
                }
                row.cut_left(ui.s(6));
            }
            if more {
                let bw = ui.button_w("Ver tudo", false, 12.0) + ui.s(6);
                if ui.button(row.cut_left(bw), "Ver tudo", None, Look::Ghost, true) {
                    let (title, detail) = (t.title.clone(), if t.raw.is_empty() { t.detail.clone() } else { t.raw.clone() });
                    acts.add(move |app| {
                        let copy = detail.clone();
                        app.modal = Some(
                            Modal::new(title, "").detail(&detail).button("Copiar", Look::Soft, move |_, _| crate::sys::clipboard_set(&copy)).cancel("Fechar"),
                        );
                    });
                    gone = Some(i);
                }
            }
        }
        if ui.icon_btn(Rect::new(r.right() - ui.s(30), r.y + ui.s(8), ui.s(22), ui.s(22)), icon::I_X, false, "", "") {
            gone = Some(i);
        }
        if ui.over(r) {
            // Lendo: não some debaixo do mouse.
            t.until = t.until.max(ui.now + Duration::from_secs(3));
        }
        if ui.now >= t.until {
            gone = Some(i);
        } else {
            ui.wake_at(t.until);
        }
        ui.leave();
    }
    if let Some(i) = gone {
        list.remove(i);
        ui.again = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best<'a>(q: &str, v: &[&'a str]) -> Option<&'a str> {
        let q = Query::new(q);
        v.iter().filter_map(|s| q.score(s).map(|x| (x.0, *s))).max_by_key(|x| x.0).map(|x| x.1)
    }

    #[test]
    fn acha_sem_acento_e_abreviado() {
        let v = ["Configurações", "Trocar de ramo…", "Puxar do GitHub (Pull)", "Enviar para o GitHub (Push)", "Novo terminal"];
        assert_eq!(best("configuracoes", &v), Some("Configurações"));
        assert_eq!(best("ramo", &v), Some("Trocar de ramo…"));
        assert_eq!(best("pull", &v), Some("Puxar do GitHub (Pull)"));
        assert_eq!(best("nt", &v), Some("Novo terminal"));
        assert_eq!(best("terminal novo", &v), Some("Novo terminal"), "ordem das palavras não importa");
        assert_eq!(best("zzz", &v), None);
    }

    #[test]
    fn nome_do_arquivo_vale_mais_que_a_pasta() {
        let v = ["src/app/view/list.ts", "src/list/app.ts", "docs/applied.md"];
        assert_eq!(best("app.ts", &v), Some("src/list/app.ts"));
        assert_eq!(best("list", &v), Some("src/app/view/list.ts"));
        assert_eq!(best("src\\list", &v), Some("src/list/app.ts"));
    }

    #[test]
    fn posicoes_sao_validas() {
        let q = Query::new("cao");
        let (_, h) = q.score("Ação e Coração").unwrap();
        for p in h {
            assert!("Ação e Coração".is_char_boundary(p as usize));
        }
    }
}
