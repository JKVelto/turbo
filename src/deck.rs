//! O meio da tela: abas, o arquivo ou as diferenças, e os terminais.

use crate::app::{App, Ctx, Focus};
use crate::cmd;
use crate::diffview::What;
use crate::editor;
use crate::geom::{Color, Rect, with_alpha};
use crate::git::{self, Fix, Kind};
use crate::guard;
use crate::icon::{self, Icon};
use crate::pop::Menu;
use crate::space::{Body, Space};
use crate::sys;
use crate::term::{Asked, Term};
use crate::theme::Theme;
use crate::ui::{Align, Cursor, Look, MIDDLE, Style, Ui, clock_ms, vk};
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

/// O que está acontecendo nos terminais que não estão à vista.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Life {
    Quiet,
    /// Escrevendo sem parar.
    Working,
    /// Escreveu algo e parou: ninguém viu ainda.
    News,
    /// Tocou o sino: está chamando.
    Bell,
}

impl Life {
    pub fn of(t: &Term, now: Instant) -> Self {
        if t.bell {
            Self::Bell
        } else if !t.fresh() {
            Self::Quiet
        } else if t.working(now) {
            Self::Working
        } else {
            Self::News
        }
    }
    pub fn color(self, t: &Theme) -> Option<Color> {
        match self {
            Self::Quiet => None,
            Self::Working => Some(t.ok),
            Self::News => Some(t.accent),
            Self::Bell => Some(t.brand),
        }
    }
    pub fn say(self) -> &'static str {
        match self {
            Self::Quiet => "",
            Self::Working => "   trabalhando no terminal",
            Self::News => "   o terminal parou e tem novidade",
            Self::Bell => "   o terminal está chamando",
        }
    }
}

pub fn life(terms: &[Term], now: Instant) -> Life {
    terms.iter().map(|t| Life::of(t, now)).max().unwrap_or(Life::Quiet)
}

/// Transparência que sobe e desce devagar, como uma respiração.
pub fn beat(ui: &mut Ui) -> u32 {
    let x = (clock_ms() % 1400) as f32 / 1400.0 * std::f32::consts::TAU;
    ui.wake_at(ui.now + std::time::Duration::from_millis(110));
    (150.0 + 105.0 * x.cos()) as u32
}

pub fn draw(cx: &mut Ctx, s: &mut Space, mut r: Rect) {
    if s.tabs.is_empty() {
        if s.term_open {
            terminals(cx, s, r);
        } else {
            s.term_rect = r;
            nothing(cx, r);
        }
        return;
    }
    let bar = r.cut_top(cx.ui.s(32));
    tab_bar(cx, s, bar);
    if !s.term_open {
        body(cx, s, r);
        return;
    }
    if s.term_max {
        terminals(cx, s, r);
        return;
    }
    let side = cx.set.term_side;
    let total = if side { r.w } else { r.h };
    let least = cx.ui.s(if side { 260 } else { 110 }).min(total / 2);
    let part = ((total as f32 * cx.mem.term_share) as i32).clamp(least, total - least);
    let (code, term, grab) = if side {
        let t = r.cut_right(part);
        (r, t, Rect::new(t.x - cx.ui.s(3), t.y, cx.ui.s(7), t.h))
    } else {
        let t = r.cut_bottom(part);
        (r, t, Rect::new(t.x, t.y - cx.ui.s(3), t.w, cx.ui.s(7)))
    };
    let k = cx.ui.k;
    if let Some(v) = cx.ui.splitter(2, grab, !side, (total - part) as f32 / k) {
        cx.mem.term_share = (1.0 - v * k / total as f32).clamp(0.12, 0.88);
        cx.acts.add(App::remember);
    }
    body(cx, s, code);
    let line = if side { Rect::new(term.x, term.y, 1, term.h) } else { Rect::new(term.x, term.y, term.w, 1) };
    let inner = if side { Rect::new(term.x + 1, term.y, term.w - 1, term.h) } else { Rect::new(term.x, term.y + 1, term.w, term.h - 1) };
    terminals(cx, s, inner);
    cx.ui.g.rect(line, cx.ui.t.border);
}

