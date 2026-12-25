//! O programa: recebe os eventos da janela, desenha cada quadro e guarda o que está aberto.

use crate::cmd;
use crate::deck;
use crate::draft::Drafts;
use crate::garage::{self, Garage};
use crate::geom::{Rect, with_alpha};
use crate::guard;
use crate::icon;
use crate::pop::{self, Acts, Menu, Modal, Pick, PickOut, Picker, Toast, Tone};
use crate::prefs::{self, Prefs};
use crate::settings::{Memory, Mode, Project, Settings};
use crate::side::{self, Sync};
use crate::space::{Body, Space, Tab, same};
use crate::sys;
use crate::term::{self, Shell, Term};
use crate::theme::{self, Theme};
use crate::ui::{Align, Key, LEFT, Look, MIDDLE, Mods, Style, Ui};
use crate::update;
use crate::win::{self, Ev, Hit, Wait};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

pub type Job = Box<dyn FnOnce(&mut App) + Send>;

/// Trabalho em segundo plano. O resultado volta para a tela como uma ação.
#[derive(Clone)]
pub struct Jobs {
    tx: Sender<Job>,
    running: Arc<AtomicUsize>,
}

impl Jobs {
    pub fn new() -> (Self, Receiver<Job>) {
        let (tx, rx) = channel();
        (Self { tx, running: Arc::default() }, rx)
    }
    pub fn send(&self, j: Job) {
        let _ = self.tx.send(j);
        win::wake();
    }
    pub fn run<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&mut App, T) + Send + 'static) {
        let me = self.clone();
        self.running.fetch_add(1, Ordering::AcqRel);
        let go = move || {
            let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            let n = me.running.clone();
            me.send(Box::new(move |a: &mut App| {
                n.fetch_sub(1, Ordering::AcqRel);
                if let Ok(v) = out {
                    done(a, v);
                }
            }));
        };
        if std::thread::Builder::new().name("tarefa".into()).stack_size(512 << 10).spawn(go).is_err() {
            self.running.fetch_sub(1, Ordering::AcqRel);
        }
    }
    pub fn busy(&self) -> bool {
        self.running.load(Ordering::Acquire) > 0
    }
}

/// Quem está com o teclado.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Term,
    Tab,
    Commit,
    Changes,
    History,
    Tree,
    Search,
    Garage,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    Git,
    Files,
    Search,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Work,
    Garage,
    Prefs,
}

/// O que as telas precisam para se desenhar.
pub struct Ctx<'a> {
    pub ui: &'a mut Ui,
    pub acts: &'a mut Acts,
    pub set: &'a Settings,
    pub mem: &'a mut Memory,
    /// Vazio quando há algo aberto por cima.
    pub focus: Option<Focus>,
}

pub struct App {
    pub ui: Ui,
    pub set: Settings,
    pub mem: Memory,
    pub jobs: Jobs,
    rx: Receiver<Job>,
    pub spaces: Vec<Space>,
    pub cur: usize,
    pub focus: Focus,
    pub panel: Panel,
    pub left_open: bool,
    pub page: Page,
    pub garage: Garage,
    pub prefs: Prefs,
    /// Rodando sem janela, nos testes.
    pub headless: bool,
    pub menu: Option<Menu>,
    pub picker: Option<Picker>,
    pub modal: Option<Modal>,
    pub toasts: Vec<Toast>,
    pub acts: Acts,
    next_id: u64,
    /// Escala do monitor, sem o zoom.
    scale: f32,
    /// Para reconhecer clique duplo: quando, onde, quantos e qual botão.
    click: (Instant, i32, i32, u8, usize),
    pub shells: Vec<Shell>,
    pub update: update::State,
    pub drafts: Drafts,
    pub born: Instant,
    child_seen: Option<Instant>,
    child_at: Instant,
    child_busy: bool,
    save_due: Option<Instant>,
    /// Já guardou tudo e só espera a janela sumir. Daqui em diante nada roda: sem projetos na mão, uma tarefa de fundo
    /// acharia que os rascunhos e a lista de projetos sobraram e jogaria fora.
    closing: bool,
    frames: u64,
    strikes: u8,
}

impl App {
    pub fn new(ui: Ui, scale: f32, headless: bool) -> Self {
        let (jobs, rx) = Jobs::new();
        let set = Settings::load();
        guard::load(&set.trusted);
        let mem = Memory::load();
        let now = Instant::now();
        let panel = match mem.panel.as_str() {
            "arquivos" => Panel::Files,
            "busca" => Panel::Search,
            _ => Panel::Git,
        };
        let left_open = mem.left_open;
        let mut a = Self {
            ui,
            set,
            mem,
            jobs,
            rx,
            spaces: Vec::new(),
            cur: 0,
            focus: Focus::Term,
            panel,
            left_open,
            page: Page::Work,
            garage: Garage::default(),
            prefs: Prefs::default(),
            headless,
            menu: None,
            picker: None,
            modal: None,
            toasts: Vec::new(),
            acts: Acts::default(),
            next_id: 0,
            scale,
            click: (now, 0, 0, 0, 0),
            shells: Vec::new(),
            update: update::State::default(),
            drafts: Drafts::default(),
            born: now,
            child_seen: None,
            child_at: now,
            child_busy: false,
            save_due: None,
            closing: false,
            frames: 0,
            strikes: 0,
        };
        a.apply_theme();
        a
    }

    /// Reabre o que estava aberto da última vez, mais o que veio pela linha de comando.
    pub fn start(&mut self, paths: &[String]) {
        if !self.headless {
            self.greet_update();
            self.jobs.run(
                || {
                    update::sweep();
                    sys::sweep_pasted();
                },
                |_, ()| {},
            );
        }
        let old = std::mem::take(&mut self.mem.projects);
        let cur = self.mem.current;
        for p in old.iter().filter(|p| p.path.is_dir()) {
            let id = self.fresh_id() as u32;
            let mut s = Space::new(id, &p.path);
            self.mem.paint(&s.name);
            for f in p.files.iter().filter(|f| f.is_file()) {
                let id = self.fresh_id();
                s.restore(Tab::file_tab(id, f));
            }
            s.tab = p.active.min(s.tabs.len().saturating_sub(1));
            self.spaces.push(s);
            self.probe(id);
        }
        self.mem.projects = old;
        if !self.spaces.is_empty() {
            self.cur = cur.min(self.spaces.len() - 1);
            self.focus = Focus::Term;
        }
        for p in paths {
            self.open_path(p);
        }
        self.bring_drafts();
        if self.spaces.is_empty() {
            self.show_garage();
        }
        self.retitle();
    }

    pub fn fresh_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
    pub fn page_now(&self) -> Page {
        if self.spaces.is_empty() && self.page == Page::Work { Page::Garage } else { self.page }
    }
    pub fn popup_open(&self) -> bool {
        self.menu.is_some() || self.picker.is_some() || self.modal.is_some()
    }

    // ---- um giro do programa ----

