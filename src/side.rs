//! Painel do Git: o que mudou, a mensagem do commit, puxar e enviar, e o histórico.

use crate::app::{App, Ctx, Focus};
use crate::diffview::What;
use crate::geom::{Color, Rect, with_alpha};
use crate::git::{self, Change, Commit, Kind, Midway, Staged, Status};
use crate::guard;
use crate::icon::{self, Icon};
use crate::pop::{Menu, Modal};
use crate::space::{Repo, Space, mend_label};
use crate::sys;
use crate::ui::{Align, Check, Cursor, Look, Style, Ui, vk};
use std::sync::atomic::Ordering;

/// O que falta para ficar em dia com o GitHub.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sync {
    Publish,
    Pull(u32),
    Push(u32),
    Both(u32, u32),
    Fetch,
}

impl Sync {
    pub fn of(r: &Repo) -> Option<Self> {
        Self::from(&r.st)
    }
    fn from(st: &Status) -> Option<Self> {
        if st.empty || st.branch.is_none() {
            return None;
        }
        if st.upstream.is_none() || st.gone {
            return Some(Self::Publish);
        }
        Some(match (st.behind, st.ahead) {
            (0, 0) => Self::Fetch,
            (b, 0) => Self::Pull(b),
            (0, a) => Self::Push(a),
            (b, a) => Self::Both(b, a),
        })
    }
    fn icon(self) -> Icon {
        match self {
            Self::Publish => icon::I_CLOUD_UPLOAD,
            Self::Pull(_) => icon::I_ARROW_DOWN,
            Self::Push(_) => icon::I_ARROW_UP,
            Self::Both(..) => icon::I_ARROW_DOWN_UP,
            Self::Fetch => icon::I_REFRESH_CW,
        }
    }
    /// Para a barra de título: só o ícone e os números.
    pub fn short(self) -> (Icon, String) {
        let n = match self {
            Self::Publish => "Publicar".into(),
            Self::Pull(n) | Self::Push(n) => n.to_string(),
            Self::Both(b, a) => format!("{b} e {a}"),
            Self::Fetch => String::new(),
        };
        (self.icon(), n)
    }
    fn label(self) -> String {
        match self {
            Self::Publish => "Publicar".into(),
            Self::Pull(n) => format!("Pull {n}"),
            Self::Push(n) => format!("Push {n}"),
            Self::Both(b, a) => format!("Pull {b}, Push {a}"),
            Self::Fetch => "Fetch".into(),
        }
    }
    pub fn tip(self, r: &Repo) -> String {
        let s = |n: u32| if n == 1 { "1 commit".to_owned() } else { format!("{n} commits") };
        match self {
            Self::Publish => "Enviar este ramo para o GitHub pela primeira vez".into(),
            Self::Pull(n) => format!("Puxar {} do GitHub", s(n)),
            Self::Push(n) => format!("Enviar {} para o GitHub", s(n)),
            Self::Both(b, a) => format!("Puxar {} e enviar {}", s(b), s(a)),
            Self::Fetch => match r.fetched {
                Some(t) => format!("Em dia. Conferido {}. Clique para conferir de novo", git::ago(t, git::now())),
                None => "Conferir se há novidades no GitHub".into(),
            },
        }
    }
    pub fn go(self, a: &mut App) {
        match self {
            Self::Publish | Self::Push(_) => a.push(false),
            Self::Pull(_) => a.pull(None, false),
            Self::Both(..) => a.sync(),
            Self::Fetch => {
                if let Some(id) = a.now().map(|s| s.id) {
                    a.fetch(id, false);
                }
            }
        }
    }
}

pub fn draw(cx: &mut Ctx, s: &mut Space, mut r: Rect) {
    cx.ui.g.rect(r, cx.ui.t.panel);
    let name = s.name.clone();
    let Some(repo) = s.repo.as_deref_mut() else {
        no_repo(cx, s, r);
        return;
    };
    let bar = r.cut_top(cx.ui.s(32));
    tabs(cx, repo, bar);
    if repo.history {
        let foot = r.cut_bottom(cx.ui.s(36));
        sync_row(cx, repo, &name, foot);
        history(cx, repo, r);
    } else {
        changes(cx, repo, &name, r);
    }
}

/// A pasta não usa o git ainda, ou o git não conseguiu abrir.
fn no_repo(cx: &mut Ctx, s: &Space, r: Rect) {
    let ui = &mut *cx.ui;
    if s.probing {
        ui.spinner(r.centered(ui.s(20), ui.s(20)), ui.t.muted);
        return;
    }
    let (ic, col, title, detail, label) = match &s.trouble {
        Some(f) => (icon::I_TRIANGLE_EXCLAMATION_POINT, ui.t.warn, f.title.as_str(), f.detail.as_str(), mend_label(f.fix).unwrap_or("Tentar de novo")),
        None => (icon::I_FOLDER_GIT, ui.t.faint, "Esta pasta ainda não guarda histórico das mudanças.", "", "Começar a usar o Git aqui"),
    };
    let cw = r.w - ui.s(40);
    let (st, sm) = (ui.st(ui.t.muted), ui.small(ui.t.faint));
    let lines = ui.wrap(title, st, cw);
    let more = if detail.is_empty() { Vec::new() } else { ui.wrap(detail, sm, cw) };
    let h = ui.s(36) + lines.len() as i32 * ui.s(20) + more.len() as i32 * ui.s(17) + ui.s(14) + ui.s(32);
    let mut c = r.centered(cw, h);
    ui.icon(c.cut_top(ui.s(28)), ic, 24, col);
    c.cut_top(ui.s(8));
    for l in &lines {
        ui.text_in(c.cut_top(ui.s(20)), l, st, Align::Center);
    }
    for l in &more {
        ui.text_in(c.cut_top(ui.s(17)), l, sm, Align::Center);
    }
    c.cut_top(ui.s(14));
    let w = ui.button_w(label, false, 14.0) + ui.s(12);
    if ui.button(c.cut_top(ui.s(32)).centered(w, ui.s(32)), label, None, Look::Primary, true) {
        let (id, fix) = (s.id, s.trouble.as_ref().map(|f| f.fix));
        cx.acts.add(move |a| match fix {
            None => a.init_repo(),
            Some(f) if mend_label(f).is_some() => a.mend(id, f),
            Some(_) => a.probe(id),
        });
    }
}

