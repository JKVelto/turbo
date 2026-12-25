//! Garagem: todos os projetos numa tela só, como a torre de tempos da corrida.
//! Mostra ramo, mudanças, atraso com o GitHub e o último commit de cada um, e busca ou puxa todos juntos.

use crate::app::{App, Focus, Page, is_open};
use crate::font::Font;
use crate::geom::{Rect, with_alpha};
use crate::git::{self, Fail, Fix, Progress, Res, Status};
use crate::github;
use crate::icon;
use crate::pop::{Item, Menu, Modal, Pick, Picker, Query, Toast, Tone};
use crate::settings::Memory;
use crate::space::{clean, same};
use crate::sys;
use crate::ui::{Align, Cursor, Field, Look, MIDDLE, Scroll, Style, Ui, vk};
use crate::win;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sort {
    Repo,
    /// Cópia de trabalho de outro repositório.
    Copy,
    /// Pasta comum, sem git.
    Plain,
}

struct Entry {
    path: PathBuf,
    name: String,
    sort: Sort,
    st: Option<Status>,
    fail: Option<String>,
    last: Option<(i64, String)>,
    /// Está sendo buscado ou puxado agora.
    busy: bool,
}

/// Busca ou puxada em todos os projetos.
struct Batch {
    pull: bool,
    total: usize,
    done: usize,
    since: Instant,
    failed: Vec<String>,
    /// Os que têm coisa sua no caminho e por isso não foram puxados.
    stay: Vec<String>,
    stop: Arc<AtomicBool>,
}

struct Cloning {
    name: String,
    pr: Arc<Progress>,
    since: Instant,
}

#[derive(Default)]
pub struct Garage {
    rows: Vec<Entry>,
    /// Ordem na tela. Só muda quando a leitura termina, para a lista não pular debaixo do mouse.
    order: Vec<usize>,
    f: Field,
    sc: Scroll,
    sel: usize,
    copies: bool,
    plain: bool,
    scanning: bool,
    scanned: Option<Instant>,
    /// Quantas situações ainda estão sendo lidas.
    left: usize,
    batch: Option<Batch>,
    cloning: Option<Cloning>,
}

impl Garage {
    /// Tem algo escrito na busca?
    pub fn typing(&self) -> bool {
        !self.f.is_empty()
    }
    pub fn paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.rows.iter().filter(|r| r.sort == Sort::Repo).map(|r| r.path.clone())
    }

    fn arrange(&mut self, mem: &Memory) {
        let place = |p: &Path, v: &[PathBuf]| v.iter().position(|q| q == p).unwrap_or(usize::MAX);
        let mut o: Vec<usize> = (0..self.rows.len()).collect();
        o.sort_by_cached_key(|&i| {
            let r = &self.rows[i];
            let when = r.last.as_ref().map_or(0, |l| l.0);
            (r.sort as u8, place(&r.path, &mem.pinned), place(&r.path, &mem.recent), -when, r.name.to_lowercase())
        });
        self.order = o;
    }
}

struct Read {
    st: Res<Status>,
    last: Option<(i64, String)>,
}

fn read(p: &Path) -> Read {
    Read { st: git::status_brief(p), last: git::last(p) }
}

// ---- achar os projetos ----

fn sort_of(p: &Path) -> Sort {
    let g = p.join(".git");
    match std::fs::metadata(&g) {
        Ok(m) if m.is_dir() => Sort::Repo,
        // Cópia de trabalho e submódulo têm um arquivo no lugar da pasta.
        Ok(_) => Sort::Copy,
        Err(_) => Sort::Plain,
    }
}

fn hidden(name: &str) -> bool {
    name.starts_with(['.', '$', '_']) || matches!(name, "node_modules" | "System Volume Information")
}

fn children(d: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(d)
        .map(|r| {
            r.filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !hidden(&e.file_name().to_string_lossy()))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

fn scan(folders: &[PathBuf], extra: &[PathBuf]) -> Vec<(PathBuf, Sort)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in folders.iter().flat_map(|f| children(f)).chain(extra.iter().filter(|p| p.is_dir()).cloned()) {
        let p = clean(&p);
        if seen.insert(p.to_string_lossy().to_lowercase()) {
            let s = sort_of(&p);
            out.push((p, s));
        }
    }
    out
}

/// Primeira vez: procura sozinho as pastas que guardam projetos.
/// Vale qualquer pasta com dois ou mais repositórios dentro, nos lugares onde as pessoas costumam pôr.
fn find_folders() -> Vec<PathBuf> {
    let mut tops: Vec<PathBuf> = Vec::new();
    if let Some(h) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        for d in ["", "Documents", "Desktop", "source", "OneDrive\\Documents"] {
            let d = if d.is_empty() { h.clone() } else { h.join(d) };
            tops.extend(children(&d));
            tops.push(d);
        }
    }
    for l in b'C'..=b'Z' {
        let d = PathBuf::from(format!("{}:\\", l as char));
        if sys::is_fixed(&d) {
            tops.extend(children(&d).into_iter().filter(|p| {
                let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                !matches!(n.as_str(), "windows" | "program files" | "program files (x86)" | "programdata" | "users" | "perflogs" | "recovery")
            }));
        }
    }
    let mut out: Vec<(usize, PathBuf)> = tops
        .into_iter()
        .filter_map(|t| {
            let n = children(&t).iter().filter(|c| sort_of(c) == Sort::Repo).count();
            (n >= 2).then(|| (n, clean(&t)))
        })
        .collect();
    out.sort_by_key(|x| std::cmp::Reverse(x.0));
    let mut seen = HashSet::new();
    out.retain(|x| seen.insert(x.1.to_string_lossy().to_lowercase()));
    out.truncate(4);
    out.into_iter().map(|x| x.1).collect()
}

/// Escolhe mais uma pasta de projetos e já procura dentro dela.
pub fn add_folder(a: &mut App) {
    let Some(p) = sys::pick_folder(win::hwnd(), "Pasta onde ficam os projetos", None) else { return };
    let p = clean(&p);
    if !a.set.folders.iter().any(|f| same(f, &p)) {
        a.set.folders.push(p);
        a.set.save();
    }
    rescan(a);
}