    /// Trata os eventos, desenha e devolve o que mudou na tela e quando acordar de novo.
    pub fn run(&mut self, evs: Vec<Ev>) -> (Vec<Rect>, Wait) {
        if self.closing {
            return (Vec::new(), Wait::Forever);
        }
        let mut need = !evs.is_empty() || self.frames == 0 || self.ui.animate || self.ui.wake.is_some_and(|t| t <= Instant::now());
        while let Ok(j) = self.rx.try_recv() {
            j(self);
            need = true;
        }
        for e in evs {
            self.event(e);
        }
        let (wake, moved) = self.pulse();
        // Só chegou saída de um terminal que não está à vista: não há o que desenhar.
        if !need && !moved {
            if let Some(w) = wake {
                self.ui.wake_at(w);
            }
            return (Vec::new(), self.ui.wake.map_or(Wait::Forever, Wait::Until));
        }
        self.frame();
        for _ in 0..3 {
            if !self.ui.again || self.closing {
                break;
            }
            self.frame();
        }
        if self.closing {
            return (Vec::new(), Wait::Forever);
        }
        let dirty = self.ui.g.end();
        if let Some(w) = wake {
            self.ui.wake_at(w);
        }
        self.tick();
        win::set_cursor(self.ui.cursor);
        win::set_caret(self.ui.caret);
        self.strikes = 0;
        let wait = if self.ui.animate {
            Wait::Frame
        } else {
            match self.ui.wake {
                Some(t) => Wait::Until(t),
                None => Wait::Forever,
            }
        };
        (dirty, wait)
    }

    /// Um defeito interrompeu o quadro. O programa e os terminais continuam; o que estava por cima se fecha.
    pub fn recover(&mut self) -> Wait {
        self.strikes = self.strikes.saturating_add(1);
        self.menu = None;
        self.picker = None;
        self.modal = None;
        self.acts.0.clear();
        self.clear_shots();
        match self.strikes {
            1 => self.bad("Algo deu errado por dentro, mas nada do que está aberto se perdeu"),
            2 => {
                if let Some(s) = self.now_mut() {
                    s.term_max = true;
                }
            }
            _ => self.page = Page::Garage,
        }
        // Se nem assim passar, tenta com calma, sem gastar o processador.
        if self.strikes > 5 { Wait::Until(Instant::now() + Duration::from_secs(1)) } else { Wait::Frame }
    }

    fn event(&mut self, e: Ev) {
        match e {
            Ev::Size(w, h) => {
                self.ui.g.resize(w, h);
                win::set_canvas(self.ui.g.canvas(), w, h);
                self.remember();
            }
            Ev::Dpi(k) => {
                self.scale = k;
                self.apply_theme();
            }
            Ev::Focus(on) => {
                self.ui.focused_window = on;
                self.read_mods();
                if on {
                    // Voltou para a janela: pode ter mudado algo enquanto isso.
                    self.check_files();
                    if let Some(id) = self.now().map(|s| s.id) {
                        self.refresh(id);
                    }
                } else {
                    self.ui.inp.down = [false; 3];
                }
            }
            Ev::Mods => self.read_mods(),
            Ev::Move(x, y) => {
                let i = &mut self.ui.inp;
                (i.mx, i.my, i.mouse_in) = (x, y, true);
                self.read_mods();
            }
            Ev::Leave => {
                if !self.ui.inp.down.contains(&true) {
                    self.ui.inp.mouse_in = false;
                }
            }
            Ev::Down(b, x, y) => {
                self.read_mods();
                let now = Instant::now();
                let (t, cx, cy, n, was) = self.click;
                let quick = was == b && now.duration_since(t) < Duration::from_millis(450) && (x - cx).abs() < 5 && (y - cy).abs() < 5;
                let n = if quick { n % 3 + 1 } else { 1 };
                self.click = (now, x, y, n, b);
                let i = &mut self.ui.inp;
                (i.mx, i.my, i.mouse_in) = (x, y, true);
                i.clicks = n;
                i.down[b] = true;
                i.pressed[b] = true;
                i.press_at[b] = (x, y);
                self.frame();
            }
            Ev::Up(b, x, y) => {
                let i = &mut self.ui.inp;
                (i.mx, i.my) = (x, y);
                if i.down[b] {
                    i.down[b] = false;
                    i.released[b] = true;
                    self.frame();
                }
            }
            Ev::Wheel(v, h) => {
                self.read_mods();
                self.ui.inp.wheel += v;
                self.ui.inp.hwheel += h;
                if self.ui.inp.mods.ctrl && v != 0.0 {
                    self.ui.inp.wheel = 0.0;
                    self.zoom(if v > 0.0 { 1 } else { -1 });
                }
            }
            Ev::Key(k) => {
                // Letra comum chega logo depois como texto; aqui não faz nada.
                if !k.m.ctrl && !k.m.alt && (0x30..=0x5a).contains(&k.vk) {
                    return;
                }
                if !self.ui.inp.text.is_empty() {
                    self.frame();
                }
                self.ui.inp.mods = k.m;
                self.ui.inp.key = Some(k);
                self.frame();
            }
            Ev::Char(c) => self.ui.inp.text.push(c),
            Ev::Drop(v, x, y) => self.dropped(v, x, y),
            Ev::Theme => {
                if self.set.mode == Mode::System {
                    self.apply_theme();
                }
            }
            Ev::Close => self.ask_close(),
            Ev::Open(p) => self.open_path(&p),
        }
    }

    fn read_mods(&mut self) {
        if !self.headless {
            self.ui.inp.mods = win::mods();
        }
    }

    fn clear_shots(&mut self) {
        let i = &mut self.ui.inp;
        i.pressed = [false; 3];
        i.released = [false; 3];
        i.wheel = 0.0;
        i.hwheel = 0.0;
        i.key = None;
        i.text.clear();
    }

    fn frame(&mut self) {
        self.frames += 1;
        self.ui.begin();
        cmd::hotkeys(self);
        self.paint();
        self.ui.finish();
        self.clear_shots();
        let acts = std::mem::take(&mut self.acts.0);
        if !acts.is_empty() {
            for f in acts {
                f(self);
            }
            self.ui.again = true;
        }
    }

    /// Recolhe o que os terminais disseram e cuida do que tem hora marcada.
    /// Devolve quando acordar e se algo que aparece na tela mudou.
    fn pulse(&mut self) -> (Option<Instant>, bool) {
        let now = Instant::now();
        let mut moved = false;
        let mut wake: Option<Instant> = None;
        let mut soon = |t: Instant| wake = Some(wake.map_or(t, |w: Instant| w.min(t)));
        let work = self.page_now() == Page::Work;
        let front = self.ui.focused_window;
        let mut rang = false;
        let mut newest: Option<Instant> = None;
        let mut pids = Vec::new();
        for (i, s) in self.spaces.iter_mut().enumerate() {
            let shown = work && i == self.cur && (s.term_open || s.tabs.is_empty());
            let on = s.term;
            for (n, t) in s.terms.iter_mut().enumerate() {
                let was = deck::Life::of(t, now);
                let seen = shown && n == on;
                rang |= t.collect(seen, seen && front);
                moved |= seen || was != deck::Life::of(t, now) || t.exited().is_some();
                if t.working(now) {
                    soon(t.last_output + Duration::from_millis(1650));
                }
                if t.exited().is_none() {
                    pids.push(t.pid);
                    newest = newest.max(Some(t.last_output));
                }
            }
            // Terminal que terminou sem erro some sozinho.
            if s.terms.iter().any(|t| t.exited() == Some(0)) {
                let keep = s.terms.get(s.term).map(|t| t.id);
                s.terms.retain(|t| t.exited() != Some(0));
                s.term = s.terms.iter().position(|t| Some(t.id) == keep).unwrap_or(s.terms.len().saturating_sub(1));
                if s.terms.is_empty() {
                    s.term_open = false;
                    s.term_max = false;
                    if i == self.cur && self.focus == Focus::Term && !s.tabs.is_empty() {
                        self.focus = Focus::Tab;
                    }
                }
            }
        }
        if rang && !self.ui.focused_window {
            win::flash();
        }
        // Nome do programa que roda em cada terminal: confere pouco depois de haver movimento.
        if newest > self.child_seen && !self.child_busy {
            let due = newest
                .map_or(now, |n| n + Duration::from_millis(600))
                .min(self.child_at + Duration::from_secs(3))
                .max(self.child_at + Duration::from_millis(600));
            if now >= due {
                self.child_seen = newest;
                self.child_at = now;
                self.child_busy = true;
                self.jobs.run(
                    move || term::running(&pids),
                    |a, m: HashMap<u32, String>| {
                        a.child_busy = false;
                        for t in a.spaces.iter_mut().flat_map(|s| &mut s.terms) {
                            t.child = m.get(&t.pid).cloned();
                        }
                    },
                );
            } else {
                soon(due);
            }
        }
        if let Some(d) = self.save_due {
            if now >= d {
                self.save_state();
            } else {
                soon(d);
            }
        }
        (wake, moved)
    }