/// Fundo e risco de uma aba. Devolve o miolo já recuado.
fn tab_face(ui: &mut Ui, r: Rect, on: bool, focused: bool) -> Rect {
    let t = &ui.t;
    let (paper, dim, border) = (t.paper, t.panel_dim, t.border);
    let bg = if on {
        paper
    } else if ui.over(r) {
        ui.t.hover
    } else {
        dim
    };
    ui.g.rect(r, bg);
    ui.g.rect(Rect::new(r.right() - 1, r.y, 1, r.h), border);
    if on {
        if focused {
            ui.g.rect(Rect::new(r.x, r.y, r.w - 1, ui.s(2)), ui.t.accent);
        }
    } else {
        ui.g.rect(Rect::new(r.x, r.bottom() - 1, r.w, 1), border);
    }
    r.inset(ui.s(10), 0)
}

fn tab_bar(cx: &mut Ctx, s: &mut Space, bar: Rect) {
    let ui = &mut *cx.ui;
    let t = ui.t.clone();
    ui.g.rect(bar, t.panel_dim);
    ui.g.rect(Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), t.border);
    let st = ui.st(t.text);
    let sm = ui.small(t.faint);
    // Dois arquivos com o mesmo nome: mostra também a pasta de cada um.
    let mut seen: HashMap<String, usize> = HashMap::new();
    for x in &s.tabs {
        *seen.entry(x.title()).or_default() += 1;
    }
    let names: Vec<(String, String)> = s
        .tabs
        .iter()
        .map(|x| {
            let n = x.title();
            let dir = x
                .file()
                .filter(|_| seen.get(&n).is_some_and(|c| *c > 1))
                .and_then(|e| e.path.parent()?.file_name().map(|f| f.to_string_lossy().into_owned()))
                .unwrap_or_default();
            (n, dir)
        })
        .collect();
    let widths: Vec<i32> = names
        .iter()
        .map(|(n, d)| {
            let extra = if d.is_empty() { 0 } else { ui.width(d, sm) + ui.s(6) };
            (ui.width(n, st) + extra + ui.s(66)).min(ui.s(280))
        })
        .collect();
    let total: i32 = widths.iter().sum();
    if ui.over(bar) && (ui.inp.wheel != 0.0 || ui.inp.hwheel != 0.0) {
        s.tab_off.to += (ui.inp.hwheel - ui.inp.wheel) * 90.0;
        ui.inp.wheel = 0.0;
        ui.inp.hwheel = 0.0;
    }
    // Trocou de aba: garante que ela apareça.
    if s.tab_shown != Some(s.tab) {
        s.tab_shown = Some(s.tab);
        let a: i32 = widths[..s.tab.min(widths.len())].iter().sum();
        let w = widths.get(s.tab).copied().unwrap_or(0);
        s.tab_off.reveal(a as f32, (a + w) as f32, bar.w as f32);
    }
    let off = ui.glide(&mut s.tab_off, (total - bar.w).max(0) as f32);
    ui.g.push_clip(bar);
    let mut x = bar.x - off;
    let focused = cx.focus == Some(Focus::Tab);
    for (i, tab) in s.tabs.iter().enumerate() {
        let r = Rect::new(x, bar.y, widths[i], bar.h);
        x += widths[i];
        if r.right() < bar.x || r.x > bar.right() {
            continue;
        }
        let on = i == s.tab && !s.term_max;
        let mut c = tab_face(ui, r, on, focused);
        let kind = tab.file().and_then(|e| s.repo.as_ref()?.mark(&e.path, &s.path));
        match &tab.body {
            Body::File(e) => ui.file_icon(c.cut_left(ui.s(16)), icon::for_file(&e.name()), false),
            Body::Diff(d) => {
                let (i, col) = match d.what {
                    What::Work => (icon::I_FILE_DIFF, t.modified),
                    What::Commit(_) => (icon::I_GIT_COMMIT_HORIZONTAL, t.accent),
                    What::Stash(_) => (icon::I_ARCHIVE, t.accent),
                };
                ui.icon(c.cut_left(ui.s(16)), i, 14, col);
            }
        }
        c.cut_left(ui.s(6));
        let xb = c.cut_right(ui.s(18)).centered(ui.s(20), ui.s(20));
        c.cut_right(ui.s(4));
        let over = ui.over(r);
        let mut close = false;
        if over || on && !tab.dirty() {
            let hot = ui.over(xb);
            if hot {
                ui.g.round(xb, ui.s(3), t.active);
                ui.cursor = Cursor::Hand;
            }
            ui.icon(xb, icon::I_X, 13, if hot { t.text } else { t.faint });
            close = hot;
            if ui.clicked(xb) {
                cx.acts.add(move |a| a.close_tab(i));
            }
        } else if tab.dirty() {
            ui.g.disc(xb.cx() as f32, xb.cy() as f32, 3.5 * ui.k, t.accent);
        }
        let color = match kind {
            Some(Kind::Conflict) => t.conflict,
            Some(Kind::Added | Kind::Untracked) => t.added,
            Some(_) => t.modified,
            None if on => t.text,
            None => t.muted,
        };
        let st = Style { color: if tab.preview { with_alpha(color, 190) } else { color }, ..st };
        let w = ui.text_in(c, &names[i].0, st, Align::Left);
        c.cut_left(w + ui.s(6));
        if !names[i].1.is_empty() {
            ui.text_in(c, &names[i].1, sm, Align::Left);
        }
        if let Some(e) = tab.file() {
            ui.tip(r, &e.path.display().to_string(), "");
        }
        if ui.pressed(r) && !close {
            cx.acts.add(move |a| {
                a.show_tab(i);
            });
            if ui.inp.clicks == 2 {
                cx.acts.add(move |a| {
                    if let Some(t) = a.now_mut().and_then(|s| s.tabs.get_mut(i)) {
                        t.preview = false;
                    }
                });
            }
        }
        if over && ui.inp.pressed[MIDDLE] {
            cx.acts.add(move |a| a.close_tab(i));
        }
        if ui.right_clicked(r) {
            let (mx, my) = (ui.inp.mx, ui.inp.my);
            let path = tab.file().map(|e| e.path.clone());
            cx.acts.add(move |a| {
                let mut m = Menu::new(mx, my)
                    .item("Fechar", "Ctrl+W", icon::I_X, move |a| a.close_tab(i))
                    .plain("Fechar as outras", "", move |a| a.close_tabs(|n| n != i))
                    .plain("Fechar as da direita", "", move |a| a.close_tabs(|n| n > i))
                    .plain("Fechar todas", "", |a| a.close_tabs(|_| true));
                if let Some(p) = path {
                    let (p1, p2) = (p.clone(), p.clone());
                    m = m.sep().item("Copiar caminho", "", icon::I_COPY, move |_| sys::clipboard_set(&p1.display().to_string())).item(
                        "Mostrar no Explorador",
                        "",
                        icon::I_FOLDER_SEARCH,
                        move |_| sys::reveal(&p2),
                    );
                }
                a.menu = Some(m);
            });
        }
    }
    ui.g.pop_clip();
}