fn tabs(cx: &mut Ctx, repo: &mut Repo, bar: Rect) {
    let ui = &mut *cx.ui;
    let t = ui.t.clone();
    let n = repo.st.files.len();
    let first = if n > 0 { format!("Mudanças ({n})") } else { "Mudanças".into() };
    let mut left = bar;
    for (i, name) in [first.as_str(), "Histórico"].into_iter().enumerate() {
        let r = left.cut_left(bar.w / 2 + if i == 1 { bar.w % 2 } else { 0 });
        let on = repo.history == (i == 1);
        ui.g.rect(r, if on { t.panel } else { t.panel_dim });
        if !on {
            ui.g.rect(Rect::new(r.x, r.bottom() - 1, r.w, 1), t.border);
            if ui.over(r) {
                ui.cursor = Cursor::Hand;
            }
        }
        if i == 0 {
            ui.g.rect(Rect::new(r.right() - 1, r.y, 1, r.h), t.border);
        }
        let st = ui.st(if on { t.text } else { t.muted });
        ui.text_in(r, name, st, Align::Center);
        if ui.pressed(r) {
            repo.history = i == 1;
            let f = if i == 1 { Focus::History } else { Focus::Changes };
            cx.acts.add(move |a| a.focus = f);
        }
    }
}

// ---- mudanças ----

#[derive(Clone, Copy)]
enum Line {
    Head(u8),
    File(usize),
}

/// Ordem das partes da lista: conflitos, alterados e novos.
pub fn section(k: Kind) -> u8 {
    match k {
        Kind::Conflict => 0,
        Kind::Untracked => 2,
        _ => 1,
    }
}

fn changes(cx: &mut Ctx, repo: &mut Repo, name: &str, mut r: Rect) {
    // Barra: ver tudo, pôr tudo e o resto no menu.
    let bar = r.cut_top(cx.ui.s(36));
    toolbar(cx, repo, bar);
    if let Some(m) = repo.st.midway {
        let b = r.cut_top(cx.ui.s(64));
        midway(cx, repo, m, b);
    }
    // Rodapé: sincronizar, mensagem do commit e último commit.
    let lines = repo.msg.lines.len().clamp(3, 8) as i32;
    let line_h = (13.0 * cx.ui.k * 1.5).round() as i32;
    let box_h = lines * line_h + cx.ui.s(8 + 34);
    let last = repo.log.first().cloned();
    let last_h = if last.is_some() { cx.ui.s(30) } else { 0 };
    let mut foot = r.cut_bottom(cx.ui.s(36) + box_h + last_h);
    let row = foot.cut_top(cx.ui.s(36));
    sync_row(cx, repo, name, row);
    let mbox = foot.cut_top(box_h);
    message(cx, repo, mbox);
    if let Some(c) = last {
        last_commit(cx, repo, &c, foot);
    }
    list(cx, repo, r);
}

fn toolbar(cx: &mut Ctx, repo: &Repo, bar: Rect) {
    let ui = &mut *cx.ui;
    let t = ui.t.clone();
    ui.g.rect(Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), t.border_soft);
    let mut b = bar.inset(ui.s(8), 0);
    let any = !repo.st.files.is_empty();
    let more = b.cut_right(ui.s(26)).centered(ui.s(24), ui.s(24));
    if ui.icon_btn(more, icon::I_ELLIPSIS, false, "Mais ações", "") {
        let (all, stashes, web) = (any, repo.st.stashes, repo.web.is_some());
        let calm = repo.st.midway.is_none();
        let can_undo = !repo.st.empty && calm;
        cx.acts.add(move |a| {
            a.menu = Some(
                Menu::new(more.right(), more.bottom() + 4)
                    .right()
                    .item("Guardar mudanças para depois…", "", icon::I_ARCHIVE, App::ask_stash)
                    .only_if(all && calm)
                    .item(
                        if stashes > 0 { format!("Devolver guardadas ({stashes})…") } else { "Devolver guardadas…".into() },
                        "",
                        icon::I_FOLDER_OUTPUT,
                        App::pick_stash,
                    )
                    .only_if(stashes > 0)
                    .sep()
                    .item("Trocar de ramo…", "Ctrl+Shift+B", icon::I_GIT_BRANCH, App::pick_branch)
                    .item("Cópias de trabalho…", "", icon::I_FOLDER_GIT_2, App::pick_worktree)
                    .item("Abrir no GitHub", "", icon::I_GLOBE, App::open_web)
                    .only_if(web)
                    .sep()
                    .item("Desfazer o último commit", "", icon::I_UNDO_2, App::ask_uncommit)
                    .only_if(can_undo)
                    .item("Desfazer todas as mudanças…", "", icon::I_ROTATE_CCW, |a| {
                        let v = a.repo().map(|r| r.st.files.iter().map(|f| f.path.clone()).collect()).unwrap_or_default();
                        a.ask_discard(v);
                    })
                    .only_if(all)
                    .danger(),
            );
        });
    }
    if !any {
        let st = ui.st(t.muted);
        ui.text_in(b.inset(ui.s(4), 0), if repo.ready { "Nada mudou" } else { "Lendo…" }, st, Align::Left);
        return;
    }
    b.cut_right(ui.s(4));
    let every = repo.st.files.iter().all(|f| f.staged == Staged::Yes);
    let label = if every { "Desmarcar tudo" } else { "Marcar tudo" };
    let w = ui.button_w(label, false, 12.0) + ui.s(6);
    if b.w > w + ui.s(130) {
        let sb = b.cut_right(w).centered(w, ui.s(24));
        ui.tip(sb, if every { "Tirar todos do próximo commit" } else { "Marcar todos para o próximo commit" }, "");
        if ui.button(sb, label, None, Look::Soft, true) {
            cx.acts.add(move |a| a.stage_all(!every));
        }
        b.cut_right(ui.s(6));
    }
    let (add, del) = repo.st.totals();
    let st = ui.st(t.text);
    let count = |n: u32, sign: char| if n > 0 { format!("{sign}{n}") } else { String::new() };
    let (sa, sd) = (count(add, '+'), count(del, '−'));
    let (wt, wa, wd) = (ui.width("Ver mudanças", st), ui.width(&sa, st), ui.width(&sd, st));
    let mut v = b.cut_left((wt + wa + wd + ui.s(46)).min(b.w)).centered(b.w.max(wt + wa + wd + ui.s(46)), ui.s(26));
    v.x = bar.x + ui.s(8);
    v.w = (wt + wa + wd + ui.s(46)).min(bar.right() - v.x);
    if ui.over(v) {
        ui.g.round(v, ui.s(4), t.hover);
        ui.cursor = Cursor::Hand;
    }
    ui.tip(v, "Ver todas as mudanças, lado a lado", "Ctrl+Shift+D");
    let mut c = v.inset(ui.s(4), 0);
    ui.icon(c.cut_left(ui.s(16)), icon::I_FILE_DIFF, 14, t.muted);
    c.cut_left(ui.s(5));
    let x = c.x;
    ui.text(x, c.cy(), "Ver mudanças", st);
    ui.text(x + wt + ui.s(8), c.cy(), &sa, Style { color: t.added, ..st });
    ui.text(x + wt + wa + ui.s(14), c.cy(), &sd, Style { color: t.deleted, ..st });
    if ui.clicked(v) {
        cx.acts.add(crate::cmd::see_changes);
    }
}