pub fn enter(a: &mut App) {
    a.garage.f.set("");
    a.garage.sel = 0;
    a.garage.sc.jump(0.0);
    if a.garage.scanned.is_none_or(|t| t.elapsed() > Duration::from_secs(8)) {
        rescan(a);
    }
}

pub fn rescan(a: &mut App) {
    if a.garage.scanning {
        return;
    }
    a.garage.scanning = true;
    let folders = a.set.folders.clone();
    let mut extra = a.mem.pinned.clone();
    extra.extend(a.mem.recent.iter().cloned());
    extra.extend(a.spaces.iter().map(|s| s.path.clone()));
    let first = folders.is_empty() && !a.headless;
    a.jobs.run(
        move || {
            let folders = if first { find_folders() } else { folders };
            let v = scan(&folders, &extra);
            (folders, v)
        },
        move |a, (folders, v)| {
            a.garage.scanning = false;
            a.garage.scanned = Some(Instant::now());
            if first && !folders.is_empty() {
                a.set.folders = folders;
                a.set.save();
            }
            a.garage_found(v);
        },
    );
}

impl App {
    fn garage_found(&mut self, v: Vec<(PathBuf, Sort)>) {
        let mut old = std::mem::take(&mut self.garage.rows);
        self.garage.rows = v
            .into_iter()
            .map(|(path, sort)| match old.iter().position(|o| o.path == path) {
                Some(i) => {
                    let mut e = old.swap_remove(i);
                    e.sort = sort;
                    e
                }
                None => {
                    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
                    Entry { path, name, sort, st: None, fail: None, last: None, busy: false }
                }
            })
            .collect();
        let mut names: Vec<&str> = self.garage.rows.iter().filter(|r| r.sort == Sort::Repo).map(|r| r.name.as_str()).collect();
        names.sort_unstable();
        for n in names {
            self.mem.paint(n);
        }
        self.remember();
        self.garage.arrange(&self.mem);
        self.garage_read();
    }

    /// Lê a situação de cada um, quatro por vez.
    fn garage_read(&mut self) {
        let g = &self.garage;
        let wanted = |r: &&Entry| r.sort == Sort::Repo || r.sort == Sort::Copy && g.copies;
        self.garage_load(g.order.iter().map(|i| &g.rows[*i]).filter(wanted).map(|r| r.path.clone()).collect());
    }

    fn garage_load(&mut self, list: VecDeque<PathBuf>) {
        if list.is_empty() || self.garage.left > 0 {
            return;
        }
        self.garage.left = list.len();
        let n = list.len().min(4);
        let q = Arc::new(Mutex::new(list));
        for _ in 0..n {
            let (q, jobs) = (q.clone(), self.jobs.clone());
            self.jobs.run(
                move || {
                    while let Some(p) = q.lock().ok().and_then(|mut q| q.pop_front()) {
                        let r = read(&p);
                        jobs.send(Box::new(move |a: &mut App| {
                            a.garage_got(&p, r);
                            a.garage.left = a.garage.left.saturating_sub(1);
                            if a.garage.left == 0 {
                                a.garage.arrange(&a.mem);
                            }
                        }));
                    }
                },
                |_, ()| {},
            );
        }
    }

    fn garage_got(&mut self, p: &Path, r: Read) {
        let Some(e) = self.garage.rows.iter_mut().find(|e| e.path == p) else { return };
        match r.st {
            Ok(s) => {
                e.st = Some(s);
                e.fail = None;
            }
            Err(f) => e.fail = Some(f.title),
        }
        if r.last.is_some() {
            e.last = r.last;
        }
        // Se o projeto também está aberto numa aba, ela se atualiza junto.
        if let Some(id) = self.spaces.iter().find(|s| s.path == p).map(|s| s.id) {
            self.refresh(id);
        }
    }
}

// ---- buscar e puxar todos ----

pub fn fetch_all(a: &mut App) {
    let v = a
        .garage
        .order
        .iter()
        .map(|i| &a.garage.rows[*i])
        .filter(|r| r.sort == Sort::Repo && r.st.as_ref().is_some_and(|s| s.upstream.is_some()))
        .map(|r| r.path.clone())
        .collect();
    start(a, v, Vec::new(), false);
}

/// Só dá para puxar sem perguntar quando não há nada próprio no caminho.
fn easy(s: &Status) -> bool {
    s.behind > 0 && s.ahead == 0 && s.midway.is_none() && !s.gone && s.files.iter().all(|f| f.kind == git::Kind::Untracked)
}

fn pull_all(a: &mut App) {
    let g = &a.garage;
    let late: Vec<&Entry> = g.order.iter().map(|i| &g.rows[*i]).filter(|r| r.sort == Sort::Repo && r.st.as_ref().is_some_and(|s| s.behind > 0)).collect();
    let v: Vec<PathBuf> = late.iter().filter(|r| r.st.as_ref().is_some_and(easy)).map(|r| r.path.clone()).collect();
    let stay: Vec<String> = late.iter().filter(|r| !r.st.as_ref().is_some_and(easy)).map(|r| r.name.clone()).collect();
    if v.is_empty() {
        if stay.is_empty() {
            a.info("Todos já estão em dia com o que foi conferido. Use \"Conferir todos\" para olhar o GitHub de novo");
        } else {
            a.toast(Toast::new(Tone::Info, "Nenhum pôde ser puxado sozinho").detail(left_out(&stay)));
        }
        return;
    }
    start(a, v, stay, true);
}

/// Explica quem ficou sem puxar e o que fazer com eles.
fn left_out(v: &[String]) -> String {
    let more = if v.len() > 6 { format!(" e mais {}", v.len() - 6) } else { String::new() };
    let names = v[..v.len().min(6)].join(", ");
    if v.len() == 1 {
        format!("{names} tem mudanças ou commits seus no caminho. Abra e puxe por lá")
    } else {
        format!("Têm mudanças ou commits seus no caminho, então abra e puxe um por um: {names}{more}")
    }
}