/// Faixa de aviso no alto do arquivo, com botões. Devolve o botão apertado.
fn banner(ui: &mut Ui, r: Rect, i: Icon, color: Color, text: &str, buttons: &[&str]) -> Option<usize> {
    ui.g.rect(r, ui.t.panel);
    ui.g.rect(r, with_alpha(color, 30));
    ui.g.rect(Rect::new(r.x, r.bottom() - 1, r.w, 1), ui.t.border_soft);
    let mut b = r.inset(ui.s(12), 0);
    ui.icon(b.cut_left(ui.s(16)), i, 15, color);
    b.cut_left(ui.s(8));
    let mut out = None;
    for (n, l) in buttons.iter().enumerate().rev() {
        let w = ui.button_w(l, false, 12.0) + ui.s(4);
        if ui.button(b.cut_right(w).centered(w, ui.s(24)), l, None, Look::Soft, true) {
            out = Some(n);
        }
        b.cut_right(ui.s(6));
    }
    let st = ui.st(ui.t.text);
    ui.text_in(b, text, st, Align::Left);
    out
}

fn body(cx: &mut Ctx, s: &mut Space, mut r: Rect) {
    let focused = cx.focus == Some(Focus::Tab);
    let size = cx.set.code_size;
    let rel = s.shown_path().and_then(|p| s.rel(&p));
    let change = rel.as_ref().and_then(|p| s.repo.as_ref()?.st.files.iter().find(|f| f.path == *p).cloned());
    let midway = s.repo.as_ref().and_then(|x| x.st.midway);
    let st = s.repo.as_ref().map(|x| &x.st);
    let Some(tab) = s.tabs.get_mut(s.tab) else { return };
    match &mut tab.body {
        Body::File(e) => {
            if e.conflict {
                let b = r.cut_top(cx.ui.s(38));
                let warn = cx.ui.t.warn;
                match banner(
                    cx.ui,
                    b,
                    icon::I_TRIANGLE_EXCLAMATION_POINT,
                    warn,
                    "Este arquivo mudou fora do Turbo enquanto você editava",
                    &["Ficar com o de fora", "Ficar com o meu"],
                ) {
                    Some(0) => e.reload(),
                    Some(1) => e.conflict = false,
                    _ => {}
                }
            }
            let left = if e.is_text() { e.clashes() } else { 0 };
            let hurt = change.as_ref().is_some_and(|c| c.kind == Kind::Conflict);
            if (hurt || left > 0)
                && let Some(p) = rel.clone()
            {
                e.sides = git::sides(midway);
                clash_banner(cx, e, p, left, midway, r.cut_top(cx.ui.s(38)));
            }
            match e.draw(cx.ui, r, focused, size) {
                editor::Asked::Nothing => {}
                editor::Asked::Focus => cx.acts.add(|a| a.focus = Focus::Tab),
                editor::Asked::Menu => {
                    let (x, y) = (cx.ui.inp.mx, cx.ui.inp.my);
                    let changed = change.is_some().then_some(rel).flatten();
                    let p = e.path.clone();
                    let (sel, wrap) = (e.t.has_sel(), e.is_text().then_some(e.wrap));
                    cx.acts.add(move |a| {
                        a.focus = Focus::Tab;
                        a.menu = Some(edit_menu(x, y, sel, wrap, changed, &p));
                    });
                }
            }
        }
        Body::Diff(d) => {
            d.draw(cx.ui, cx.acts, r, focused, cx.set.split_diff, size, st);
            if cx.ui.pressed(r) {
                cx.acts.add(|a| a.focus = Focus::Tab);
            }
        }
    }
}