fn midway(cx: &mut Ctx, repo: &Repo, m: Midway, r: Rect) {
    let ui = &mut *cx.ui;
    let t = ui.t.clone();
    let left = repo.st.conflicts();
    let c = if left > 0 { t.conflict } else { t.ok };
    ui.g.rect(r, with_alpha(c, 28));
    ui.g.rect(Rect::new(r.x, r.bottom() - 1, r.w, 1), t.border_soft);
    let mut a = r.inset(ui.s(12), ui.s(6));
    let what = match m {
        Midway::Merge => "Juntando dois ramos",
        Midway::Rebase => "Refazendo seus commits por cima dos novos",
        Midway::Pick => "Trazendo um commit",
        Midway::Revert => "Desfazendo um commit",
    };
    let top = a.cut_top(ui.s(22));
    let st = ui.bold(t.text);
    ui.text_in(top, what, st, Align::Left);
    let (go, back) = (if m == Midway::Merge { "Concluir" } else { "Continuar" }, "Cancelar");
    let w = ui.button_w(back, false, 12.0) + ui.s(4);
    if ui.button(a.cut_right(w).centered(w, ui.s(24)), back, None, Look::Soft, true) {
        cx.acts.add(App::abort_midway);
    }
    a.cut_right(ui.s(6));
    let w = ui.button_w(go, false, 12.0) + ui.s(4);
    if ui.button(a.cut_right(w).centered(w, ui.s(24)), go, None, Look::Primary, left == 0) {
        cx.acts.add(|a| a.commit(false));
    }
    let sm = ui.small(t.muted);
    let msg = match left {
        0 => "Sem conflitos: pode seguir".to_owned(),
        1 => "Falta resolver 1 arquivo".to_owned(),
        n => format!("Falta resolver {n} arquivos"),
    };
    ui.text_in(a, &msg, sm, Align::Left);
}

fn list(cx: &mut Ctx, repo: &mut Repo, r: Rect) {
    let ui = &mut *cx.ui;
    let t = ui.t.clone();
    let focused = cx.focus == Some(Focus::Changes);
    if repo.st.files.is_empty() {
        if let Some(f) = &repo.fail {
            let st = ui.st(t.error);
            for (i, l) in ui.wrap(f, st, r.w - ui.s(40)).iter().enumerate() {
                ui.text_in(Rect::new(r.x + ui.s(20), r.cy() - ui.s(20) + i as i32 * ui.s(20), r.w - ui.s(40), ui.s(20)), l, st, Align::Center);
            }
        } else if repo.ready && r.h > ui.s(80) {
            ui.icon(Rect { h: r.h - ui.s(24), ..r }, icon::I_CIRCLE_CHECK, 22, t.faint);
            let st = ui.st(t.faint);
            ui.text_in(Rect { y: r.y + ui.s(18), ..r }, "Tudo guardado", st, Align::Center);
        }
        if ui.pressed(r) {
            cx.acts.add(|a| a.focus = Focus::Changes);
        }
        return;
    }
    let mut rows: Vec<Line> = Vec::with_capacity(repo.st.files.len() + 3);
    for sec in 0..3u8 {
        let mut any = false;
        for (i, _) in repo.st.files.iter().enumerate().filter(|(_, f)| section(f.kind) == sec) {
            if !any {
                rows.push(Line::Head(sec));
                any = true;
            }
            rows.push(Line::File(i));
        }
    }
    let rh = ui.s(28);
    let content = rows.len() as i32 * rh + ui.s(8);
    if focused {
        list_keys(ui, cx.acts, repo, &rows, rh, r.h);
    }
    let off = ui.scroll(&mut repo.sc, r, content);
    ui.g.push_clip(r);
    let first = (off / rh) as usize;
    let sm = ui.small(t.faint);
    for (i, line) in rows.iter().enumerate().skip(first).take((r.h / rh) as usize + 2) {
        let b = Rect::new(r.x, r.y + i as i32 * rh - off, r.w, rh);
        match *line {
            Line::Head(sec) => {
                let v: Vec<&Change> = repo.st.files.iter().filter(|f| section(f.kind) == sec).collect();
                let mut c = b.inset(ui.s(12), 0);
                if sec > 0 {
                    let state = if v.iter().all(|f| f.staged == Staged::Yes) {
                        Check::On
                    } else if v.iter().all(|f| f.staged == Staged::No) {
                        Check::Off
                    } else {
                        Check::Part
                    };
                    let cb = c.cut_right(ui.s(18));
                    if ui.checkbox(cb.centered(ui.s(24), rh), state) {
                        let paths: Vec<String> = v.iter().map(|f| f.path.clone()).collect();
                        cx.acts.add(move |a| a.stage_paths(paths, state != Check::On));
                    }
                }
                let name = ["Conflitos", "Alterados", "Novos"][sec as usize];
                let st = Style { color: if sec == 0 { t.conflict } else { t.muted }, ..sm };
                let w = ui.text_in(c, name, st, Align::Left);
                c.cut_left(w + ui.s(7));
                ui.text_in(c, &v.len().to_string(), sm, Align::Left);
            }
            Line::File(n) => file_row(ui, cx.acts, repo, n, b, focused),
        }
    }
    ui.g.pop_clip();
    ui.scrollbar(0x0061_0001, &mut repo.sc, r, content);
}