    // ---- desenho ----

    fn paint(&mut self) {
        let mut all = Rect::new(0, 0, self.ui.g.w, self.ui.g.h);
        // Com algo aberto por cima, o teclado é dele.
        let popup = self.popup_open();
        let held = popup.then(|| (self.ui.inp.key.take(), std::mem::take(&mut self.ui.inp.text)));
        let focus = (!popup).then_some(self.focus);
        self.ui.g.rect(all, self.ui.t.panel);
        let bar = all.cut_top(self.ui.s(34));
        let foot = all.cut_bottom(self.ui.s(30));
        self.title_bar(bar);
        match self.page_now() {
            Page::Work => self.work(all, focus),
            Page::Garage => garage::draw(self, all, focus.is_some()),
            Page::Prefs => prefs::draw(self, all, focus.is_some()),
        }
        self.status_bar(foot);
        if let Some((k, t)) = held {
            self.ui.inp.key = k;
            self.ui.inp.text = t;
        }
        self.popups(foot.y);
    }

    fn popups(&mut self, bottom: i32) {
        pop::draw_toasts(&mut self.toasts, &mut self.ui, &mut self.acts, bottom);
        if self.modal.is_some() {
            self.picker = None;
        }
        if let Some(mut p) = self.picker.take() {
            match p.draw(&mut self.ui, &mut self.acts) {
                PickOut::Keep => self.picker = Some(p),
                PickOut::Close => self.ui.again = true,
                PickOut::Tab(k) => self.acts.add(move |a| a.show_pick(k)),
            }
        }
        if let Some(mut m) = self.modal.take() {
            if m.draw(&mut self.ui, &mut self.acts) {
                self.modal = Some(m);
            } else {
                self.ui.again = true;
            }
        }
        if let Some(mut m) = self.menu.take() {
            if m.draw(&mut self.ui, &mut self.acts) {
                self.menu = Some(m);
            } else {
                self.ui.again = true;
            }
        }
    }

    fn show_pick(&mut self, k: Pick) {
        match k {
            Pick::Branches => self.pick_branch(),
            Pick::Worktrees => self.pick_worktree(),
            Pick::Stashes => self.pick_stash(),
            _ => {}
        }
    }

    fn work(&mut self, mut r: Rect, focus: Option<Focus>) {
        let Self { ui, acts, set, mem, jobs, spaces, panel, left_open, cur, .. } = self;
        let Some(s) = spaces.get_mut(*cur) else { return };
        if *left_open {
            let min = ui.s(240);
            let w = ui.s(mem.left_w as i32).min(r.w - ui.s(320)).max(min);
            let d = r.cut_left(w);
            let grab = Rect::new(d.right() - ui.s(4), d.y, ui.s(7), d.h);
            if let Some(v) = ui.splitter(1, grab, false, mem.left_w) {
                mem.left_w = v.clamp(240.0, 900.0);
                acts.add(Self::remember);
            }
            let line = Rect::new(d.right() - 1, d.y, 1, d.h);
            let inner = Rect { w: d.w - 1, ..d };
            ui.g.push_clip(inner);
            match panel {
                Panel::Git => side::draw(&mut Ctx { ui, acts, set, mem, focus }, s, inner),
                Panel::Files => {
                    ui.g.rect(inner, ui.t.panel);
                    let none = HashMap::new();
                    let marks = s.repo.as_ref().map_or(&none, |r| &r.marks);
                    s.tree.draw(ui, acts, inner, focus == Some(Focus::Tree), marks);
                    if s.repo.is_some() {
                        let ask = s.tree.unasked();
                        if !ask.is_empty() {
                            let (id, root) = (s.id, s.tree.root.clone());
                            jobs.run(
                                move || {
                                    let hit = crate::git::ignored(&root, &ask);
                                    (ask, hit)
                                },
                                move |a, (ask, hit)| {
                                    if let Some(s) = a.by_id(id) {
                                        s.tree.set_ignored(&ask, hit);
                                    }
                                },
                            );
                        }
                    }
                }
                Panel::Search => {
                    ui.g.rect(inner, ui.t.panel);
                    let root = s.path.clone();
                    s.search.draw(ui, acts, jobs, s.id, &root, inner, focus == Some(Focus::Search));
                }
            }
            ui.g.pop_clip();
            ui.g.rect(line, ui.t.border);
        }
        deck::draw(&mut Ctx { ui, acts, set, mem, focus }, s, r);
    }

    fn title_bar(&mut self, bar: Rect) {
        let page = self.page_now();
        let Self { ui, acts, spaces, cur, mem, .. } = self;
        let t = ui.t.clone();
        ui.g.rect(bar, t.bar);
        ui.g.rect(Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), t.border);
        let mut hit = Hit { bar, ..Default::default() };
        let mut n = 0;
        let mut hole = |hit: &mut Hit, r: Rect| {
            if n < hit.holes.len() {
                hit.holes[n] = r;
                n += 1;
            }
        };
        let mut b = bar;
        let bw = ui.s(46);
        hit.close = b.cut_right(bw);
        hit.max = b.cut_right(bw);
        hit.min = b.cut_right(bw);
        let max_icon = if win::is_max() { icon::I_COPY } else { icon::I_SQUARE };
        for (r, i, k) in [(hit.min, icon::I_MINUS, 0), (hit.max, max_icon, 1), (hit.close, icon::I_X, 2)] {
            let over = ui.over(r);
            if over {
                ui.g.rect(r, if k == 2 { 0xffc4_2b1c } else { with_alpha(t.text, 26) });
            }
            let c = if over && k == 2 {
                0xffff_ffff
            } else if ui.focused_window {
                t.text
            } else {
                t.faint
            };
            ui.icon(r, i, if k == 1 { 12 } else { 15 }, c);
            if ui.clicked(r) {
                match k {
                    0 => win::minimize(),
                    1 => win::toggle_max(),
                    _ => acts.add(Self::ask_close),
                }
            }
        }
        b.cut_right(ui.s(8));

        let m = b.cut_left(ui.s(42));
        hole(&mut hit, m);
        let mb = m.centered(ui.s(30), ui.s(26));
        if ui.icon_btn(mb, icon::I_MENU, false, "Menu", "") {
            acts.add(move |a| a.main_menu(mb.x, mb.bottom() + 4));
        }