/// O que falta decidir num arquivo em conflito.
fn clash_banner(cx: &mut Ctx, e: &mut editor::Editor, path: String, left: usize, midway: Option<git::Midway>, b: Rect) {
    let (hot, ok) = (cx.ui.t.conflict, cx.ui.t.ok);
    let [up, down] = e.sides;
    if left == 1 {
        banner(cx.ui, b, icon::I_GIT_MERGE, hot, "Este trecho mudou nos dois lados. Escolha o que fica", &[]);
    } else if left > 1 {
        let text = format!("{left} trechos mudaram nos dois lados. Escolha o que fica em cada um");
        match banner(cx.ui, b, icon::I_GIT_MERGE, hot, &text, &["Ir para o próximo", &format!("Em todos, {up}"), &format!("Em todos, {down}")]) {
            Some(0) => e.next_clash(),
            Some(n) => e.resolve(None, n - 1),
            None => return,
        }
        cx.acts.add(|a| a.focus = Focus::Tab);
    } else if e.had_clash {
        if banner(cx.ui, b, icon::I_CIRCLE_CHECK, ok, "Tudo decidido neste arquivo. Salvar conclui", &["Concluir este arquivo"]).is_some() {
            cx.acts.add(App::save);
        }
    } else {
        // Sem marcas dentro: imagem, ou apagado de um lado e mudado do outro.
        match banner(
            cx.ui,
            b,
            icon::I_GIT_MERGE,
            hot,
            "Este arquivo mudou nos dois lados",
            &[&format!("Ficar com {up}"), &format!("Ficar com {down}"), "Já resolvi"],
        ) {
            Some(n @ (0 | 1)) => cx.acts.add(move |a| a.take_side(path, n == 0, midway)),
            Some(_) => cx.acts.add(move |a| {
                a.save();
                a.stage_paths(vec![path], true);
            }),
            None => {}
        }
    }
}