fn list_keys(ui: &mut Ui, acts: &mut crate::pop::Acts, repo: &mut Repo, rows: &[Line], rh: i32, view: i32) {
    let files: Vec<(usize, usize)> = rows.iter().enumerate().filter_map(|(i, l)| if let Line::File(n) = l { Some((i, *n)) } else { None }).collect();
    let at = repo.sel.as_ref().and_then(|s| files.iter().position(|f| repo.st.files[f.1].path == *s));
    let last = files.len() - 1;
    let page = (view / rh).max(1) as usize;
    let to = if ui.inp.plain(vk::DOWN) {
        Some(at.map_or(0, |a| (a + 1).min(last)))
    } else if ui.inp.plain(vk::UP) {
        Some(at.map_or(0, |a| a.saturating_sub(1)))
    } else if ui.inp.plain(vk::PGDN) {
        Some((at.unwrap_or(0) + page).min(last))
    } else if ui.inp.plain(vk::PGUP) {
        Some(at.unwrap_or(0).saturating_sub(page))
    } else if ui.inp.plain(vk::HOME) {
        Some(0)
    } else if ui.inp.plain(vk::END) {
        Some(last)
    } else {
        None
    };
    if let Some(i) = to {
        let (row, n) = files[i];
        let p = repo.st.files[n].path.clone();
        repo.sel = Some(p.clone());
        repo.sc.reveal((row as i32 * rh - rh) as f32, ((row as i32 + 1) * rh) as f32, view as f32);
        // Se a tela de diferenças já está aberta, ela acompanha.
        acts.add(move |a| a.follow_diff(&p));
        return;
    }
    let Some(f) = at.map(|i| repo.st.files[files[i].1].clone()) else { return };
    if ui.inp.plain(vk::SPACE) {
        ui.inp.text.clear();
        acts.add(move |a| a.stage_paths(vec![f.path], f.staged != Staged::Yes));
    } else if ui.inp.plain(vk::ENTER) {
        acts.add(move |a| a.open_diff(What::Work, "Mudanças", Some(&f.path)));
    } else if ui.inp.plain(vk::DELETE) {
        acts.add(move |a| a.ask_discard(vec![f.path]));
    } else if ui.inp.text == " " {
        ui.inp.text.clear();
    }
}

fn file_row(ui: &mut Ui, acts: &mut crate::pop::Acts, repo: &mut Repo, n: usize, b: Rect, focused: bool) {
    let t = ui.t.clone();
    let f = repo.st.files[n].clone();
    let picked = repo.sel.as_ref() == Some(&f.path);
    let inner = b.inset(ui.s(4), 0);
    if picked && focused {
        ui.g.round_border(inner, ui.s(4), t.picked, t.picked_border, 1);
    } else if picked {
        ui.g.round(inner, ui.s(4), t.active);
    } else if ui.over(b) {
        ui.g.round(inner, ui.s(4), t.hover);
    }
    let mut c = b.inset(ui.s(12), 0);
    let state = match f.staged {
        Staged::No => Check::Off,
        Staged::Part => Check::Part,
        Staged::Yes => Check::On,
    };
    let cb = c.cut_right(ui.s(18)).centered(ui.s(26), b.h);
    ui.tip(cb, if state == Check::On { "Tirar do próximo commit" } else { "Pôr no próximo commit" }, "");
    let on_box = ui.over(cb);
    if ui.checkbox(cb, state) {
        let p = f.path.clone();
        acts.add(move |a| a.stage_paths(vec![p], state != Check::On));
    }
    c.cut_right(ui.s(8));
    let color = match f.kind {
        Kind::Conflict => t.conflict,
        Kind::Added | Kind::Untracked => t.added,
        Kind::Deleted => t.deleted,
        Kind::Modified | Kind::Renamed => t.modified,
    };
    let (ic, tip) = match f.kind {
        Kind::Conflict => (icon::I_CIRCLE_EXCLAMATION_POINT, "Em conflito"),
        Kind::Added | Kind::Untracked => (icon::I_SQUARE_PLUS, "Arquivo novo"),
        Kind::Deleted => (icon::I_SQUARE_MINUS, "Apagado"),
        Kind::Renamed => (icon::I_SQUARE_DOT, "Mudou de nome"),
        Kind::Modified => (icon::I_SQUARE_DOT, "Alterado"),
    };
    let ib = c.cut_left(ui.s(15));
    ui.icon(ib, ic, 14, color);
    ui.tip(ib, tip, "");
    c.cut_left(ui.s(7));
    let sm = ui.small(t.deleted);
    for (v, col, sign) in [(f.del, t.deleted, "−"), (f.add, t.added, "+")] {
        if v > 0 {
            let s = format!("{sign}{v}");
            let w = ui.width(&s, sm);
            ui.text(c.right() - w, c.cy(), &s, Style { color: col, ..sm });
            c.w -= w + ui.s(6);
        }
    }
    let (dir, name) = f.path.rsplit_once('/').unwrap_or(("", &f.path));
    let st = ui.st(if f.kind == Kind::Deleted { t.muted } else { t.text });
    let w = ui.text_in(c, name, st, Align::Left);
    if f.kind == Kind::Deleted {
        ui.g.rect(Rect::new(c.x, c.cy(), w, 1), t.muted);
    }
    c.cut_left(w + ui.s(7));
    let faint = ui.small(t.faint);
    ui.text_tail(c, dir, faint);
    if ui.pressed(b) && !on_box {
        repo.sel = Some(f.path.clone());
        let p = f.path.clone();
        let conflict = f.kind == Kind::Conflict;
        let twice = ui.inp.clicks > 1;
        acts.add(move |a| {
            a.focus = Focus::Changes;
            if conflict || twice {
                a.open_rel(&p, None);
            } else {
                a.open_diff(What::Work, "Mudanças", Some(&p));
            }
        });
    }
    if ui.right_clicked(b) {
        repo.sel = Some(f.path.clone());
        let (x, y) = (ui.inp.mx, ui.inp.my);
        let full = guard::under(&repo.place.top, &f.path);
        let m = repo.st.midway;
        acts.add(move |a| {
            a.focus = Focus::Changes;
            a.menu = Some(file_menu(x, y, f, full, m));
        });
    }
}

fn file_menu(x: i32, y: i32, f: Change, full: std::path::PathBuf, m: Option<Midway>) -> Menu {
    let p = f.path.clone();
    let mut k = Menu::new(x, y);
    if f.kind == Kind::Conflict {
        let (a1, b1) = (p.clone(), p.clone());
        let [up, down] = git::sides(m);
        k = k
            .plain(format!("Ficar com {up}, o arquivo inteiro"), "", move |a| a.take_side(a1, true, m))
            .plain(format!("Ficar com {down}, o arquivo inteiro"), "", move |a| a.take_side(b1, false, m))
            .sep();
    }
    let see = p.clone();
    k = k.item("Ver o que mudou", "Enter", icon::I_FILE_DIFF, move |a| a.open_diff(What::Work, "Mudanças", Some(&see)));
    if f.kind != Kind::Deleted {
        let o = p.clone();
        k = k.item("Abrir o arquivo", "", icon::I_FILE, move |a| a.open_rel(&o, None));
    }
    let (on, q) = (f.staged != Staged::Yes, p.clone());
    k = k.item(if on { "Pôr no próximo commit" } else { "Tirar do próximo commit" }, "Espaço", icon::I_SQUARE_CHECK, move |a| a.stage_paths(vec![q], on)).sep();
    let (c1, r1) = (full.display().to_string(), full);
    k = k
        .item("Copiar caminho", "", icon::I_COPY, move |_| sys::clipboard_set(&c1))
        .item("Mostrar no Explorador", "", icon::I_FOLDER_SEARCH, move |_| sys::reveal(&r1));
    if f.kind == Kind::Untracked {
        let (g, dir) = (p.clone(), p.rsplit_once('/').map(|d| format!("{}/", d.0)));
        k = k.item("Nunca mostrar este arquivo no Git", "", icon::I_LIST_FILTER, move |a| a.ignore_path(g));
        if let Some(d) = dir {
            k = k.plain(format!("Nunca mostrar a pasta {d}"), "", move |a| a.ignore_path(d));
        }
    }
    if f.kind == Kind::Deleted {
        return k.sep().item("Trazer o arquivo de volta", "Delete", icon::I_ROTATE_CCW, move |a| a.ask_discard(vec![p]));
    }
    let label = if f.kind == Kind::Untracked { "Mandar para a Lixeira…" } else { "Desfazer as mudanças…" };
    k.sep().item(label, "Delete", icon::I_ROTATE_CCW, move |a| a.ask_discard(vec![p])).danger()
}