fn start(a: &mut App, v: Vec<PathBuf>, stay: Vec<String>, pull: bool) {
    if v.is_empty() || a.garage.batch.is_some() {
        return;
    }
    a.toasts.retain(|t| !t.title.starts_with("Conferi "));
    let stop = Arc::new(AtomicBool::new(false));
    a.garage.batch = Some(Batch { pull, total: v.len(), done: 0, since: Instant::now(), failed: Vec::new(), stay, stop: stop.clone() });
    let n = v.len().min(4);
    let q = Arc::new(Mutex::new(VecDeque::from(v)));
    for _ in 0..n {
        let (q, jobs, stop) = (q.clone(), a.jobs.clone(), stop.clone());
        a.jobs.run(
            move || {
                while let Some(p) = q.lock().ok().and_then(|mut q| q.pop_front()) {
                    if stop.load(Ordering::Acquire) {
                        jobs.send(Box::new(|a: &mut App| a.garage_step(None, None)));
                        continue;
                    }
                    let mine = p.clone();
                    jobs.send(Box::new(move |a: &mut App| {
                        if let Some(e) = a.garage.rows.iter_mut().find(|e| e.path == mine) {
                            e.busy = true;
                        }
                    }));
                    let pr = Arc::new(Progress::default());
                    let out = if pull { git::pull_forward(&p, &pr) } else { git::fetch_folder(&p, &pr) };
                    let r = read(&p);
                    jobs.send(Box::new(move |a: &mut App| a.garage_step(Some((p, r)), out.err())));
                }
            },
            |_, ()| {},
        );
    }
}

impl App {
    fn garage_step(&mut self, got: Option<(PathBuf, Read)>, fail: Option<Fail>) {
        let mut name = String::new();
        let mut path = PathBuf::new();
        if let Some((p, r)) = got {
            if let Some(e) = self.garage.rows.iter_mut().find(|e| e.path == p) {
                e.busy = false;
                name.clone_from(&e.name);
            }
            self.garage_got(&p, r);
            path = p;
        }
        let Some(b) = &mut self.garage.batch else { return };
        b.done += 1;
        if let Some(f) = fail {
            if b.total == 1 {
                self.garage.batch = None;
                self.toast(
                    Toast::new(Tone::Bad, format!("{name}: {}", f.title)).detail(f.detail).raw(f.raw).action("Abrir o projeto", move |a| a.open_project(&path)),
                );
                return;
            }
            b.failed.push(format!("{name}: {}", f.title));
        }
        if b.done < b.total {
            return;
        }
        let Some(b) = self.garage.batch.take() else { return };
        let good = b.total - b.failed.len();
        let late = self.garage.rows.iter().filter(|r| r.sort == Sort::Repo && r.st.as_ref().is_some_and(|s| s.behind > 0)).count();
        let title = if b.stop.load(Ordering::Acquire) {
            "Parei no meio".to_owned()
        } else if b.pull {
            count(good, "projeto puxado", "projetos puxados")
        } else if late > 0 {
            format!("Conferi {}: {} para puxar", count(good, "projeto", "projetos"), count(late, "tem novidade", "têm novidade"))
        } else {
            format!("Conferi {}: tudo em dia", count(good, "projeto", "projetos"))
        };
        let bad = b.failed.len();
        let mut t = Toast::new(if bad > 0 && good == 0 { Tone::Bad } else { Tone::Good }, title);
        if bad > 0 {
            t = t.detail(format!("Não deu em {}\n{}", count(bad, "projeto", "projetos"), b.failed.join("\n")));
        } else if !b.stay.is_empty() {
            t = t.detail(left_out(&b.stay));
        } else if !b.pull && late > 0 {
            t = t.action("Puxar todos", pull_all);
        }
        self.toast(t);
    }

    // ---- clonar ----

    /// Onde os projetos novos ficam. Pergunta se ainda não há pasta de projetos.
    fn home_folder(&mut self) -> Option<PathBuf> {
        if let Some(f) = self.set.folders.iter().find(|f| f.is_dir()) {
            return Some(f.clone());
        }
        let p = sys::pick_folder(win::hwnd(), "Em que pasta ficam os seus projetos?", None)?;
        self.set.folders.push(p.clone());
        self.set.save();
        Some(p)
    }

    pub fn clone_repo(&mut self, url: &str, name: &str) {
        if self.garage.cloning.is_some() {
            self.info("Espere o outro clone terminar");
            return;
        }
        let Some(home) = self.home_folder() else { return };
        let dir = home.join(name);
        if dir.exists() {
            if sort_of(&dir) == Sort::Plain {
                self.bad(format!("Já existe uma pasta {} e ela não é um projeto do Git", dir.display()));
            } else {
                self.info(format!("{name} já estava no computador"));
                self.open_project(&dir);
            }
            return;
        }
        let pr = Arc::new(Progress::default());
        self.garage.cloning = Some(Cloning { name: name.to_owned(), pr: pr.clone(), since: Instant::now() });
        self.page = Page::Garage;
        self.focus = Focus::Garage;
        let (url, d) = (url.to_owned(), dir.clone());
        self.jobs.run(
            move || git::clone(&url, &d, &pr),
            move |a, r| {
                a.garage.cloning = None;
                match r {
                    Ok(()) => {
                        a.open_project(&dir);
                        a.good("Projeto clonado e aberto");
                        a.garage.scanned = None;
                    }
                    Err(e) => a.fail(e),
                }
            },
        );
    }

    /// Cria o repositório no GitHub e envia o que já está em commits.
    pub fn publish_repo(&mut self) {
        let Some(s) = self.now() else { return };
        let Some(r) = &s.repo else {
            self.info("Primeiro comece a usar o Git nesta pasta, pelo painel do Git");
            return;
        };
        if r.st.empty {
            self.info("Faça o primeiro commit antes de publicar");
            return;
        }
        let name = hub_name(&s.name);
        self.modal = Some(
            Modal::new(
                "Publicar no GitHub",
                "Cria o repositório na sua conta e envia os commits. Público, qualquer pessoa vê o código. Privado, só você e quem você convidar.",
            )
            .field(&name, "Nome do repositório")
            .cancel("Cancelar")
            .button("Público", Look::Soft, |a, s| a.publish_as(s, false))
            .button("Privado", Look::Primary, |a, s| a.publish_as(s, true)),
        );
    }