/// `wrap`: se as linhas estão quebradas, ou nada quando não é texto.
fn edit_menu(x: i32, y: i32, sel: bool, wrap: Option<bool>, changed: Option<String>, p: &Path) -> Menu {
    let text = wrap.is_some();
    let key = |c: char| move |a: &mut App| a.press(c as u16, crate::ui::Mods { ctrl: true, ..Default::default() });
    let mut m = Menu::new(x, y)
        .item("Recortar", "Ctrl+X", icon::I_SCISSORS, key('X'))
        .only_if(sel && text)
        .item("Copiar", "Ctrl+C", icon::I_COPY, key('C'))
        .only_if(text)
        .item("Colar", "Ctrl+V", icon::I_CLIPBOARD_PASTE, key('V'))
        .only_if(text)
        .plain("Selecionar tudo", "Ctrl+A", key('A'))
        .only_if(text)
        .sep()
        .item("Procurar", "Ctrl+F", icon::I_SEARCH, key('F'))
        .only_if(text)
        .check("Quebrar linhas compridas", wrap == Some(true), cmd::flip_wrap)
        .only_if(text);
    if let Some(c) = changed {
        m = m.item("Ver o que mudou neste arquivo", "", icon::I_FILE_DIFF, move |a| a.open_diff(What::Work, "Mudanças", Some(&c)));
    }
    let (p1, p2, p3) = (p.display().to_string(), p.to_owned(), p.to_owned());
    m.sep()
        .item("Copiar caminho", "", icon::I_COPY, move |_| sys::clipboard_set(&p1))
        .item("Mostrar no Explorador", "", icon::I_FOLDER_SEARCH, move |_| sys::reveal(&p2))
        .item("Abrir com o programa padrão", "", icon::I_EXTERNAL_LINK, move |a| a.open_outside(p3))
}

// ---- terminais ----