// ---- sincronizar ----

fn sync_row(cx: &mut Ctx, repo: &Repo, name: &str, r: Rect) {
    let ui = &mut *cx.ui;
    let t = ui.t.clone();
    ui.g.rect(Rect::new(r.x, r.y, r.w, 1), t.border);
    let mut b = r.inset(ui.s(8), 0);
    if let Some(o) = repo.op.as_ref().filter(|o| !o.quiet) {
        // Trabalhando: as luzes da largada no lugar do botão.
        let xb = b.cut_right(ui.s(24)).centered(ui.s(22), ui.s(22));
        if ui.icon_btn(xb, icon::I_X, false, "Parar", "") {
            cx.acts.add(App::cancel_op);
        }
        let pct = o.pr.pct.load(Ordering::Acquire).checked_sub(1);
        let w = ui.s(56);
        let l = b.cut_right(w);
        ui.lights(l.x, l.cy(), pct, o.since);
        let phase = o.pr.phase.lock().map(|p| p.clone()).unwrap_or_default();
        let label = match pct {
            Some(p) if !phase.is_empty() => format!("{phase} {p}%"),
            _ => format!("{}…", o.name),
        };
        let st = ui.st(t.text);
        ui.text_in(b.inset(ui.s(4), 0), &label, st, Align::Left);
        return;
    }
    if let Some(y) = Sync::of(repo) {
        let label = y.label();
        let hot = !matches!(y, Sync::Fetch);
        let w = ui.button_w(&label, true, 12.0) + ui.s(4);
        let h = ui.s(24);
        let mut both = b.cut_right(w + ui.s(20)).centered(w + ui.s(20), h);
        let more = both.cut_right(ui.s(20));
        ui.g.round_border(Rect { w: both.w + more.w, ..both }, ui.s(4), if hot { t.button } else { 0 }, t.border, 1);
        ui.g.rect(Rect::new(more.x, more.y + 1, 1, more.h - 2), t.border);
        for (q, k) in [(both, 0), (more, 1)] {
            let over = ui.over(q);
            if over {
                ui.g.round(q.inset(1, 1), ui.s(3), t.hover);
                ui.cursor = Cursor::Hand;
            }
            if k == 0 {
                let mut c = q.inset(ui.s(8), 0);
                ui.icon(c.cut_left(ui.s(13)), y.icon(), 13, if hot { t.accent } else { t.muted });
                c.cut_left(ui.s(5));
                let st = ui.small(t.text);
                ui.text_in(c, &label, st, Align::Left);
                ui.tip(q, &y.tip(repo), "");
                if ui.clicked(q) {
                    cx.acts.add(move |a| y.go(a));
                }
            } else {
                ui.icon(q, icon::I_CHEVRON_DOWN, 12, t.muted);
                if ui.clicked(q) {
                    let (has, rebase) = (repo.st.upstream.is_some(), cx.set.rebase);
                    let web = repo.web.is_some();
                    cx.acts.add(move |a| {
                        a.menu = Some(
                            Menu::new(q.right(), q.y - 4)
                                .right()
                                .upward()
                                .item("Fetch: conferir novidades", "F5", icon::I_REFRESH_CW, |a| Sync::Fetch.go(a))
                                .sep()
                                .item("Pull: puxar", "Ctrl+Shift+↓", icon::I_ARROW_DOWN, |a| a.pull(None, false))
                                .only_if(has)
                                .plain("Pull com rebase", "", |a| a.pull(Some(true), false))
                                .only_if(has)
                                .item("Push: enviar", "Ctrl+Shift+↑", icon::I_ARROW_UP, |a| a.push(false))
                                .plain("Push à força…", "", App::ask_force_push)
                                .only_if(has)
                                .sep()
                                .item("Abrir no GitHub", "", icon::I_GLOBE, App::open_web)
                                .only_if(web)
                                .item("Criar pull request", "", icon::I_GIT_PULL_REQUEST, App::open_pr)
                                .only_if(web && has)
                                .sep()
                                .check("Pull sempre com rebase", rebase, |a| {
                                    a.set.rebase = !a.set.rebase;
                                    a.set.save();
                                }),
                        );
                    });
                }
            }
        }
        b.cut_right(ui.s(8));
    }
    // projeto / ramo
    let st = ui.st(t.muted);
    let bw = ui.width(&repo.branch(), Style { color: t.text, ..st });
    let mut c = b.inset(ui.s(4), 0);
    let nw = ui.width(name, st);
    if nw + bw + ui.s(40) <= c.w {
        ui.text_in(c, name, st, Align::Left);
        c.cut_left(nw + ui.s(6));
        ui.text(c.x, c.cy(), "/", ui.st(t.faint));
        c.cut_left(ui.s(9));
    }
    let q = Rect { w: (bw + ui.s(24)).min(c.w), ..c }.centered((bw + ui.s(24)).min(c.w), ui.s(24));
    let q = Rect { x: c.x - ui.s(3), w: q.w + ui.s(3), ..q };
    if ui.over(q) {
        ui.g.round(q, ui.s(4), t.hover);
        ui.cursor = Cursor::Hand;
    }
    let branch = repo.branch();
    ui.text_in(Rect { x: c.x, w: q.w - ui.s(20), ..q }, &branch, Style { color: t.text, ..st }, Align::Left);
    ui.icon(Rect { x: q.right() - ui.s(17), w: ui.s(14), ..q }, icon::I_CHEVRON_DOWN, 12, t.faint);
    ui.tip(q, &format!("Ramo {branch}: clique para trocar"), "Ctrl+Shift+B");
    if ui.clicked(q) {
        cx.acts.add(App::pick_branch);
    }
}