    fn publish_as(&mut self, name: &str, private: bool) {
        let Some(id) = self.now().map(|s| s.id) else { return };
        let name = hub_name(name);
        self.net(
            id,
            "Publicar",
            false,
            move |p, pr| {
                let r = github::create(&name, private).map_err(hub_fail)?;
                git::add_remote(p, &r.clone)?;
                let st = git::status_brief(&p.top)?;
                git::push(p, pr, &st, false)
            },
            move |a| {
                a.probe(id);
                a.toast(
                    Toast::new(Tone::Good, if private { "Publicado no GitHub, só para você" } else { "Publicado no GitHub, aberto para todos" })
                        .action("Abrir no GitHub", App::open_web),
                );
            },
        );
    }
}

/// O GitHub só aceita letras sem acento, números, ponto, traço e sublinhado.
fn hub_name(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        let f = crate::pop::fold(c);
        let c = if f.is_ascii() && c.is_uppercase() { f.to_ascii_uppercase() } else { f };
        let c = if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '-' };
        if c != '-' || !out.ends_with('-') {
            out.push(c);
        }
    }
    out.trim_matches('-').to_owned()
}

fn hub_fail(s: String) -> Fail {
    let mut f = Fail::new(s);
    if f.title.contains("login") || f.title.contains("entrar") {
        f.fix = Fix::Login;
    }
    f
}

pub fn pick_clone(a: &mut App) {
    let mut k = Picker::new(Pick::Other, "Procure nos seus repositórios, ou cole um endereço", Vec::new());
    k.tall = true;
    k.loading = true;
    k.empty = "Nenhum repositório seu com esse nome. Também vale colar o endereço de qualquer projeto".into();
    k.from_text = Some(std::rc::Rc::new(|s: &str| {
        let (url, name) = github::read_address(s)?;
        let sub = url.clone();
        Some(Item::new(format!("Clonar {name}"), move |a| a.clone_repo(&url, &name)).icon(icon::I_CLOUD_DOWNLOAD).sub(sub))
    }));
    a.picker = Some(k);
    a.jobs.run(github::repos, |a, v| {
        let Some(k) = a.picker.as_mut().filter(|k| k.kind == Pick::Other && k.loading) else { return };
        match v {
            Ok(v) => {
                let now = git::now();
                let items = v
                    .into_iter()
                    .map(|r| {
                        let (url, name) = (r.clone, r.name);
                        Item::new(r.full, move |a| a.clone_repo(&url, &name))
                            .icon(if r.private { icon::I_LOCK } else { icon::I_GLOBE })
                            .sub(if r.about.is_empty() { if r.private { "privado".into() } else { "público".to_owned() } } else { r.about })
                            .right(git::ago(r.pushed, now))
                    })
                    .collect();
                k.set_items(items);
            }
            Err(e) => {
                k.loading = false;
                k.empty = format!("{e}. Você ainda pode colar o endereço do projeto aqui");
            }
        }
    });
}

pub fn ask_new(a: &mut App) {
    a.modal = Some(Modal::new("Projeto novo", "Cria a pasta, já com o Git ligado, e abre aqui.").field("", "Nome do projeto").cancel("Cancelar").button(
        "Criar",
        Look::Primary,
        |a, s| {
            let name: String = s.chars().filter(|c| !"\\/:*?\"<>|".contains(*c) && !c.is_control()).collect();
            let name = name.trim().trim_end_matches('.').to_owned();
            if name.is_empty() {
                return;
            }
            let Some(home) = a.home_folder() else { return };
            let dir = home.join(&name);
            if dir.exists() {
                a.info("Essa pasta já existia, então só abri");
                a.open_project(&dir);
                return;
            }
            if let Err(e) = std::fs::create_dir_all(&dir) {
                a.bad(format!("Não consegui criar a pasta {}: {e}", dir.display()));
                return;
            }
            let d = dir.clone();
            a.jobs.run(
                move || git::init(&d),
                move |a, r| {
                    if let Err(e) = r {
                        a.fail(e);
                    }
                    a.garage.scanned = None;
                    a.open_project(&dir);
                },
            );
        },
    ));
}

// ---- desenho ----

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

struct Cols {
    name: Rect,
    branch: Rect,
    changes: Rect,
    sync: Rect,
    last: Rect,
}

fn cols(ui: &Ui, r: Rect) -> Cols {
    let mut b = r;
    b.cut_left(ui.s(58));
    b.cut_right(ui.s(12));
    let name = b.cut_left((b.w * 30 / 100).clamp(ui.s(150), ui.s(360)));
    let branch = b.cut_left(if r.w > ui.s(620) { (b.w * 26 / 100).min(ui.s(220)) } else { 0 });
    let changes = b.cut_left(ui.s(96));
    let sync = b.cut_left(ui.s(110));
    Cols { name, branch, changes, sync, last: b }
}