        // Direita: tema, sincronizar e ramo do projeto à vista.
        let tb = b.cut_right(ui.s(32)).centered(ui.s(28), ui.s(26));
        hole(&mut hit, tb);
        let (ti, tip) = if t.dark { (icon::I_SUN, "Mudar para o tema claro") } else { (icon::I_MOON, "Mudar para o tema escuro") };
        if ui.icon_btn(tb, ti, false, tip, "Ctrl+Shift+L") {
            acts.add(Self::flip_theme);
        }
        let shown = if page == Page::Work { spaces.get(*cur) } else { None };
        if let Some(r) = shown.and_then(|s| s.repo.as_deref()).filter(|r| r.ready) {
            if let Some(o) = r.op.as_ref().filter(|o| !o.quiet) {
                let w = ui.s(60);
                let c = b.cut_right(w);
                let pct = o.pr.pct.load(Ordering::Acquire).checked_sub(1);
                ui.lights(c.x + ui.s(6), c.cy(), pct, o.since);
            } else if let Some(y) = Sync::of(r) {
                let (i, label) = y.short();
                let st = ui.st(t.text);
                let w = ui.s(14) + ui.s(18) + if label.is_empty() { 0 } else { ui.width(&label, st) + ui.s(4) };
                let sb = b.cut_right(w).centered(w, ui.s(26));
                hole(&mut hit, sb);
                if ui.over(sb) {
                    ui.g.round(sb, ui.s(4), with_alpha(t.text, if ui.holding(sb) { 40 } else { 24 }));
                    ui.cursor = crate::ui::Cursor::Hand;
                }
                let mut c = sb.inset(ui.s(7), 0);
                let hot = !matches!(y, Sync::Fetch);
                ui.icon(c.cut_left(ui.s(16)), i, 14, if hot { t.accent } else { t.muted });
                c.cut_left(ui.s(4));
                ui.text_in(c, &label, st, Align::Left);
                ui.tip(sb, &y.tip(r), "");
                if ui.clicked(sb) {
                    acts.add(move |a| y.go(a));
                }
            }
            let name = r.branch();
            let st = ui.st(t.muted);
            let w = (ui.width(&name, st) + ui.s(50)).min(ui.s(240)).min(b.w / 3);
            let rb = b.cut_right(w).centered(w, ui.s(26));
            hole(&mut hit, rb);
            if ui.over(rb) {
                ui.g.round(rb, ui.s(4), with_alpha(t.text, if ui.holding(rb) { 40 } else { 24 }));
                ui.cursor = crate::ui::Cursor::Hand;
            }
            let mut c = rb.inset(ui.s(7), 0);
            ui.icon(c.cut_left(ui.s(14)), icon::I_GIT_BRANCH, 13, t.muted);
            ui.icon(c.cut_right(ui.s(12)), icon::I_CHEVRON_DOWN, 12, t.faint);
            c.cut_left(ui.s(5));
            ui.text_in(c, &name, st, Align::Left);
            ui.tip(rb, "Trocar de ramo", "Ctrl+Shift+B");
            if ui.clicked(rb) {
                acts.add(Self::pick_branch);
            }
        }
        b.cut_right(ui.s(24));