fn terminals(cx: &mut Ctx, s: &mut Space, mut r: Rect) {
    let bar = r.cut_top(cx.ui.s(32));
    s.term_rect = r;
    if !s.term_born {
        s.term_born = true;
        // Muito terminal enfeitado chama o git sozinho para mostrar o ramo, e lá as travas daqui não valem.
        s.term_held = s.terms.is_empty() && !guard::pending(&s.path).is_empty();
        if s.terms.is_empty() && !s.term_held {
            cx.acts.add(|a| {
                let was = a.focus;
                a.new_terminal(None, None, None);
                // Nasceu sozinho: não tira o teclado de quem já estava usando outra coisa.
                if matches!(was, Focus::Commit | Focus::Search) {
                    a.focus = was;
                }
            });
        }
    }
    let focused = cx.focus == Some(Focus::Term);
    let ui = &mut *cx.ui;
    let t = ui.t.clone();
    ui.g.rect(bar, t.panel_dim);
    ui.g.rect(Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), t.border);
    let mut b = bar;
    b.cut_right(ui.s(4));
    let alone = s.tabs.is_empty();
    if !alone {
        for (i, tip, keys, k) in [
            (icon::I_X, "Esconder o terminal", "Ctrl+J", 0),
            (
                if s.term_max { icon::I_MINIMIZE_2 } else { icon::I_MAXIMIZE_2 },
                if s.term_max { "Voltar ao tamanho normal" } else { "Só o terminal" },
                "Shift+Esc",
                1,
            ),
            (if cx.set.term_side { icon::I_PANEL_BOTTOM } else { icon::I_PANEL_RIGHT }, if cx.set.term_side { "Pôr embaixo" } else { "Pôr ao lado" }, "", 2),
        ] {
            if ui.icon_btn(b.cut_right(ui.s(28)).centered(ui.s(24), ui.s(24)), i, false, tip, keys) {
                match k {
                    0 => {
                        s.term_open = false;
                        s.term_max = false;
                        cx.acts.add(App::back_to_work);
                    }
                    1 => s.term_max = !s.term_max,
                    _ => cx.acts.add(|a| {
                        a.set.term_side = !a.set.term_side;
                        a.set.save();
                    }),
                }
            }
        }
    }
    let st = ui.st(t.text);
    let mut used: HashMap<String, usize> = HashMap::new();
    let names: Vec<String> = s
        .terms
        .iter()
        .map(|x| {
            let n = x.name();
            let c = used.entry(n.clone()).or_default();
            *c += 1;
            if *c > 1 { format!("{n} {c}") } else { n }
        })
        .collect();
    let want: Vec<i32> = names.iter().map(|n| (ui.width(n, st) + ui.s(68)).clamp(ui.s(110), ui.s(230))).collect();
    let total: i32 = want.iter().sum();
    let room = b.w - ui.s(56);
    let mut x = b.x;
    let now = ui.now;
    for (i, name) in names.iter().enumerate() {
        let w = if total <= room { want[i] } else { (i64::from(want[i]) * i64::from(room) / i64::from(total)) as i32 };
        let r = Rect::new(x, bar.y, w, bar.h);
        x += w;
        let on = i == s.term;
        let mut c = tab_face(ui, r, on, focused);
        let term = &s.terms[i];
        let l = Life::of(term, now);
        ui.icon(c.cut_left(ui.s(16)), icon::I_SQUARE_TERMINAL, 14, l.color(&t).unwrap_or(if on { t.muted } else { t.faint }));
        c.cut_left(ui.s(6));
        let xb = c.cut_right(ui.s(16)).centered(ui.s(20), ui.s(20));
        let mut close = false;
        if ui.over(r) || on {
            let hot = ui.over(xb);
            if hot {
                ui.g.round(xb, ui.s(3), t.active);
                ui.cursor = Cursor::Hand;
                close = true;
            }
            ui.icon(xb, icon::I_X, 13, if hot { t.text } else { t.faint });
            if ui.clicked(xb) {
                cx.acts.add(move |a| a.close_term(i));
            }
        } else if let Some(col) = l.color(&t) {
            let a = if l == Life::Working { beat(ui) } else { 255 };
            ui.g.disc(xb.cx() as f32, xb.cy() as f32, 3.2 * ui.k, with_alpha(col, a));
        }
        ui.text_in(c, name, Style { color: if on { t.text } else { t.muted }, ..st }, Align::Left);
        ui.tip(r, &format!("{}   em {}{}", term.shell.name, term.cwd.display(), l.say()), "");
        if ui.pressed(r) && !close {
            s.term = i;
            cx.acts.add(|a| a.focus = Focus::Term);
        }
        if ui.over(r) && ui.inp.pressed[MIDDLE] {
            cx.acts.add(move |a| a.close_term(i));
        }
        if ui.right_clicked(r) {
            let (mx, my) = (ui.inp.mx, ui.inp.my);
            let label = name.clone();
            cx.acts.add(move |a| {
                a.menu = Some(
                    Menu::new(mx, my)
                        .item("Mudar o nome…", "", icon::I_PENCIL, move |a| a.ask_term_name(i, &label))
                        .item("Novo terminal", "Ctrl+Shift+T", icon::I_PLUS, |a| a.new_terminal(None, None, None))
                        .sep()
                        .item("Fechar", "Ctrl+Shift+W", icon::I_X, move |a| a.close_term(i)),
                );
            });
        }
    }
    let plus = Rect::new(x + ui.s(3), bar.y, ui.s(26), bar.h).centered(ui.s(24), ui.s(24));
    if ui.icon_btn(plus, icon::I_PLUS, false, "Novo terminal", "Ctrl+Shift+T") {
        cx.acts.add(|a| a.new_terminal(None, None, None));
    }
    let more = Rect::new(plus.right(), bar.y, ui.s(20), bar.h).centered(ui.s(18), ui.s(24));
    if ui.icon_btn(more, icon::I_CHEVRON_DOWN, false, "Escolher o tipo de terminal", "") {
        cx.acts.add(move |a| a.shell_menu(more.x, more.bottom() + 4));
    }

    let size = cx.set.term_size;
    let on = s.term;
    let Some(term) = s.terms.get_mut(on) else {
        ui.g.rect(r, t.paper);
        if s.term_held {
            let (id, b) = (s.id, r.cut_top(ui.s(38)));
            let msg = "O terminal espera você dizer se confia neste projeto";
            match banner(ui, b, icon::I_TRIANGLE_EXCLAMATION_POINT, t.warn, msg, &["Ver e decidir", "Abrir assim mesmo"]) {
                Some(0) => cx.acts.add(move |a| a.mend(id, Fix::Rely)),
                Some(_) => cx.acts.add(|a| a.new_terminal(None, None, None)),
                None => {}
            }
        }
        return;
    };
    let ended = term.exited();
    if let Some(code) = ended {
        let b = r.cut_top(ui.s(38));
        let again = (term.label.clone(), term.shell.clone(), term.cwd.clone());
        let msg = format!("O programa terminou com o código {code}");
        match banner(ui, b, icon::I_CIRCLE_STOP, t.warn, &msg, &["Abrir de novo", "Fechar"]) {
            Some(0) => cx.acts.add(move |a| {
                a.close_term(on);
                a.new_terminal(Some(again.1), Some(again.2), None);
            }),
            Some(1) => cx.acts.add(move |a| a.close_term(on)),
            _ => {}
        }
        if focused && ui.inp.plain(vk::ENTER) {
            cx.acts.add(move |a| a.close_term(on));
        }
    } else if focused {
        term.keys(&mut ui.inp);
    }
    if let Some(s) = term.held() {
        let id = term.id;
        cx.acts.add(move |a| a.ask_paste(id, s));
    }
    match term.draw(ui, r, focused, size) {
        Asked::Nothing => {}
        Asked::Focus => cx.acts.add(|a| a.focus = Focus::Term),
        Asked::Open(l) => cx.acts.add(move |a| a.open_link(&l)),
        Asked::Menu => {
            let (x, y) = (ui.inp.mx, ui.inp.my);
            let sel = term.has_selection();
            cx.acts.add(move |a| {
                a.focus = Focus::Term;
                let with = |f: fn(&Term)| {
                    move |a: &mut App| {
                        if let Some(t) = a.now().and_then(|s| s.terms.get(s.term)) {
                            f(t);
                        }
                    }
                };
                a.menu = Some(
                    Menu::new(x, y)
                        .item(
                            "Copiar",
                            "Ctrl+C",
                            icon::I_COPY,
                            with(|t| {
                                t.copy();
                            }),
                        )
                        .only_if(sel)
                        .item("Colar", "Ctrl+V", icon::I_CLIPBOARD_PASTE, with(Term::paste_clipboard))
                        .plain("Selecionar tudo", "", with(Term::select_all))
                        .item("Limpar", "", icon::I_ERASER, with(Term::clear))
                        .sep()
                        .item("Novo terminal", "Ctrl+Shift+T", icon::I_PLUS, |a| a.new_terminal(None, None, None))
                        .item("Fechar este terminal", "Ctrl+Shift+W", icon::I_X, move |a| a.close_term(on)),
                );
            });
        }
    }
}