pub fn draw(a: &mut App, r: Rect, focused: bool) {
    let App { ui, acts, garage: g, mem, spaces, cur, set, .. } = a;
    let t = ui.t.clone();
    ui.g.rect(r, t.paper);
    let w = r.w.min(ui.s(1240)) - ui.s(48);
    let mut p = Rect::new(r.x + (r.w - w) / 2, r.y, w, r.h);
    p.cut_top(ui.s(20));

    // Alto da tela: nome, resumo e as ações que valem para todos.
    let mut head = p.cut_top(ui.s(44));
    let lg = head.cut_left(ui.s(34)).centered(ui.s(34), ui.s(34));
    ui.g.icon(lg.x, lg.y, lg.w, icon::I_TURBO, t.brand);
    head.cut_left(ui.s(12));
    let repos: Vec<&Entry> = g.rows.iter().filter(|e| e.sort == Sort::Repo).collect();
    let with = |f: fn(&Status) -> bool| repos.iter().filter(|e| e.st.as_ref().is_some_and(f)).count();
    let (dirty, late, ahead) = (with(|s| !s.files.is_empty()), with(|s| s.behind > 0), with(|s| s.ahead > 0));

    let can = g.batch.is_none() && !repos.is_empty();
    let mut btn = |ui: &mut Ui, label: &str, i, look, on, tip: &str| {
        let w = ui.button_w(label, true, 14.0) + ui.s(8);
        let b = head.cut_right(w).centered(w, ui.s(30));
        head.cut_right(ui.s(8));
        ui.tip(b, tip, "");
        ui.button(b, label, Some(i), look, on)
    };
    if btn(ui, "Abrir pasta", icon::I_FOLDER_OPEN, Look::Soft, true, "Abrir qualquer pasta do computador (Ctrl+O)") {
        acts.add(App::ask_folder);
    }
    if btn(ui, "Clonar", icon::I_CLOUD_DOWNLOAD, Look::Soft, true, "Trazer um projeto do GitHub para o computador") {
        acts.add(pick_clone);
    }
    if btn(ui, "Novo", icon::I_FOLDER_PLUS, Look::Soft, true, "Criar um projeto do zero") {
        acts.add(ask_new);
    }
    if btn(
        ui,
        "Puxar todos",
        icon::I_ARROW_DOWN_TO_LINE,
        if with(easy) > 0 { Look::Primary } else { Look::Soft },
        can && late > 0,
        "Pull em todos que têm novidade e nenhuma mudança sua no caminho",
    ) {
        acts.add(pull_all);
    }
    if btn(ui, "Conferir todos", icon::I_REFRESH_CW, Look::Soft, can, "Fetch em todos: vê o que há de novo no GitHub, sem mexer em nada (F5)") {
        acts.add(fetch_all);
    }
    let st = Style { size: 20.0, ..ui.bold(t.text) };
    ui.text_in(Rect { h: ui.s(26), ..head }, "Garagem", st, Align::Left);
    let mut line = vec![count(repos.len(), "projeto", "projetos")];
    if dirty > 0 {
        line.push(format!("{dirty} com mudanças"));
    }
    if late > 0 {
        line.push(format!("{late} para puxar"));
    }
    if ahead > 0 {
        line.push(format!("{ahead} para enviar"));
    }
    let sum = match (repos.is_empty(), g.scanning) {
        (true, true) => "Procurando seus projetos…".to_owned(),
        (true, false) => "Nenhum projeto ainda".to_owned(),
        _ => line.join(", "),
    };
    let st = ui.st(t.muted);
    ui.text_in(Rect { y: head.y + ui.s(25), h: ui.s(20), ..head }, &sum, st, Align::Left);
    drop(repos);
    p.cut_top(ui.s(14));

    // Andamento: luzes da largada e quantos já foram.
    if let Some(b) = &g.batch {
        let bar = p.cut_top(ui.s(38));
        let label = format!("{} {} de {}", if b.pull { "Puxando" } else { "Conferindo no GitHub" }, (b.done + 1).min(b.total), b.total);
        if progress(ui, bar, &label, Some((b.done * 100 / b.total) as u32), b.since) {
            b.stop.store(true, Ordering::Release);
        }
        p.cut_top(ui.s(8));
    }
    if let Some(c) = &g.cloning {
        let bar = p.cut_top(ui.s(38));
        let pct = c.pr.pct.load(Ordering::Acquire).checked_sub(1);
        let phase = c.pr.phase.lock().map(|p| p.clone()).unwrap_or_default();
        let label = match pct {
            Some(p) => format!("Clonando {}: {} {p}%", c.name, phase.to_lowercase()),
            None => format!("Clonando {}…", c.name),
        };
        if progress(ui, bar, &label, pct, c.since) {
            let pr = c.pr.clone();
            std::thread::spawn(move || pr.cancel());
        }
        p.cut_top(ui.s(8));
    }

    let foot = p.cut_bottom(ui.s(44));
    footer(ui, acts, g, foot);
    let shown = visible(g);
    let n = shown.len();
    let fresh = set.folders.is_empty();
    if n == 0 && !g.typing() && (fresh || !g.scanning && g.scanned.is_some()) {
        start_here(ui, acts, p, fresh, g.scanning);
        return;
    }

    // Busca.
    let fb = p.cut_top(ui.s(34));
    ui.g.round_border(fb, ui.s(5), t.panel, if focused { t.accent } else { t.border }, 1);
    let mut c = fb.inset(ui.s(10), ui.s(4));
    ui.icon(c.cut_left(ui.s(16)), icon::I_SEARCH, 14, t.muted);
    c.cut_left(ui.s(8));
    if g.left > 0 || g.scanning {
        ui.spinner(c.cut_right(ui.s(18)), t.faint);
    }
    if focused && g.typing() && ui.inp.plain(vk::ESC) {
        g.f.set("");
    }
    let before = g.f.text().to_owned();
    let mut moved = false;
    if focused && n > 0 {
        let was = g.sel.min(n - 1);
        g.sel = if ui.inp.plain(vk::DOWN) {
            (was + 1).min(n - 1)
        } else if ui.inp.plain(vk::UP) {
            was.saturating_sub(1)
        } else if ui.inp.plain(vk::PGDN) {
            (was + 10).min(n - 1)
        } else if ui.inp.plain(vk::PGUP) {
            was.saturating_sub(10)
        } else {
            was
        };
        moved = g.sel != was;
        if ui.inp.plain(vk::ENTER) {
            let q = g.rows[shown[g.sel]].path.clone();
            acts.add(move |a| a.open_project(&q));
        }
    }
    if ui.field(c, &mut g.f, focused, "Procurar projeto, ramo ou pasta", 14.0) {
        acts.add(|a| a.focus = Focus::Garage);
    }
    if g.f.text() != before {
        g.sel = 0;
        g.sc.jump(0.0);
        ui.again = true;
    }
    p.cut_top(ui.s(10));

    // Cabeçalho da tabela.
    let hd = p.cut_top(ui.s(26));
    let c = cols(ui, hd);
    let sm = ui.small(t.faint);
    for (r, s) in [(c.name, "Projeto"), (c.branch, "Ramo"), (c.changes, "Mudanças"), (c.sync, "GitHub"), (c.last, "Último commit")] {
        if r.w > ui.s(40) {
            ui.text_in(r, s, sm, Align::Left);
        }
    }
    ui.g.rect(Rect::new(p.x, hd.bottom() - 1, p.w, 1), t.border);

    let rh = ui.s(38);
    g.sel = g.sel.min(n.saturating_sub(1));
    let content = n as i32 * rh;
    if moved {
        g.sc.reveal((g.sel as i32 * rh) as f32, ((g.sel as i32 + 1) * rh) as f32, p.h as f32);
    }
    let off = ui.scroll(&mut g.sc, p, content);
    ui.g.push_clip(p);
    if n == 0 {
        let msg = if g.scanning || g.scanned.is_none() { "Procurando…" } else { "Nenhum projeto com esse nome" };
        let st = ui.st(t.muted);
        ui.text_in(Rect { h: ui.s(80).min(p.h), ..p }, msg, st, Align::Center);
    }
    let now = git::now();
    let open_now = spaces.get(*cur).map(|s| s.path.clone());
    let mut unread = VecDeque::new();
    for (k, &i) in shown.iter().enumerate().skip((off / rh) as usize).take((p.h / rh) as usize + 2) {
        let b = Rect::new(p.x, p.y + k as i32 * rh - off, p.w, rh);
        let e = &g.rows[i];
        if e.sort == Sort::Copy && e.st.is_none() && e.fail.is_none() {
            unread.push_back(e.path.clone());
        }
        let over = ui.over(b) && p.contains(ui.inp.mx, ui.inp.my);
        let sel = g.sel == k;
        if over {
            ui.g.round(b, ui.s(4), t.hover);
            ui.cursor = Cursor::Hand;
        } else if sel && focused {
            ui.g.round_border(b, ui.s(4), t.picked, t.picked_border, 1);
        } else if k % 2 == 1 {
            ui.g.rect(b, with_alpha(t.text, 7));
        }
        let hit = row(ui, acts, mem, e, b, k, now, over, spaces.iter().any(|s| s.path == e.path), open_now.as_ref() == Some(&e.path));
        if hit {
            continue;
        }
        if over && ui.clicked(b) {
            let q = e.path.clone();
            acts.add(move |a| a.open_project(&q));
        }
        if over && ui.inp.pressed[MIDDLE] {
            // Abre sem sair da Garagem, para juntar vários de uma vez.
            let q = e.path.clone();
            acts.add(move |a| {
                let was = is_open(a, &q);
                a.open_project(&q);
                a.page = Page::Garage;
                a.focus = Focus::Garage;
                if !was {
                    a.info("Projeto aberto em uma aba");
                }
            });
        }
        if over && ui.right_clicked(b) {
            let (x, y) = (ui.inp.mx, ui.inp.my);
            let (q, sort) = (e.path.clone(), e.sort);
            acts.add(move |a| a.row_menu(x, y, q, sort));
        }
    }
    ui.g.pop_clip();
    ui.scrollbar(0x0062_0001, &mut g.sc, p, content);
    // Cópias que só a busca trouxe para a tela ainda não foram lidas.
    if g.left == 0 && !unread.is_empty() {
        acts.add(move |a| a.garage_load(unread));
    }
}

