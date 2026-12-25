//! Tela de ajustes: poucas opções, todas valendo na hora.

use crate::app::{App, Focus, Page};
use crate::geom::Rect;
use crate::icon;
use crate::pop::Menu;
use crate::settings::Mode;
use crate::sys;
use crate::term;
use crate::ui::{Align, Cursor, Look, Scroll, Style, Ui};
use crate::win;

#[derive(Default)]
pub struct Prefs {
    sc: Scroll,
    /// Altura do conteúdo no quadro anterior.
    h: i32,
    /// "Abrir com o Turbo" está no botão direito do Explorador?
    menu: bool,
}

pub fn enter(a: &mut App) {
    a.keep_focus();
    a.page = Page::Prefs;
    a.focus = Focus::Garage;
    a.prefs.sc.jump(0.0);
    a.prefs.menu = sys::explorer_menu();
    if a.shells.is_empty() {
        a.shells = term::shells();
    }
}

struct Lay {
    x: i32,
    w: i32,
    y: i32,
}

impl Lay {
    fn head(&mut self, ui: &mut Ui, s: &str) {
        self.y += ui.s(22);
        let st = ui.bold(ui.t.text);
        ui.text_in(Rect::new(self.x, self.y, self.w, ui.s(24)), s, st, Align::Left);
        self.y += ui.s(30);
        ui.g.rect(Rect::new(self.x, self.y - 1, self.w, 1), ui.t.border);
    }

    /// Uma linha: nome e explicação à esquerda. Devolve o lugar do controle, à direita.
    fn row(&mut self, ui: &mut Ui, name: &str, about: &str, control: i32) -> Rect {
        let h = ui.s(if about.is_empty() { 44 } else { 56 });
        let r = Rect::new(self.x, self.y, self.w, h);
        self.y += h;
        ui.g.rect(Rect::new(r.x, r.bottom() - 1, r.w, 1), ui.t.border_soft);
        let c = ui.s(control);
        let left = Rect { w: r.w - c - ui.s(20), ..r };
        let (a, b) = (ui.st(ui.t.text), ui.small(ui.t.muted));
        if about.is_empty() {
            ui.text_in(left, name, a, Align::Left);
        } else {
            ui.text_in(Rect { y: r.y + ui.s(9), h: ui.s(20), ..left }, name, a, Align::Left);
            ui.text_in(Rect { y: r.y + ui.s(29), h: ui.s(17), ..left }, about, b, Align::Left);
        }
        Rect::new(r.right() - c, r.y, c, r.h).centered(c, ui.s(30))
    }
}

/// Chave de liga e desliga.
fn switch(ui: &mut Ui, r: Rect, on: bool) -> bool {
    let b = Rect::new(r.right() - ui.s(36), r.cy() - ui.s(10), ui.s(36), ui.s(20));
    let t = &ui.t;
    let (bg, knob) = if on { (t.accent, 0xffff_ffff) } else { (t.active, t.muted) };
    let border = if ui.over(b) {
        ui.t.muted
    } else if on {
        bg
    } else {
        ui.t.border
    };
    ui.g.round_border(b, ui.s(10), bg, border, 1);
    let x = if on { b.right() - ui.s(10) } else { b.x + ui.s(10) };
    ui.g.disc(x as f32, b.y as f32 + b.h as f32 / 2.0, 6.2 * ui.k, knob);
    if ui.over(b) {
        ui.cursor = Cursor::Hand;
    }
    ui.clicked(b)
}

/// Mostra a escolha de agora e abre a lista das outras.
fn choice(ui: &mut Ui, r: Rect, value: &str) -> bool {
    let over = ui.over(r);
    let bg = if ui.holding(r) {
        ui.t.active
    } else if over {
        ui.t.hover
    } else {
        ui.t.paper
    };
    ui.g.round_border(r, ui.s(5), bg, ui.t.border, 1);
    if over {
        ui.cursor = Cursor::Hand;
    }
    let mut c = r.inset(ui.s(10), 0);
    ui.icon(c.cut_right(ui.s(14)), icon::I_CHEVRON_DOWN, 13, ui.t.muted);
    let st = ui.st(ui.t.text);
    ui.text_in(c, value, st, Align::Left);
    ui.clicked(r)
}

/// Menos, valor, mais. Devolve -1 ou 1 quando clicado.
fn step(ui: &mut Ui, r: Rect, value: &str) -> i32 {
    let r = Rect::new(r.right() - ui.s(120), r.y, ui.s(120), r.h);
    ui.g.round_border(r, ui.s(5), ui.t.paper, ui.t.border, 1);
    let mut c = r.inset(ui.s(2), ui.s(2));
    let (a, b) = (c.cut_left(ui.s(30)), c.cut_right(ui.s(30)));
    let st = ui.st(ui.t.text);
    ui.text_in(c, value, st, Align::Center);
    let mut d = 0;
    if ui.icon_btn(a, icon::I_MINUS, false, "", "") {
        d = -1;
    }
    if ui.icon_btn(b, icon::I_PLUS, false, "", "") {
        d = 1;
    }
    d
}