/// Nada aberto: os quatro caminhos mais usados.
fn nothing(cx: &mut Ctx, r: Rect) {
    let ui = &mut *cx.ui;
    ui.g.rect(r, ui.t.paper);
    let (w, rh) = (ui.s(340), ui.s(36));
    let c = r.centered(w, rh * 5 + ui.s(70));
    logo(ui, c.x + w / 2 - ui.s(24), c.y, ui.s(48));
    let mut y = c.y + ui.s(76);
    type Go = fn(&mut App);
    let list: [(Icon, &str, &str, Go); 5] = [
        (icon::I_SQUARE_TERMINAL, "Abrir o terminal", "Ctrl+J", App::toggle_term),
        (icon::I_FILE_DIFF, "Ver o que mudou", "Ctrl+Shift+D", cmd::see_changes),
        (icon::I_FILE_SEARCH, "Ir para um arquivo", "Ctrl+P", cmd::pick_file),
        (icon::I_GAUGE, "Garagem", "Ctrl+Shift+H", App::show_garage),
        (icon::I_COMMAND, "Todos os comandos", "Ctrl+Shift+P", cmd::palette),
    ];
    for (i, label, keys, f) in list {
        let b = Rect::new(c.x, y, w, rh);
        y += rh;
        if ui.over(b) {
            ui.g.round(b, ui.s(5), ui.t.hover);
            ui.cursor = Cursor::Hand;
        }
        let mut a = b.inset(ui.s(12), 0);
        ui.icon(a.cut_left(ui.s(18)), i, 15, ui.t.muted);
        a.cut_left(ui.s(10));
        let st = ui.st(ui.t.text);
        ui.text_in(a, label, st, Align::Left);
        ui.keycap(a.right(), a.cy(), keys);
        if ui.clicked(b) {
            cx.acts.add(f);
        }
    }
}

/// A marca: três faixas inclinadas que aceleram para a direita, formando um T deitado no vento.
pub fn logo(ui: &mut Ui, x: i32, y: i32, size: i32) {
    ui.g.icon(x, y, size, icon::I_TURBO, ui.t.brand);
}