/// Primeira vez, ou nenhuma pasta com Git: mostra por onde começar.
fn start_here(ui: &mut Ui, acts: &mut crate::pop::Acts, r: Rect, fresh: bool, looking: bool) {
    let t = ui.t.clone();
    if looking {
        ui.spinner(r.centered(ui.s(24), ui.s(24)), t.muted);
        return;
    }
    let (title, body) = if fresh {
        ("Onde ficam os seus projetos?", "Escolha a pasta que guarda todos eles. Cada um aparece aqui com o que mudou e o que há de novo no GitHub.")
    } else {
        ("Nenhum projeto com Git por aqui", "Escolha outra pasta, ou use os botões ali em cima para trazer um do GitHub ou criar do zero.")
    };
    let w = r.w.min(ui.s(440));
    let st = ui.st(t.muted);
    let lines = ui.wrap(body, st, w);
    let h = ui.s(32 + 12 + 28 + 6 + 18 + 34) + lines.len() as i32 * ui.s(21);
    let mut c = r.centered(w, h);
    c.y -= ui.s(24);
    ui.icon(c.cut_top(ui.s(32)), icon::I_FOLDER_SEARCH, 30, t.faint);
    c.cut_top(ui.s(12));
    let big = Style { size: 18.0, ..ui.bold(t.text) };
    ui.text_in(c.cut_top(ui.s(28)), title, big, Align::Center);
    c.cut_top(ui.s(6));
    for l in &lines {
        ui.text_in(c.cut_top(ui.s(21)), l, st, Align::Center);
    }
    c.cut_top(ui.s(18));
    let label = "Escolher a pasta";
    let w = ui.button_w(label, true, 14.0) + ui.s(16);
    if ui.button(c.cut_top(ui.s(34)).centered(w, ui.s(34)), label, Some(icon::I_FOLDER_OPEN), Look::Primary, true) {
        acts.add(add_folder);
    }
}

/// Rodapé: o que fica escondido para não poluir.
fn footer(ui: &mut Ui, acts: &mut crate::pop::Acts, g: &mut Garage, foot: Rect) {
    let of = |s: Sort| g.rows.iter().filter(|e| e.sort == s).count();
    let (nc, np) = (of(Sort::Copy), of(Sort::Plain));
    let mut f = foot.inset(0, ui.s(8));
    for (n, on, one, many, k) in [(nc, g.copies, "cópia de trabalho", "cópias de trabalho", 0), (np, g.plain, "pasta sem Git", "pastas sem Git", 1)] {
        if n == 0 {
            continue;
        }
        let label = format!("{} {}", if on { "Esconder" } else { "Mostrar" }, count(n, one, many));
        let w = ui.button_w(&label, true, 12.0) + ui.s(8);
        let b = f.cut_left(w).centered(w, ui.s(24));
        f.cut_left(ui.s(6));
        if ui.button(b, &label, Some(if on { icon::I_CHEVRON_DOWN } else { icon::I_CHEVRON_RIGHT }), Look::Ghost, true) {
            if k == 0 {
                g.copies = !on;
                acts.add(App::garage_read);
            } else {
                g.plain = !on;
            }
        }
    }
    let label = "Pastas de projetos";
    let w = ui.button_w(label, true, 12.0) + ui.s(8);
    if ui.button(f.cut_right(w).centered(w, ui.s(24)), label, Some(icon::I_SETTINGS), Look::Ghost, true) {
        acts.add(crate::prefs::enter);
    }
}