fn message(cx: &mut Ctx, repo: &mut Repo, r: Rect) {
    let ui = &mut *cx.ui;
    let t = ui.t.clone();
    let focused = cx.focus == Some(Focus::Commit);
    ui.g.rect(r, t.paper);
    ui.g.rect(Rect::new(r.x, r.y, r.w, 1), if focused { t.accent } else { t.border });
    let mut a = r;
    a.cut_top(ui.s(8));
    let mut row = a.cut_bottom(ui.s(34)).inset(ui.s(8), 0);
    let hint = if repo.amend { "Novo texto do último commit" } else { "O que mudou?" };
    if ui.memo(a.inset(ui.s(12), 0), &mut repo.msg, &mut repo.msg_sc, focused, hint, 13.0) || ui.pressed(r) && !ui.over(row) {
        cx.acts.add(|a| a.focus = Focus::Commit);
    }
    let staged = repo.st.staged();
    let n = repo.st.files.len();
    let label = if repo.committing {
        "Fazendo o commit…".to_owned()
    } else if repo.amend {
        "Emendar".to_owned()
    } else if repo.st.midway.is_some() {
        "Concluir".to_owned()
    } else if staged == 0 && n > 0 {
        if n == 1 { "Commit de 1 arquivo".into() } else { format!("Commit dos {n} arquivos") }
    } else if staged > 0 && staged < n {
        format!("Commit de {staged}")
    } else {
        "Commit".into()
    };
    let can = !repo.committing && (n > 0 || repo.amend || repo.st.midway.is_some());
    let ready = can && repo.st.conflicts() == 0 && (!repo.msg.is_blank() || repo.amend || repo.st.midway.is_some());
    let h = ui.s(24);
    let more = row.cut_right(ui.s(20)).centered(ui.s(20), h);
    if ui.button(more, "", Some(icon::I_CHEVRON_DOWN), if ready { Look::Primary } else { Look::Soft }, true) {
        let (amend, can) = (repo.amend, !repo.st.empty);
        cx.acts.add(move |a| {
            a.menu = Some(
                Menu::new(more.right(), more.y - 4)
                    .right()
                    .upward()
                    .item("Commit", "Ctrl+Enter", icon::I_GIT_COMMIT_HORIZONTAL, |a| a.commit(false))
                    .item("Commit e enviar para o GitHub", "Ctrl+Shift+Enter", icon::I_ARROW_UP_FROM_LINE, |a| a.commit(true))
                    .sep()
                    .check("Emendar o último commit", amend, move |a| a.set_amend(!amend))
                    .only_if(can),
            );
        });
    }
    let w = ui.button_w(&label, false, 12.0) + ui.s(8);
    let b = row.cut_right(w + 1).centered(w + 1, h);
    if ready {
        ui.tip(b, if staged == 0 { "Guarda todas as mudanças" } else { "Guarda só o que está marcado" }, "Ctrl+Enter");
    }
    if ui.button(b, &label, None, if ready { Look::Primary } else { Look::Soft }, can) {
        cx.acts.add(|a| a.commit(false));
    }
    if repo.amend {
        let w = ui.button_w("Não emendar", false, 12.0);
        if ui.button(row.cut_left(w).centered(w, h), "Não emendar", None, Look::Ghost, true) {
            cx.acts.add(|a| a.set_amend(false));
        }
    } else {
        // Título comprido demais aparece cortado no GitHub.
        let c = repo.msg.lines[0].chars().count();
        if c > 50 {
            let st = ui.small(if c > 72 { t.warn } else { t.faint });
            ui.text_in(row.inset(ui.s(4), 0), &format!("{c} de 72"), st, Align::Left);
        }
    }
}

fn last_commit(cx: &mut Ctx, repo: &Repo, c: &Commit, r: Rect) {
    let ui = &mut *cx.ui;
    let t = ui.t.clone();
    ui.g.rect(Rect::new(r.x, r.y, r.w, 1), t.border);
    let mut b = r.inset(ui.s(10), 0);
    // Só desfaz o que ainda não foi para o GitHub.
    if (repo.st.ahead > 0 || repo.st.upstream.is_none()) && !c.parents.is_empty() {
        let ub = b.cut_right(ui.s(24)).centered(ui.s(22), ui.s(22));
        if ui.icon_btn(ub, icon::I_UNDO_2, false, "Desfazer este commit, mantendo as mudanças", "") {
            cx.acts.add(App::uncommit);
        }
    }
    let sm = ui.small(t.faint);
    let when = git::ago(c.when, git::now());
    let w = ui.width(&when, sm);
    ui.text_in(b.cut_right(w + ui.s(6)), &when, sm, Align::Right);
    b.cut_right(ui.s(6));
    let over = ui.over(b);
    ui.icon(b.cut_left(ui.s(16)), icon::I_GIT_COMMIT_HORIZONTAL, 13, t.faint);
    b.cut_left(ui.s(6));
    let st = ui.small(if over { t.text } else { t.muted });
    ui.text_in(b, &c.subject, st, Align::Left);
    if over {
        ui.cursor = Cursor::Hand;
    }
    ui.tip(b, "Ver o último commit", "");
    if ui.clicked(b) {
        let (id, s) = (c.id.clone(), c.subject.clone());
        cx.acts.add(move |a| a.open_diff(What::Commit(id), &s, None));
    }
}

// ---- histórico ----