pub fn draw(a: &mut App, r: Rect, _focused: bool) {
    let App { ui, acts, set, prefs: me, spaces, .. } = a;
    let t = ui.t.clone();
    ui.g.rect(r, t.paper);
    let off = ui.scroll(&mut me.sc, r, me.h);
    ui.g.push_clip(r);
    let w = (r.w - ui.s(48)).min(ui.s(760));
    let mut l = Lay { x: r.x + (r.w - w) / 2, w, y: r.y - off + ui.s(20) };
    let mut changed = false;
    let mut look = false;

    let top = Rect::new(l.x, l.y, l.w, ui.s(34));
    let st = Style { size: 20.0, ..ui.bold(t.text) };
    ui.text_in(top, "Ajustes", st, Align::Left);
    if !spaces.is_empty() {
        let bw = ui.button_w("Voltar", false, 14.0) + ui.s(10);
        let b = Rect::new(top.right() - bw, top.y, bw, top.h).centered(bw, ui.s(30));
        ui.tip(b, "Voltar ao projeto", "Esc");
        if ui.button(b, "Voltar", None, Look::Soft, true) {
            acts.add(|a| {
                a.page = Page::Work;
                a.back_to_work();
            });
        }
    }
    l.y += ui.s(34);

    l.head(ui, "Aparência");
    let c = l.row(ui, "Tema", "O do Windows troca sozinho quando o computador troca", 330);
    let on = match set.mode {
        Mode::System => 0,
        Mode::Light => 1,
        Mode::Dark => 2,
    };
    if let Some(i) = ui.segments(c, &["Do Windows", "Claro", "Escuro"], on) {
        set.mode = [Mode::System, Mode::Light, Mode::Dark][i];
        (changed, look) = (true, true);
    }
    let c = l.row(ui, "Tamanho de tudo", "Também com Ctrl e a roda do mouse, ou Ctrl com + e -", 120);
    let d = step(ui, c, &format!("{}%", (set.zoom * 100.0).round()));
    if d != 0 {
        acts.add(move |a| a.zoom(d));
    }
    let c = l.row(ui, "Letra do terminal", "", 120);
    let d = step(ui, c, &format!("{}", set.term_size));
    if d != 0 {
        set.term_size = (set.term_size + d as f32).clamp(9.0, 32.0);
        changed = true;
    }
    let c = l.row(ui, "Letra do editor e das mudanças", "", 120);
    let d = step(ui, c, &format!("{}", set.code_size));
    if d != 0 {
        set.code_size = (set.code_size + d as f32).clamp(9.0, 32.0);
        changed = true;
    }

    l.head(ui, "Terminal");
    let c = l.row(ui, "Terminal que abre", "Os outros continuam na setinha ao lado do +", 220);
    if choice(ui, c, &set.shell) {
        let (x, y) = (c.right(), c.bottom() + 4);
        acts.add(move |a| {
            let mut m = Menu::new(x, y).right();
            for s in a.shells.clone() {
                let on = s.name == a.set.shell;
                m = m.check(s.name.clone(), on, move |a| {
                    a.set.shell = s.name;
                    a.set.save();
                });
            }
            a.menu = Some(m);
        });
    }
    let c = l.row(ui, "Terminal ao lado do arquivo", "Desligado, ele fica embaixo", 60);
    if switch(ui, c, set.term_side) {
        set.term_side = !set.term_side;
        changed = true;
    }

    l.head(ui, "Git");
    let c = l.row(ui, "Conferir o GitHub sozinho", "Fetch do projeto que está na tela. Só olha, não mexe em nada", 330);
    let opts = [0u32, 5, 10, 30];
    let on = opts.iter().position(|o| *o == set.auto_fetch).unwrap_or(9);
    if let Some(i) = ui.segments(c, &["Nunca", "5 min", "10 min", "30 min"], on) {
        set.auto_fetch = opts[i];
        changed = true;
    }
    let c = l.row(ui, "Pull com rebase", "Seus commits vão para cima dos que chegaram, sem criar um commit de junção", 60);
    if switch(ui, c, set.rebase) {
        set.rebase = !set.rebase;
        changed = true;
    }
    let c = l.row(ui, "Mudanças lado a lado", "Antes à esquerda e depois à direita. Desligado, um embaixo do outro", 60);
    if switch(ui, c, set.split_diff) {
        set.split_diff = !set.split_diff;
        changed = true;
    }

    l.head(ui, "Projetos");
    let c = l.row(ui, "Pastas onde ficam os projetos", "A Garagem mostra tudo o que está dentro delas", 160);
    if ui.button(c, "Adicionar pasta", Some(icon::I_PLUS), Look::Soft, true) {
        acts.add(|a| {
            if let Some(p) = sys::pick_folder(win::hwnd(), "Pasta onde ficam os projetos", None) {
                let p = crate::space::clean(&p);
                if !a.set.folders.contains(&p) {
                    a.set.folders.push(p);
                    a.set.save();
                    crate::garage::rescan(a);
                }
            }
        });
    }
    for (i, f) in set.folders.iter().enumerate() {
        let c = l.row(ui, &f.display().to_string(), "", 30);
        if ui.icon_btn(c.centered(ui.s(26), ui.s(26)), icon::I_X, false, "Tirar da lista. A pasta continua no computador", "") {
            acts.add(move |a| {
                if i < a.set.folders.len() {
                    a.set.folders.remove(i);
                    a.set.save();
                    crate::garage::rescan(a);
                }
            });
        }
    }

    l.head(ui, "Windows");
    let c = l.row(ui, "Abrir com o Turbo", "Aparece ao clicar com o botão direito em uma pasta no Explorador", 60);
    if switch(ui, c, me.menu) {
        let on = !me.menu;
        match sys::set_explorer_menu(on) {
            Ok(()) => me.menu = on,
            Err(e) => acts.add(move |a| a.bad(format!("O Windows não deixou mudar: {}", e.message()))),
        }
    }
    l.y += ui.s(40);
    let total = l.y + off - r.y;
    if total != me.h {
        me.h = total;
        ui.again = true;
    }
    ui.g.pop_clip();
    ui.scrollbar(0x0063_0001, &mut me.sc, r, total);
    if changed {
        acts.add(move |a| {
            a.set.save();
            if look {
                a.apply_theme();
            }
        });
    }
}