fn progress(ui: &mut Ui, r: Rect, label: &str, pct: Option<u32>, since: Instant) -> bool {
    let t = ui.t.clone();
    ui.g.round_border(r, ui.s(5), t.panel, t.border, 1);
    let mut c = r.inset(ui.s(12), 0);
    let w = ui.lights(c.x, c.cy(), pct, since);
    c.cut_left(w + ui.s(12));
    let bw = ui.button_w("Parar", false, 12.0) + ui.s(6);
    let hit = ui.button(c.cut_right(bw).centered(bw, ui.s(24)), "Parar", None, Look::Ghost, true);
    let st = ui.st(t.text);
    ui.text_in(c, label, st, Align::Left);
    hit
}

/// Linhas que passam pela busca e pelos filtros, na ordem.
fn visible(g: &Garage) -> Vec<usize> {
    let q = Query::new(g.f.text());
    let typing = g.typing();
    g.order
        .iter()
        .copied()
        .filter(|&i| {
            let e = &g.rows[i];
            if !typing {
                return match e.sort {
                    Sort::Repo => true,
                    Sort::Copy => g.copies,
                    Sort::Plain => g.plain,
                };
            }
            let b = e.st.as_ref().and_then(|s| s.branch.clone()).unwrap_or_default();
            q.score(&format!("{} {b}", e.name)).is_some_and(|x| x.0 > 60)
        })
        .collect()
}

/// Uma linha da torre. Devolve `true` se o clique foi num botão dela.
#[allow(clippy::too_many_arguments)]
fn row(ui: &mut Ui, acts: &mut crate::pop::Acts, mem: &Memory, e: &Entry, b: Rect, k: usize, now: i64, over: bool, open: bool, current: bool) -> bool {
    let t = ui.t.clone();
    let c = cols(ui, b);
    let tint = t.tint(mem.tint(&e.name));
    // Posição, como na transmissão.
    let mono = Style { font: Font::Mono, size: 12.0, color: t.faint };
    ui.text_in(Rect::new(b.x, b.y, ui.s(32), b.h), &(k + 1).to_string(), mono, Align::Right);
    let bar = ui.s(18);
    ui.g.round(Rect::new(b.x + ui.s(42), b.cy() - bar / 2, ui.s(4), bar), ui.s(1), if e.sort == Sort::Repo { tint } else { with_alpha(tint, 90) });

    // Botões à direita só quando o mouse está na linha.
    let mut hit = false;
    let mut last = c.last;
    if over {
        let pinned = mem.pinned.contains(&e.path);
        let mut x = b;
        x.cut_right(ui.s(6));
        let late = e.st.as_ref().is_some_and(|s| s.behind > 0);
        let online = e.st.as_ref().is_some_and(|s| s.upstream.is_some());
        for (i, tip, on, what) in [
            (icon::I_ELLIPSIS, "Mais", true, 0),
            (icon::I_FOLDER_SEARCH, "Mostrar no Explorador", true, 1),
            (if pinned { icon::I_STAR } else { icon::I_PIN }, if pinned { "Tirar do alto" } else { "Fixar no alto" }, true, 2),
            (
                if late { icon::I_ARROW_DOWN_TO_LINE } else { icon::I_REFRESH_CW },
                if late { "Pull: puxar" } else { "Fetch: conferir novidades" },
                online && !e.busy,
                3,
            ),
        ] {
            if !on {
                continue;
            }
            let q = x.cut_right(ui.s(28)).centered(ui.s(26), ui.s(26));
            hit |= ui.over(q);
            if ui.icon_btn(q, i, what == 2 && pinned, tip, "") {
                let p = e.path.clone();
                let sort = e.sort;
                let (mx, my) = (q.right(), q.bottom() + 2);
                acts.add(move |a| match what {
                    0 => a.row_menu(mx, my, p, sort),
                    1 => sys::open_external(&p),
                    2 => a.pin(p),
                    _ => start(a, vec![p], Vec::new(), late),
                });
            }
        }
        last.w = (x.right() - ui.s(8) - last.x).max(0);
    }

    let mut n = c.name;
    n.w -= ui.s(12);
    if open {
        // Já aberto numa aba.
        let d = n.cut_right(ui.s(10));
        ui.g.disc(d.cx() as f32, d.cy() as f32, 2.6 * ui.k, if current { t.accent } else { t.faint });
    }
    let st = if e.sort == Sort::Repo { ui.bold(t.text) } else { ui.st(t.muted) };
    let w = ui.text_in(n, &e.name, st, Align::Left);
    n.cut_left(w + ui.s(8));
    if mem.pinned.contains(&e.path) && !over {
        ui.icon(n.cut_left(ui.s(12)), icon::I_PIN, 11, t.faint);
    }

    let st = ui.st(t.muted);
    if let Some(f) = &e.fail {
        let r = Rect { w: last.right() - c.branch.x, ..c.branch };
        let st = ui.st(t.faint);
        ui.text_in(r, f, st, Align::Left);
        return hit;
    }
    if let Some(s) = &e.st {
        if c.branch.w > ui.s(40) {
            let mut r = c.branch;
            r.w -= ui.s(14);
            let name = s.branch.clone().unwrap_or_else(|| "fora de um ramo".into());
            ui.icon(r.cut_left(ui.s(14)), icon::I_GIT_BRANCH, 12, t.faint);
            r.cut_left(ui.s(5));
            ui.text_in(r, &name, st, Align::Left);
        }
        let files = s.files.len();
        if s.conflicts() > 0 {
            let st = ui.st(t.conflict);
            ui.text_in(c.changes, "conflito", st, Align::Left);
        } else if files > 0 {
            let mut r = c.changes;
            ui.g.disc((r.x + ui.s(4)) as f32, r.cy() as f32, 3.0 * ui.k, t.modified);
            r.cut_left(ui.s(13));
            let st = ui.st(t.text);
            ui.text_in(r, &files.to_string(), st, Align::Left);
        }
        let mut r = c.sync;
        if e.busy {
            ui.spinner(r.cut_left(ui.s(18)), t.accent);
        } else if s.upstream.is_none() || s.gone {
            let st = ui.st(t.faint);
            ui.text_in(r, if s.empty { "sem commits" } else { "só aqui" }, st, Align::Left);
        } else if s.behind == 0 && s.ahead == 0 {
            ui.icon(r.cut_left(ui.s(14)), icon::I_CHECK, 13, with_alpha(t.ok, 170));
        } else {
            for (n, i, col) in [(s.behind, icon::I_ARROW_DOWN, t.accent), (s.ahead, icon::I_ARROW_UP, t.added)] {
                if n > 0 {
                    ui.icon(r.cut_left(ui.s(13)), i, 13, col);
                    r.cut_left(ui.s(2));
                    let st = ui.st(t.text);
                    let w = ui.text_in(r, &n.to_string(), st, Align::Left);
                    r.cut_left(w + ui.s(8));
                }
            }
        }
    }
    if let Some((when, subject)) = &e.last {
        let ago = git::ago(*when, now);
        let st = ui.st(if now - when < 86_400 { t.text } else { t.muted });
        let w = ui.text_in(Rect { w: last.w.min(ui.s(92)), ..last }, &ago, st, Align::Left).max(ui.s(84));
        last.cut_left(w + ui.s(10));
        if last.w > ui.s(60) {
            let st = ui.st(t.faint);
            ui.text_in(last, subject, st, Align::Left);
        }
    } else if e.sort == Sort::Plain {
        let st = ui.st(t.faint);
        ui.text_in(last, "sem Git", st, Align::Left);
    }
    hit
}