        // Abas dos projetos, com a cor de cada um, como a faixa da equipe na transmissão da corrida.
        let plus_w = ui.s(32);
        let room = b.w - plus_w;
        let st = ui.st(t.text);
        let want: Vec<i32> = spaces
            .iter()
            .map(|s| {
                let k = if s.changes() > 0 { ui.width(&s.changes().to_string(), ui.small(0)) + ui.s(6) } else { 0 };
                (ui.width(&s.name, st) + k + ui.s(46)).min(ui.s(230))
            })
            .collect();
        let total: i32 = want.iter().sum();
        let mut x = b.x;
        let now = ui.now;
        let count = spaces.len();
        let mut swap = None;
        for (i, s) in spaces.iter().enumerate() {
            let w = if total <= room { want[i] } else { (i64::from(want[i]) * i64::from(room) / i64::from(total)) as i32 };
            let r = Rect::new(x, bar.y, w, bar.h);
            x += w;
            let on = i == *cur && page == Page::Work;
            let over = ui.over(r);
            let id = 0x0070_0000 | u64::from(s.id);
            if on {
                let face = Rect::new(r.x, r.y + ui.s(5), r.w, r.h - ui.s(5));
                ui.g.round(Rect { h: face.h + ui.s(6), ..face }.intersect(bar), ui.s(6), t.panel);
                ui.g.rect(Rect::new(face.x, face.y + ui.s(6), face.w, face.h - ui.s(6)), t.panel);
            } else if over {
                ui.g.round(Rect::new(r.x + ui.s(1), r.y + ui.s(5), r.w - ui.s(2), r.h - ui.s(9)), ui.s(5), with_alpha(t.text, 20));
            }
            let mut c = Rect::new(r.x + ui.s(9), r.y + ui.s(4), r.w - ui.s(14), r.h - ui.s(5));
            let tint = t.tint(mem.tint(&s.name));
            let bar_h = ui.s(14);
            ui.g.round(Rect::new(c.x, c.cy() - bar_h / 2, ui.s(3), bar_h), ui.s(1), if on || over { tint } else { with_alpha(tint, 170) });
            c.cut_left(ui.s(10));
            // No lugar do número aparece o X quando o mouse passa.
            let tail = c.cut_right(ui.s(20));
            let mut close = false;
            if over && w > ui.s(60) {
                let xb = tail.centered(ui.s(18), ui.s(18));
                let hot = ui.over(xb);
                if hot {
                    ui.g.round(xb, ui.s(3), with_alpha(t.text, 34));
                }
                ui.icon(xb, icon::I_X, 12, if hot { t.text } else { t.muted });
                close = ui.clicked(xb) || hot && ui.pressed(xb);
                if ui.clicked(xb) {
                    acts.add(move |a| a.close_project(i));
                }
            } else {
                let busy = s.repo.as_ref().and_then(|r| r.op.as_ref()).is_some_and(|o| !o.quiet);
                let life = deck::life(&s.terms, now);
                if busy {
                    ui.spinner(tail, t.muted);
                } else if let Some(c) = life.color(&t) {
                    let pulse = if life == deck::Life::Working { deck::beat(ui) } else { 255 };
                    ui.g.disc(tail.cx() as f32, tail.cy() as f32, 3.2 * ui.k, with_alpha(c, pulse));
                } else if s.changes() > 0 {
                    let sm = ui.small(if on { t.modified } else { t.faint });
                    let n = s.changes();
                    let n = if n > 999 { "999+".to_owned() } else { n.to_string() };
                    let w = ui.width(&n, sm).max(tail.w);
                    ui.text_in(Rect::new(tail.right() - w, tail.y, w, tail.h), &n, sm, Align::Right);
                    c.w -= w - tail.w + ui.s(4);
                }
            }
            let name_st = Style { color: if on { t.text } else { t.muted }, ..st };
            ui.text_in(c, &s.name, name_st, Align::Left);
            let tip = format!("{}{}", s.path.display(), deck::life(&s.terms, now).say());
            ui.tip(r, &tip, &if i < 9 { format!("Ctrl+{}", i + 1) } else { String::new() });
            if ui.pressed(r) && !close {
                acts.add(move |a| a.show_project(i));
                ui.drag = id;
            }
            if ui.over(r) && ui.inp.pressed[MIDDLE] {
                acts.add(move |a| a.close_project(i));
            }
            if ui.right_clicked(r) {
                let (mx, my) = (ui.inp.mx, ui.inp.my);
                acts.add(move |a| a.project_menu(i, mx, my));
            }
            // Arrastar muda a ordem.
            if ui.drag == id && ui.inp.down[LEFT] {
                if ui.inp.mx < r.x && i > 0 {
                    swap = Some((i, i - 1));
                } else if ui.inp.mx > r.right() && i + 1 < count {
                    swap = Some((i, i + 1));
                }
            }
        }
        if count > 0 {
            hole(&mut hit, Rect::new(b.x, bar.y, x - b.x, bar.h));
        }
        let pb = Rect::new(x + ui.s(3), bar.y, plus_w, bar.h).centered(ui.s(26), ui.s(26));
        hole(&mut hit, pb);
        if ui.icon_btn(pb, icon::I_PLUS, page == Page::Garage && count > 0, "Abrir outro projeto", "Ctrl+Shift+H") {
            acts.add(Self::show_garage);
        }
        if let Some((a, c)) = swap {
            spaces.swap(a, c);
            if *cur == a {
                *cur = c;
            } else if *cur == c {
                *cur = a;
            }
            acts.add(Self::remember);
        }
        win::set_hit(hit);
    }

    fn status_bar(&mut self, foot: Rect) {
        let page = self.page_now();
        let Self { ui, acts, spaces, cur, panel, left_open, update, .. } = self;
        let t = ui.t.clone();
        ui.g.rect(foot, t.bar);
        ui.g.rect(Rect::new(foot.x, foot.y, foot.w, 1), t.border);
        let mut b = foot.inset(ui.s(6), 0);
        let work = page == Page::Work;
        for (i, tip, keys, on, k) in [
            (icon::I_GAUGE, "Garagem: todos os projetos", "Ctrl+Shift+H", page == Page::Garage, 0),
            (icon::I_GIT_BRANCH, "Git", "Ctrl+Shift+G", work && *left_open && *panel == Panel::Git, 1),
            (icon::I_LIST_TREE, "Arquivos", "Ctrl+Shift+E", work && *left_open && *panel == Panel::Files, 2),
            (icon::I_SEARCH, "Procurar no projeto", "Ctrl+Shift+F", work && *left_open && *panel == Panel::Search, 3),
        ] {
            let r = b.cut_left(ui.s(30)).centered(ui.s(26), ui.s(24));
            if ui.icon_btn(r, i, on, tip, keys) {
                acts.add(move |a| match k {
                    0 => {
                        if a.page == Page::Garage && !a.spaces.is_empty() {
                            a.page = Page::Work;
                        } else {
                            a.show_garage();
                        }
                    }
                    1 => a.toggle_panel(Panel::Git),
                    2 => a.toggle_panel(Panel::Files),
                    _ => a.toggle_panel(Panel::Search),
                });
            }
        }
        b.cut_left(ui.s(10));
        let s = spaces.get(*cur).filter(|_| work);
        let Some(s) = s else {
            Self::memory(ui, &mut b);
            Self::update_chip(ui, acts, update, &mut b);
            return;
        };
        let on = s.term_open || s.tabs.is_empty();
        let tb = b.cut_right(ui.s(30)).centered(ui.s(26), ui.s(24));
        if ui.icon_btn(tb, icon::I_SQUARE_TERMINAL, on && !s.terms.is_empty(), "Terminal", "Ctrl+J") {
            acts.add(Self::toggle_term);
        }
        Self::memory(ui, &mut b);
        Self::update_chip(ui, acts, update, &mut b);
        let sm = ui.small(t.muted);
        let e = s.tabs.get(s.tab).filter(|_| !s.term_max).and_then(Tab::file).filter(|e| e.is_text());
        if let Some(e) = e {
            let mut chip = |ui: &mut Ui, label: &str, tip: &str| {
                let w = ui.width(label, sm) + ui.s(14);
                let r = b.cut_right(w).centered(w, ui.s(22));
                if ui.over(r) {
                    ui.g.round(r, ui.s(3), with_alpha(ui.t.text, 24));
                }
                ui.text_in(r, label, sm, Align::Center);
                ui.tip(r, tip, "");
                ui.clicked(r)
            };
            chip(ui, e.lang.name, "Linguagem reconhecida");
            if chip(ui, if e.crlf { "CRLF" } else { "LF" }, "Fim de linha: clique para trocar") {
                acts.add(|a| {
                    if let Some(e) = a.now_mut().and_then(Space::editor) {
                        e.crlf = !e.crlf;
                    }
                    a.save();
                });
            }
            chip(ui, e.enc.name(), "Formato das letras no arquivo");
            let (p, n) = (e.t.cur, e.t.sel());
            let col = e.t.lines[p.l][..p.c].chars().count() + 1;
            let mut label = format!("Ln {}, Col {col}", p.l + 1);
            if e.t.has_sel() {
                let c = e.t.slice(n.0, n.1).chars().count();
                label += &format!("  ({c} escolhidas)");
            }
            if chip(ui, &label, "Ir para uma linha") {
                acts.add(cmd::pick_line);
            }
        }
        // À esquerda, o que está em andamento.
        if let Some(o) = s.repo.as_ref().and_then(|r| r.op.as_ref()) {
            let pct = o.pr.pct.load(Ordering::Acquire).checked_sub(1);
            let phase = o.pr.phase.lock().map(|p| p.clone()).unwrap_or_default();
            let c = if o.quiet { t.faint } else { t.text };
            let label = match (o.quiet, pct) {
                (true, _) => "Conferindo novidades".to_owned(),
                (_, Some(p)) => format!("{}  {} {p}%", o.name, phase.to_lowercase()),
                _ => format!("{}…", o.name),
            };
            let st = ui.small(c);
            let w = ui.text_in(b, &label, st, Align::Left);
            b.cut_left(w + ui.s(8));
        } else if let Some(r) = s.repo.as_ref().filter(|r| r.pending > 0) {
            // A maioria termina antes de dar para ler; só avisa quando demora.
            let due = r.since + Duration::from_millis(300);
            if ui.now >= due {
                ui.spinner(b.cut_left(ui.s(14)), t.muted);
                b.cut_left(ui.s(7));
                let st = ui.small(t.text);
                ui.text_in(b, if r.committing { "Fazendo o commit…" } else { "Trabalhando no Git…" }, st, Align::Left);
            } else {
                ui.wake_at(due);
            }
        } else if let Some(f) = s.repo.as_ref().and_then(|r| r.fail.as_ref()) {
            let st = ui.small(t.error);
            ui.text_in(b, f, st, Align::Left);
        }
    }

    /// Versão nova: o que está acontecendo, ou o botão para entrar nela.
    fn update_chip(ui: &mut Ui, acts: &mut Acts, s: &update::State, b: &mut Rect) {
        let Some((i, label, ready)) = update::chip(s) else { return };
        let c = if ready { ui.t.accent } else { ui.t.faint };
        let st = ui.small(c);
        let w = ui.width(&label, st) + 2 * ui.s(7) + ui.s(14) + ui.s(5);
        let r = b.cut_right(w + ui.s(6)).centered(w, ui.s(22));
        if ready && ui.over(r) {
            ui.g.round(r, ui.s(3), with_alpha(ui.t.accent, 34));
            ui.cursor = crate::ui::Cursor::Hand;
        }
        let mut a = r.inset(ui.s(7), 0);
        ui.icon(a.cut_left(ui.s(14)), i, 13, c);
        a.cut_left(ui.s(5));
        ui.text_in(a, &label, st, Align::Left);
        if ready {
            ui.tip(r, "A versão nova já está instalada. Clique para fechar e abrir de novo nela", "");
            if ui.clicked(r) {
                acts.add(Self::ask_reopen);
            }
        }
    }

    fn memory(ui: &mut Ui, b: &mut Rect) {
        let mb = sys::memory_mb().0;
        // De dois em dois, para o número não ficar dançando.
        let label = format!("{} MB", (mb / 2.0).round() as i64 * 2);
        let st = ui.small(ui.t.faint);
        let w = ui.width(&label, st) + ui.s(14);
        let r = b.cut_right(w);
        ui.text_in(r, &label, st, Align::Center);
        ui.tip(r, "Memória que o Turbo está usando", "");
    }

    // ---- menus gerais ----

    pub fn main_menu(&mut self, x: i32, y: i32) {
        let mode = self.set.mode;
        let set = |m: Mode| {
            move |a: &mut App| {
                a.set.mode = m;
                a.set.save();
                a.apply_theme();
            }
        };
        let has = !self.spaces.is_empty();
        self.menu = Some(
            Menu::new(x, y)
                .item("Garagem", "Ctrl+Shift+H", icon::I_GAUGE, Self::show_garage)
                .item("Abrir pasta…", "Ctrl+O", icon::I_FOLDER_OPEN, Self::ask_folder)
                .item("Clonar do GitHub…", "", icon::I_CLOUD_DOWNLOAD, garage::pick_clone)
                .item("Projeto novo…", "", icon::I_FOLDER_PLUS, garage::ask_new)
                .sep()
                .item("Comandos e atalhos", "Ctrl+Shift+P", icon::I_COMMAND, cmd::palette)
                .item("Ir para arquivo", "Ctrl+P", icon::I_FILE_SEARCH, cmd::pick_file)
                .only_if(has)
                .item("Rodar um script do projeto", "Ctrl+Shift+X", icon::I_PLAY, cmd::pick_script)
                .only_if(has)
                .sep()
                .check("Tema do Windows", mode == Mode::System, set(Mode::System))
                .check("Tema claro", mode == Mode::Light, set(Mode::Light))
                .check("Tema escuro", mode == Mode::Dark, set(Mode::Dark))
                .sep()
                .item("Ajustes", "Ctrl+,", icon::I_SETTINGS, prefs::enter)
                .item("Procurar versão nova", "", icon::I_REFRESH_CW, |a| a.look_for_update(true))
                .item("Sobre o Turbo", "", icon::I_INFO, Self::about)
                .sep()
                .item("Fechar o Turbo", "Alt+F4", icon::I_POWER, Self::ask_close),
        );
    }

    fn project_menu(&mut self, i: usize, x: i32, y: i32) {
        let Some(s) = self.spaces.get(i) else { return };
        let (p, p2, web) = (s.path.clone(), s.path.display().to_string(), s.repo.as_ref().and_then(|r| r.web.clone()));
        let pinned = self.mem.pinned.contains(&s.path);
        let path = s.path.clone();
        let mut m = Menu::new(x, y)
            .check("Fixar no alto da Garagem", pinned, move |a| {
                if pinned {
                    a.mem.pinned.retain(|q| *q != path);
                } else {
                    a.mem.pinned.push(path);
                }
                a.remember();
            })
            .item("Mostrar no Explorador", "", icon::I_FOLDER_SEARCH, move |_| sys::open_folder(&p))
            .item("Copiar caminho", "", icon::I_COPY, move |_| sys::clipboard_set(&p2));
        if let Some(w) = web {
            m = m.item("Abrir no GitHub", "", icon::I_GLOBE, move |_| sys::open_external(w));
        }
        self.menu = Some(m.sep().item("Fechar projeto", "", icon::I_X, move |a| a.close_project(i)));
    }

    pub fn about(&mut self) {
        let text = format!(
            "Versão {}. Projetos, Git, terminal e editor num programa só, feito em Rust e sem navegador por dentro.\n\nCódigo aberto, licença MIT. Usa o motor de terminal do Alacritty, as letras IBM Plex Sans e Lilex, os ícones Lucide e Catppuccin e as cores One, do Atom.",
            update::NOW
        );
        self.modal = Some(
            Modal::new("Turbo", text)
                .button("Licenças", Look::Soft, |a, _| a.licences())
                .button("Ver o código no GitHub", Look::Soft, |_, _| sys::open_external(env!("CARGO_PKG_REPOSITORY")))
                .cancel("Fechar"),
        );
    }

    /// As licenças de tudo o que vai dentro do programa, no leitor de texto da pessoa.
    fn licences(&mut self) {
        let p = sys::data_dir().join("LICENCAS.txt");
        match std::fs::write(&p, include_str!("../LICENCAS.txt")) {
            Ok(()) => sys::open_external(&p),
            Err(e) => self.bad(format!("Não consegui abrir as licenças: {e}")),
        }
    }

    // ---- avisos ----

    pub fn good(&mut self, s: impl Into<String>) {
        self.toast(Toast::new(Tone::Good, s));
    }
    pub fn info(&mut self, s: impl Into<String>) {
        self.toast(Toast::new(Tone::Info, s));
    }
    pub fn bad(&mut self, s: impl Into<String>) {
        self.toast(Toast::new(Tone::Bad, s));
    }
    pub fn toast(&mut self, t: Toast) {
        self.toasts.retain(|x| x.title != t.title);
        self.toasts.push(t);
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    // ---- aparência ----

    pub fn apply_theme(&mut self) {
        let dark = match self.set.mode {
            Mode::System => theme::system_is_dark(),
            Mode::Light => false,
            Mode::Dark => true,
        };
        self.ui.k = self.scale * self.set.zoom;
        self.ui.t = Theme::new(dark);
        self.ui.g.repaint_all();
        win::set_dark(dark, self.ui.t.border);
    }
    pub fn flip_theme(&mut self) {
        self.set.mode = if self.ui.t.dark { Mode::Light } else { Mode::Dark };
        self.set.save();
        self.apply_theme();
    }
    /// Aumenta ou diminui tudo; zero volta ao normal.
    pub fn zoom(&mut self, d: i32) {
        self.set.zoom = if d == 0 { 1.0 } else { ((self.set.zoom * 10.0).round() / 10.0 + d as f32 * 0.1).clamp(0.7, 2.0) };
        self.set.save();
        self.apply_theme();
    }
    pub fn retitle(&mut self) {
        match self.now() {
            Some(s) => win::set_title(&format!("{} - Turbo", s.name)),
            None => win::set_title("Turbo"),
        }
    }

    pub fn show_garage(&mut self) {
        self.keep_focus();
        self.page = Page::Garage;
        self.focus = Focus::Garage;
        garage::enter(self);
    }

    pub fn toggle_panel(&mut self, p: Panel) {
        if self.spaces.is_empty() {
            return;
        }
        let shown = self.page == Page::Work && self.left_open && self.panel == p;
        let mine = match p {
            Panel::Git => matches!(self.focus, Focus::Commit | Focus::Changes | Focus::History),
            Panel::Files => self.focus == Focus::Tree,
            Panel::Search => self.focus == Focus::Search,
        };
        self.page = Page::Work;
        if shown && mine {
            self.left_open = false;
            self.back_to_work();
        } else {
            self.left_open = true;
            self.panel = p;
            self.focus = match p {
                Panel::Git => {
                    if self.repo().is_some_and(|r| r.history) {
                        Focus::History
                    } else {
                        Focus::Changes
                    }
                }
                Panel::Files => Focus::Tree,
                Panel::Search => Focus::Search,
            };
        }
        self.remember();
    }
    pub fn toggle_left(&mut self) {
        self.left_open = !self.left_open;
        if !self.left_open {
            self.back_to_work();
        }
        self.remember();
    }
    /// Devolve o teclado para o que está no meio da tela.
    pub fn back_to_work(&mut self) {
        if let Some(s) = self.now() {
            self.focus = if s.tabs.is_empty() || s.term_max { Focus::Term } else { Focus::Tab };
        }
    }

    // ---- terminais ----

    pub fn toggle_term(&mut self) {
        self.page = Page::Work;
        let focus = self.focus;
        let Some(s) = self.now_mut() else { return };
        if s.terms.is_empty() {
            s.term_open = true;
            self.new_terminal(None, None, None);
            return;
        }
        if s.term_open && !s.tabs.is_empty() && focus == Focus::Term {
            s.term_open = false;
            s.term_max = false;
            self.focus = Focus::Tab;
        } else {
            s.term_open = true;
            self.focus = Focus::Term;
        }
    }

    pub fn new_terminal(&mut self, shell: Option<Shell>, cwd: Option<PathBuf>, run: Option<(String, String)>) {
        if self.shells.is_empty() {
            self.shells = term::shells();
        }
        let want = self.set.shell.clone();
        let Some(shell) = shell.or_else(|| self.shells.iter().find(|s| s.name == want).or(self.shells.first()).cloned()) else { return };
        let id = self.fresh_id();
        let size = self.set.term_size;
        let Some(s) = self.spaces.get_mut(self.cur) else { return };
        let cwd = cwd.filter(|c| c.is_dir()).unwrap_or_else(|| s.path.clone());
        let (cols, rows) = Term::fits(&self.ui, s.term_rect, size);
        match Term::new(id, &shell, &cwd, cols, rows, &self.ui.t) {
            Ok(mut t) => {
                if let Some((label, line)) = run {
                    t.label = Some(label);
                    t.write(format!("{line}\r"));
                }
                s.term_open = true;
                s.term_born = true;
                let at = if s.terms.is_empty() { 0 } else { s.term + 1 };
                s.terms.insert(at, t);
                s.term = at;
                self.page = Page::Work;
                self.focus = Focus::Term;
            }
            Err(e) => {
                s.term_born = true;
                self.bad(format!("Não consegui abrir o terminal {}: {e}", shell.name));
            }
        }
    }
    pub fn new_terminal_at(&mut self, dir: PathBuf) {
        self.new_terminal(None, Some(dir), None);
    }

    /// Roda um comando num terminal só dele. Se já existe um parado com o mesmo nome, usa aquele.
    pub fn run_in_terminal(&mut self, line: &str) {
        let label: String = line.chars().take(28).collect();
        if let Some(s) = self.now_mut()
            && let Some(i) = s.terms.iter().position(|t| t.label.as_ref() == Some(&label) && t.child.is_none() && t.exited().is_none())
        {
            s.term = i;
            s.term_open = true;
            s.terms[i].write(format!("{line}\r"));
            self.page = Page::Work;
            self.focus = Focus::Term;
            return;
        }
        self.new_terminal(None, None, Some((label, line.to_owned())));
    }

    pub fn close_term(&mut self, i: usize) {
        let Some(t) = self.now().and_then(|s| s.terms.get(i)) else { return };
        let id = t.id;
        // Pergunta ao Windows agora: o nome guardado pode estar atrasado.
        let busy = if t.exited().is_some() { None } else { term::running(&[t.pid]).remove(&t.pid) };
        if let Some(b) = busy {
            self.modal = Some(
                Modal::new(format!("Encerrar {b}?"), "Ainda está rodando neste terminal. Fechar o terminal encerra o que está dentro.")
                    .warn()
                    .cancel("Cancelar")
                    .button("Encerrar", Look::Danger, move |a, _| a.drop_term(id)),
            );
            return;
        }
        self.drop_term(id);
    }

    fn drop_term(&mut self, id: u64) {
        let Some(s) = self.now_mut() else { return };
        let Some(i) = s.terms.iter().position(|t| t.id == id) else { return };
        s.terms.remove(i);
        if s.term > i || s.term >= s.terms.len() {
            s.term = s.term.saturating_sub(1);
        }
        if s.terms.is_empty() {
            s.term_open = false;
            s.term_max = false;
            self.back_to_work();
        }
    }

    /// Várias linhas num terminal que roda cada uma assim que ela entra: mostra antes o que vai ser colado.
    pub fn ask_paste(&mut self, id: u64, s: String) {
        let text = s.trim_end_matches('\r').replace('\r', "\n");
        let n = text.lines().count();
        self.modal = Some(
            Modal::new(format!("Colar {n} linhas no terminal?"), "Aqui cada linha roda assim que entra. Se veio de um site, leia antes.")
                .detail(&text)
                .cancel("Cancelar")
                .button("Colar", Look::Primary, move |a, _| {
                    if let Some(t) = a.spaces.iter().flat_map(|s| &s.terms).find(|t| t.id == id) {
                        t.paste_lines(s);
                    }
                }),
        );
    }

    /// Abre o arquivo pelo Windows. Programa e script rodariam na hora, então pergunta antes.
    pub fn open_outside(&mut self, p: PathBuf) {
        if !sys::runs(&p) {
            sys::open_external(&p);
            return;
        }
        let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
        self.modal = Some(
            Modal::new(
                format!("Rodar {name}?"),
                "Este tipo de arquivo não abre para leitura: o Windows roda o que está nele. Só siga se você sabe de onde ele veio.",
            )
            .warn()
            .cancel("Cancelar")
            .button("Rodar", Look::Danger, move |_, _| sys::open_external(&p)),
        );
    }

    /// Clicaram num endereço ou num arquivo dentro do terminal.
    pub fn open_link(&mut self, l: &term::Link) {
        if l.web {
            if ["https://", "http://", "mailto:"].iter().any(|p| l.text.starts_with(p)) {
                sys::open_external(&l.text);
            } else if let Some(p) = l.text.strip_prefix("file:///") {
                self.open_place(p);
            }
            return;
        }
        self.open_place(&l.text);
    }

    fn open_place(&mut self, text: &str) {
        let (p, line, col) = term::split_place(text);
        let p = p.replace('/', "\\");
        let p = p.strip_prefix(".\\").unwrap_or(&p);
        let Some(s) = self.now() else { return };
        let near = !guard::far(&s.path.to_string_lossy());
        let mut bases = Vec::new();
        bases.extend(s.terms.get(s.term).map(|t| t.cwd.clone()));
        bases.push(s.path.clone());
        bases.extend(s.repo.as_ref().map(|r| r.place.top.clone()));
        // Nas diferenças do git os caminhos vêm com "a/" ou "b/" na frente.
        let bare = p.strip_prefix("a\\").or_else(|| p.strip_prefix("b\\"));
        let mut all: Vec<PathBuf> = bases.iter().flat_map(|b| [Some(b.join(p)), bare.map(|q| b.join(q))]).flatten().collect();
        // Nem confere se existe: só isso já apresentaria a pessoa ao outro computador.
        if near && all.iter().any(|f| guard::far(&f.to_string_lossy())) {
            all.clear();
            self.info("Esse caminho é de outro computador da rede. Copie e abra pelo Explorador se for isso mesmo");
            return;
        }
        let found = all.into_iter().find(|f| f.exists());
        match found {
            Some(f) if f.is_dir() => sys::open_folder(&f),
            Some(f) => {
                self.open_file(&f, line.map(|l| (l.saturating_sub(1), col.unwrap_or(1).saturating_sub(1))), true);
                self.focus = Focus::Tab;
            }
            None => self.info(format!("Não achei o arquivo {p}")),
        }
    }

    // ---- arquivos ----

    /// Caminho vindo de fora: linha de comando, botão direito do Explorador ou outro Turbo.
    pub fn open_path(&mut self, s: &str) {
        let s = s.trim().trim_matches('"');
        if s.is_empty() {
            return;
        }
        let p = crate::space::clean(Path::new(s));
        if p.is_dir() {
            self.open_project(&p);
        } else if p.is_file() {
            let home = self.spaces.iter().position(|x| p.starts_with(&x.path));
            match home {
                Some(i) => self.show_project(i),
                None => {
                    let dir = p.parent().map(Path::to_owned).unwrap_or_default();
                    let top = crate::git::locate(&dir).ok().flatten().map_or(dir, |g| g.top);
                    self.open_project(&top);
                }
            }
            self.open_file(&p, None, true);
            self.focus = Focus::Tab;
        } else {
            self.bad(format!("Não achei {}", p.display()));
        }
    }

    fn dropped(&mut self, v: Vec<PathBuf>, x: i32, y: i32) {
        let on_term = self.page_now() == Page::Work
            && self.now().is_some_and(|s| s.term_rect.contains(x, y) && (s.term_open || s.tabs.is_empty()) && s.terms.get(s.term).is_some());
        if on_term {
            if let Some(s) = self.now_mut() {
                s.terms[s.term].paste_paths(&v);
            }
            self.focus = Focus::Term;
            return;
        }
        for p in v {
            if p.is_dir() || self.spaces.is_empty() {
                self.open_path(&p.to_string_lossy());
            } else {
                self.open_file(&p, None, true);
                self.focus = Focus::Tab;
            }
        }
    }

    pub fn ask_folder(&mut self) {
        let start = self.set.folders.first().cloned().or_else(|| self.now().and_then(|s| s.path.parent().map(Path::to_owned)));
        if let Some(p) = sys::pick_folder(win::hwnd(), "Escolha a pasta do projeto", start.as_deref()) {
            self.open_project(&p);
        }
    }

    pub fn ask_recycle(&mut self, rel: String) {
        let Some(s) = self.now() else { return };
        let (p, id) = (s.tree.full(&rel), s.id);
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
        // Pen drive e pasta da rede não têm Lixeira.
        let (title, why, yes) = if sys::has_bin(&p) {
            (format!("Mandar {name} para a Lixeira?"), "Dá para trazer de volta pela Lixeira do Windows.", "Mandar para a Lixeira")
        } else {
            (format!("Apagar {name} de vez?"), "Este disco não tem Lixeira: depois de apagado, não dá para trazer de volta.", "Apagar de vez")
        };
        self.modal = Some(Modal::new(title, why).warn().cancel("Cancelar").button(yes, Look::Danger, move |a, _| {
            let q = p.clone();
            a.jobs.run(
                move || sys::recycle(&[q]).map_err(|e| e.message()),
                move |a, r| match r {
                    Ok(()) => {
                        if let Some(s) = a.by_id(id) {
                            s.tabs.retain(|t| t.dirty() || !t.file().is_some_and(|e| e.path.starts_with(&p)));
                            s.tab = s.tab.min(s.tabs.len().saturating_sub(1));
                            s.tree.changed(&[]);
                        }
                    }
                    Err(e) => a.bad(format!("Não consegui mandar para a Lixeira: {e}")),
                },
            );
        }));
    }

    // ---- fechar e lembrar ----

    pub fn ask_close(&mut self) {
        self.leave(false);
    }
    /// Fecha e abre de novo, já na versão nova.
    pub fn ask_reopen(&mut self) {
        self.leave(true);
    }

    fn leave(&mut self, back: bool) {
        // Reabrindo, o que falta salvar volta junto.
        let whose = |s: &Space, t: &Tab| if self.spaces.len() > 1 { format!("{} ({})", t.title(), s.name) } else { t.title() };
        let dirty: Vec<String> = self.spaces.iter().flat_map(|s| s.tabs.iter().filter(|t| !back && t.dirty()).map(|t| whose(s, t))).collect();
        let pids: Vec<u32> = self.spaces.iter().flat_map(|s| &s.terms).filter(|t| t.exited().is_none()).map(|t| t.pid).collect();
        let run = if pids.is_empty() { HashMap::new() } else { term::running(&pids) };
        let mut busy: Vec<String> = Vec::new();
        for s in &self.spaces {
            let names: Vec<String> = s.terms.iter().filter_map(|t| run.get(&t.pid).cloned()).collect();
            if !names.is_empty() {
                busy.push(format!("{} ({})", names.join(", "), s.name));
            }
        }
        let git: Vec<&str> = self.spaces.iter().filter(|s| s.at_work()).map(|s| s.name.as_str()).collect();
        if dirty.is_empty() && busy.is_empty() && git.is_empty() {
            self.quit(back);
            return;
        }
        let mut why = Vec::new();
        if !dirty.is_empty() {
            why.push(format!("Arquivos sem salvar: {}.", crate::space::names(&dirty)));
        }
        if !busy.is_empty() {
            why.push(format!("Rodando nos terminais: {}. Vai ser encerrado.", busy.join("; ")));
        }
        if !git.is_empty() {
            why.push(format!("O git ainda está trabalhando em {}. Se fechar agora, pode parar pela metade.", git.join(", ")));
        }
        let (title, go) = if back { ("Reabrir o Turbo agora?", "Reabrir assim mesmo") } else { ("Fechar o Turbo?", "Fechar assim mesmo") };
        let m = Modal::new(title, why.join("\n")).warn();
        self.modal = Some(if dirty.is_empty() {
            m.cancel("Continuar aqui").button(go, Look::Danger, move |a, _| a.quit(back))
        } else {
            m.cancel("Cancelar").button("Fechar sem salvar", Look::Soft, |a, _| a.quit(false)).button("Salvar e fechar", Look::Primary, |a, _| {
                if a.save_all(None) {
                    a.quit(false);
                }
            })
        });
    }

    fn quit(&mut self, back: bool) {
        self.save_state();
        self.wind_down();
        if back {
            self.keep_drafts();
            let me = std::process::id().to_string();
            let again = || std::env::current_exe().and_then(|exe| std::process::Command::new(exe).args(["--depois-de", &me]).spawn());
            if !self.headless
                && let Err(e) = again()
            {
                update::freeze(false);
                self.bad(format!("Não consegui abrir o Turbo de novo: {e}"));
                return;
            }
        } else {
            self.drop_drafts();
        }
        self.closing = true;
        self.spaces.clear();
        win::destroy();
    }

    /// Antes de sair: termina o que já foi pedido ao git e não deixa a troca de versão pela metade.
    pub fn wind_down(&mut self) {
        // Sem janela ninguém se atualiza, e os testes dividem o mesmo processo.
        if !self.headless {
            update::freeze(true);
        }
        let end = Instant::now() + Duration::from_secs(3);
        for r in self.spaces.iter().filter_map(|s| s.repo.as_ref()) {
            r.settle(end.saturating_duration_since(Instant::now()));
        }
    }

    /// Marca para gravar daqui a pouco, sem gravar a cada clique.
    pub fn remember(&mut self) {
        if self.save_due.is_none() {
            self.save_due = Some(Instant::now() + Duration::from_millis(900));
        }
    }

    pub fn save_state(&mut self) {
        self.note_messages();
        self.save_due = None;
        if let Some(p) = win::placement() {
            self.mem.window = Some(p);
        }
        self.mem.projects = self
            .spaces
            .iter()
            .map(|s| Project {
                path: s.path.clone(),
                files: s.tabs.iter().filter(|t| !t.preview).filter_map(Tab::file).map(|e| e.path.clone()).collect(),
                active: s.tabs[..s.tab.min(s.tabs.len())].iter().filter(|t| !t.preview && matches!(t.body, Body::File(_))).count(),
            })
            .collect();
        self.mem.current = self.cur;
        self.mem.left_open = self.left_open;
        self.mem.panel = match self.panel {
            Panel::Git => "git",
            Panel::Files => "arquivos",
            Panel::Search => "busca",
        }
        .into();
        self.mem.save();
    }

    /// Aperta uma tecla, como se viesse do teclado. Para menus que oferecem o atalho e para os testes.
    pub fn press(&mut self, vk: u16, m: Mods) {
        self.event(Ev::Key(Key { vk, m }));
    }
}

/// Um projeto já aberto nesta janela?
pub fn is_open(a: &App, p: &Path) -> bool {
    a.spaces.iter().any(|s| same(&s.path, p))
}