fn history(cx: &mut Ctx, repo: &mut Repo, r: Rect) {
    let ui = &mut *cx.ui;
    let t = ui.t.clone();
    let focused = cx.focus == Some(Focus::History);
    if repo.log.is_empty() && repo.incoming.is_empty() {
        let st = ui.st(t.muted);
        if repo.log_busy {
            ui.spinner(r.centered(ui.s(20), ui.s(20)), t.muted);
        } else {
            ui.text_in(r, "Ainda não há commits", st, Align::Center);
        }
        return;
    }
    let rh = ui.s(46);
    let hh = ui.s(30);
    let inc = repo.incoming.len();
    let open = repo.show_incoming;
    let top_h = if inc > 0 { hh + if open { inc as i32 * rh } else { 0 } } else { 0 };
    let content = top_h + repo.log.len() as i32 * rh + ui.s(12);
    if focused {
        let at = repo.log_sel.as_ref().and_then(|s| repo.log.iter().position(|c| c.id == *s));
        let last = repo.log.len().saturating_sub(1);
        let to = if ui.inp.plain(vk::DOWN) {
            Some(at.map_or(0, |a| (a + 1).min(last)))
        } else if ui.inp.plain(vk::UP) {
            Some(at.map_or(0, |a| a.saturating_sub(1)))
        } else if ui.inp.plain(vk::PGDN) {
            Some((at.unwrap_or(0) + (r.h / rh) as usize).min(last))
        } else if ui.inp.plain(vk::PGUP) {
            Some(at.unwrap_or(0).saturating_sub((r.h / rh) as usize))
        } else if ui.inp.plain(vk::HOME) {
            Some(0)
        } else {
            None
        };
        if let Some(c) = to.and_then(|i| repo.log.get(i).map(|c| (i, c))) {
            let y = top_h + c.0 as i32 * rh;
            repo.log_sel = Some(c.1.id.clone());
            repo.log_sc.reveal(y as f32, (y + rh) as f32, r.h as f32);
            let (id, s) = (c.1.id.clone(), c.1.subject.clone());
            cx.acts.add(move |a| a.open_diff(What::Commit(id), &s, None));
        }
    }
    let off = ui.scroll(&mut repo.log_sc, r, content);
    if repo.log_sc.pos + r.h as f32 * 2.0 > content as f32 && !repo.log_end && !repo.log_busy {
        cx.acts.add(|a| {
            if let Some(id) = a.now().map(|s| s.id) {
                a.more_log(id);
            }
        });
    }
    ui.g.push_clip(r);
    let now = git::now();
    let mut y = r.y - off;
    if inc > 0 {
        let b = Rect::new(r.x, y, r.w, hh);
        ui.g.rect(b, t.soft(t.accent));
        if ui.over(b) {
            ui.g.rect(b, t.soft(t.accent));
            ui.cursor = Cursor::Hand;
        }
        let mut c = b.inset(ui.s(12), 0);
        ui.icon(c.cut_left(ui.s(14)), if open { icon::I_CHEVRON_DOWN } else { icon::I_CHEVRON_RIGHT }, 13, t.accent);
        c.cut_left(ui.s(6));
        let more = if inc >= 400 { "400 ou mais".to_owned() } else { inc.to_string() };
        let st = ui.st(t.text);
        ui.text_in(c, &if inc == 1 { "1 commit no GitHub para puxar".to_owned() } else { format!("{more} commits no GitHub para puxar") }, st, Align::Left);
        if ui.clicked(b) {
            repo.show_incoming = !open;
        }
        y += hh;
        if open {
            let shown = ((r.y - y) / rh).max(0) as usize;
            for (i, c) in repo.incoming.iter().enumerate().skip(shown).take((r.h / rh) as usize + 2) {
                let b = Rect::new(r.x, y + i as i32 * rh, r.w, rh);
                ui.g.rect(b, with_alpha(t.accent, 12));
                let sel = repo.log_sel.as_ref() == Some(&c.id);
                commit_row(ui, cx.acts, c, None, b, now, sel, focused, Some((icon::I_ARROW_DOWN, t.accent, "Ainda não puxado")));
            }
            y += inc as i32 * rh;
        }
    }
    let first = ((r.y - y) / rh).max(0) as usize;
    for i in first..(first + (r.h / rh) as usize + 2).min(repo.log.len()) {
        let b = Rect::new(r.x, y + i as i32 * rh, r.w, rh);
        let c = &repo.log[i];
        let sel = repo.log_sel.as_ref() == Some(&c.id);
        let out = repo.outgoing.contains(&c.id).then_some((icon::I_ARROW_UP, t.added, "Ainda não enviado para o GitHub"));
        if commit_row(ui, cx.acts, c, repo.rails.get(i), b, now, sel, focused, out) {
            let id = c.id.clone();
            repo.log_sel = Some(id);
        }
    }
    ui.g.pop_clip();
    ui.scrollbar(0x0061_0002, &mut repo.log_sc, r, content);
}

/// Uma linha do histórico. Devolve `true` se foi escolhida agora.
#[allow(clippy::too_many_arguments)]
fn commit_row(
    ui: &mut Ui,
    acts: &mut crate::pop::Acts,
    c: &Commit,
    rail: Option<&git::Row>,
    b: Rect,
    now: i64,
    sel: bool,
    focused: bool,
    mark: Option<(Icon, Color, &str)>,
) -> bool {
    let t = ui.t.clone();
    let inner = Rect::new(b.x + ui.s(4), b.y + 1, b.w - ui.s(8), b.h - 2);
    if sel && focused {
        ui.g.round_border(inner, ui.s(4), t.picked, t.picked_border, 1);
    } else if sel {
        ui.g.round(inner, ui.s(4), t.active);
    } else if ui.over(b) {
        ui.g.round(inner, ui.s(4), t.hover);
    }
    let step = ui.s(12);
    let x0 = b.x + ui.s(18);
    let mut a = b.inset(ui.s(12), 0);
    if let Some(row) = rail {
        let at = |i: u8| x0 + i32::from(i) * step;
        let (cy, w) = (b.y + ui.s(16), 1.6 * ui.k);
        let col = |i: u8| t.lanes[i as usize % 8];
        for l in &row.up {
            ui.g.lane((at(l.from), b.y), (at(l.to), cy), w, col(l.color));
        }
        for l in &row.down {
            ui.g.lane((at(l.from), cy), (at(l.to), b.bottom()), w, col(l.color));
        }
        let me = col(row.color);
        let merge = c.parents.len() > 1;
        ui.g.disc(at(row.col) as f32, cy as f32, 4.2 * ui.k, me);
        if merge {
            ui.g.disc(at(row.col) as f32, cy as f32, 2.4 * ui.k, t.panel);
        }
        let wide = row.up.iter().chain(&row.down).map(|l| l.from.max(l.to)).max().unwrap_or(0).max(row.col);
        a.cut_left(ui.s(18) + i32::from(wide) * step);
    } else {
        a.cut_left(ui.s(4));
    }
    let mut top = Rect::new(a.x, b.y + ui.s(6), a.w, ui.s(20));
    let low = Rect::new(a.x, b.y + ui.s(24), a.w, ui.s(16));
    if let Some((i, col, tip)) = mark {
        let m = top.cut_right(ui.s(16));
        ui.icon(m, i, 13, col);
        ui.tip(m, tip, "");
    }
    // Ramos e etiquetas que apontam para este commit.
    let sm = ui.small(t.text);
    let mut badges: Vec<(String, Icon, Color)> = Vec::new();
    for r in &c.refs {
        if let Some(n) = r.strip_prefix("HEAD -> ") {
            badges.push((n.to_owned(), icon::I_GIT_BRANCH, t.accent));
        } else if let Some(n) = r.strip_prefix("tag: ") {
            badges.push((n.to_owned(), icon::I_TAG, t.modified));
        } else if r.ends_with("/HEAD") || r == "HEAD" {
        } else if r.starts_with("origin/") {
            badges.push((r.clone(), icon::I_CLOUD_DOWNLOAD, t.muted));
        } else {
            badges.push((r.clone(), icon::I_GIT_BRANCH, t.added));
        }
    }
    for (n, i, col) in badges.iter().take(2) {
        let w = (ui.width(n, sm) + ui.s(24)).min(ui.s(130));
        if top.w < w + ui.s(80) {
            break;
        }
        let g = top.cut_right(w).centered(w, ui.s(17));
        top.cut_right(ui.s(5));
        ui.g.round(g, ui.s(3), with_alpha(*col, 36));
        let mut q = g.inset(ui.s(4), 0);
        ui.icon(q.cut_left(ui.s(12)), *i, 11, *col);
        q.cut_left(ui.s(4));
        ui.text_in(q, n, sm, Align::Left);
    }
    let st = ui.st(t.text);
    ui.text_in(top, &c.subject, st, Align::Left);
    let faint = ui.small(t.faint);
    let mut q = low;
    let hash = c.short().to_owned();
    let w = ui.text_in(q, &c.author, Style { color: t.person(&c.author), ..faint }, Align::Left);
    q.cut_left(w + ui.s(8));
    ui.text_in(q, &format!("{}   {hash}", git::ago(c.when, now)), faint, Align::Left);
    if ui.pressed(b) {
        let (id, s) = (c.id.clone(), c.subject.clone());
        acts.add(move |a| {
            a.focus = Focus::History;
            a.open_diff(What::Commit(id), &s, None);
        });
        return true;
    }
    if ui.right_clicked(b) {
        let (x, y) = (ui.inp.mx, ui.inp.my);
        let c = c.clone();
        acts.add(move |a| {
            let web = a.repo().is_some_and(|r| r.web.is_some());
            let (i1, i2, i3, i4, s) = (c.id.clone(), c.id.clone(), c.id.clone(), c.id.clone(), c.subject.clone());
            a.menu = Some(
                Menu::new(x, y)
                    .item("Copiar o código do commit", "", icon::I_COPY, move |_| sys::clipboard_set(&i1))
                    .item("Abrir no GitHub", "", icon::I_GLOBE, move |a| a.open_commit_web(&i2))
                    .only_if(web)
                    .sep()
                    .item("Criar um ramo a partir daqui…", "", icon::I_GIT_BRANCH_PLUS, move |a| a.ask_branch_at(i3))
                    .item("Desfazer com um commit novo…", "", icon::I_ROTATE_CCW, move |a| a.ask_revert(i4, &s)),
            );
        });
        return true;
    }
    false
}