impl App {
    fn pin(&mut self, p: PathBuf) {
        if self.mem.pinned.contains(&p) {
            self.mem.pinned.retain(|q| *q != p);
        } else {
            self.mem.pinned.push(p);
        }
        self.garage.arrange(&self.mem);
        self.remember();
    }

    fn row_menu(&mut self, x: i32, y: i32, p: PathBuf, sort: Sort) {
        let pinned = self.mem.pinned.contains(&p);
        let known = self.mem.recent.contains(&p) && !self.set.folders.iter().any(|f| p.parent().is_some_and(|d| same(d, f)));
        let (a1, a2, a3, a4, a5, a6) = (p.clone(), p.clone(), p.clone(), p.clone(), p.clone(), p.clone());
        let mut m = Menu::new(x, y)
            .item("Abrir", "Enter", icon::I_FOLDER_OPEN, move |a| a.open_project(&a1))
            .item("Abrir com um terminal novo", "", icon::I_SQUARE_TERMINAL, move |a| {
                a.open_project(&a2);
                a.new_terminal(None, None, None);
            })
            .sep();
        if sort != Sort::Plain {
            m = m
                .item("Fetch: conferir novidades", "", icon::I_REFRESH_CW, move |a| start(a, vec![a3], Vec::new(), false))
                .item("Pull: puxar, se der para avançar direto", "", icon::I_ARROW_DOWN_TO_LINE, move |a| start(a, vec![a4], Vec::new(), true))
                .sep();
        }
        m = m
            .item(if pinned { "Tirar do alto" } else { "Fixar no alto" }, "", icon::I_PIN, move |a| a.pin(p))
            .item("Mostrar no Explorador", "", icon::I_FOLDER_SEARCH, move |_| sys::open_external(&a5))
            .item("Copiar caminho", "", icon::I_COPY, {
                let q = a6.display().to_string();
                move |_| sys::clipboard_set(&q)
            });
        if known {
            m = m.sep().item("Tirar desta lista", "", icon::I_X, move |a| {
                a.mem.recent.retain(|q| *q != a6);
                a.garage.rows.retain(|r| r.path != a6);
                a.garage.arrange(&a.mem);
                a.remember();
            });
        }
        self.menu = Some(m);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nome_para_o_github() {
        assert_eq!(hub_name("Gestão de Rotas (nova)"), "Gestao-de-Rotas-nova");
        assert_eq!(hub_name("turbo"), "turbo");
        assert_eq!(hub_name("  Ação & Cia  "), "Acao-Cia");
        assert_eq!(hub_name("Édipo"), "Edipo");
    }

    #[test]
    fn separa_projeto_copia_e_pasta() {
        let d = std::env::temp_dir().join(format!("turbo-garagem-{}", std::process::id()));
        for p in ["um\\.git", "dois\\.git", "solta", ".oculta", "_interna"] {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        std::fs::create_dir_all(d.join("copia")).unwrap();
        std::fs::write(d.join("copia\\.git"), "gitdir: x").unwrap();
        let mut v: Vec<(String, Sort)> =
            scan(std::slice::from_ref(&d), &[d.join("UM")]).into_iter().map(|(p, s)| (p.file_name().unwrap().to_string_lossy().into_owned(), s)).collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(v, [("copia".into(), Sort::Copy), ("dois".into(), Sort::Repo), ("solta".into(), Sort::Plain), ("um".into(), Sort::Repo)]);
    }

    #[test]
    fn so_puxa_sozinho_quem_esta_limpo() {
        let mut s = Status { behind: 2, upstream: Some("origin/main".into()), ..Default::default() };
        assert!(easy(&s));
        s.ahead = 1;
        assert!(!easy(&s));
        s.ahead = 0;
        s.files.push(git::Change { path: "a".into(), from: None, kind: git::Kind::Modified, staged: git::Staged::No, add: 0, del: 0, binary: false });
        assert!(!easy(&s), "arquivo alterado no caminho");
        s.files[0].kind = git::Kind::Untracked;
        assert!(easy(&s), "arquivo novo não atrapalha");
    }
}