impl App {
    pub fn init_repo(&mut self) {
        let Some(s) = self.now() else { return };
        let (id, p) = (s.id, s.path.clone());
        self.jobs.run(
            move || git::init(&p),
            move |a, r| match r {
                Ok(()) => a.probe(id),
                Err(e) => a.fail(e),
            },
        );
    }

    /// Mudou o arquivo escolhido na lista: a tela de diferenças acompanha, se estiver à vista.
    pub fn follow_diff(&mut self, path: &str) {
        if let Some(s) = self.now_mut()
            && let Some(crate::space::Body::Diff(d)) = s.tabs.get_mut(s.tab).map(|t| &mut t.body)
            && d.what == What::Work
        {
            d.reveal(path);
        }
    }

    pub fn take_side(&mut self, path: String, up: bool, m: Option<Midway>) {
        let Some(id) = self.now().map(|s| s.id) else { return };
        self.git_in(
            id,
            move |p| git::take_side(p, &path, up),
            move |a, ()| {
                a.check_files();
                a.good_in(id, format!("Ficou {}, no arquivo inteiro", git::sides(m)[usize::from(!up)]));
            },
        );
    }

    pub fn ignore_path(&mut self, path: String) {
        self.git_do(move |p| git::ignore(p, &path), |a, ()| a.check_files());
    }

    pub fn ask_uncommit(&mut self) {
        let Some(r) = self.repo() else { return };
        let sent = r.st.ahead == 0 && r.st.upstream.is_some();
        if !sent {
            self.uncommit();
            return;
        }
        self.modal = Some(
            Modal::new("Este commit já está no GitHub", "Desfazer aqui deixa o seu computador diferente do GitHub, e o próximo envio vai pedir para puxar antes. Para corrigir algo que já foi enviado, o melhor é desfazer com um commit novo, pelo Histórico.")
                .warn()
                .cancel("Cancelar")
                .button("Desfazer assim mesmo", Look::Danger, |a, _| a.uncommit()),
        );
    }

    fn ask_branch_at(&mut self, id: String) {
        let Some(here) = self.now().map(|s| s.id) else { return };
        self.modal = Some(Modal::new("Ramo novo a partir deste commit", "").field("", "Nome do ramo").cancel("Cancelar").button(
            "Criar e ir para ele",
            Look::Primary,
            move |a, s| {
                let n = crate::space::branch_name(s);
                let m = n.clone();
                a.git_in(
                    here,
                    move |p| git::create_branch_at(p, &n, &id),
                    move |a, ()| {
                        a.check_files();
                        a.good_in(here, format!("Ramo {m} criado"));
                    },
                );
            },
        ));
    }

    fn ask_revert(&mut self, id: String, subject: &str) {
        let Some(here) = self.now().map(|s| s.id) else { return };
        self.modal = Some(
            Modal::new("Desfazer este commit?", format!("Cria um commit novo que desfaz \"{subject}\". O histórico continua inteiro."))
                .cancel("Cancelar")
                .button("Desfazer", Look::Primary, move |a, _| {
                    a.git_in(
                        here,
                        move |p| git::revert(p, &id),
                        move |a, ()| {
                            a.check_files();
                            a.good_in(here, "Commit desfeito com um commit novo");
                        },
                    );
                }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn botao_de_sincronizar() {
        let mut st = Status { branch: Some("main".into()), ..Default::default() };
        assert_eq!(Sync::from(&st), Some(Sync::Publish));
        st.upstream = Some("origin/main".into());
        assert_eq!(Sync::from(&st), Some(Sync::Fetch));
        st.behind = 3;
        assert_eq!(Sync::from(&st).unwrap().label(), "Pull 3");
        st.ahead = 1;
        assert_eq!(Sync::from(&st), Some(Sync::Both(3, 1)));
        st.gone = true;
        assert_eq!(Sync::from(&st), Some(Sync::Publish));
        st.branch = None;
        assert_eq!(Sync::from(&st), None);
    }
}
