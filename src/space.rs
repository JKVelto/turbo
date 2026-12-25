//! Um projeto aberto: pasta, git, arquivos e terminais. E as ações de git que o usuário pede.

use crate::app::{App, Focus, Job, Jobs, Page, Panel};
use crate::diffview::{self, DiffView, What};
use crate::editor::Editor;
use crate::geom::Rect;
use crate::git::{self, Branch, Commit, Fail, Fix, Kind, Midway, Place, Progress, Res, Staged, Status};
use crate::guard;
use crate::icon;
use crate::pop::{Item, Modal, Pick, Picker, Toast, Tone};
use crate::search::Search;
use crate::sys;
use crate::term::Term;
use crate::text::Text;
use crate::tree::Tree;
use crate::ui::{Look, Scroll};
use crate::watch::{self, Watch};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

/// O que o botão do conserto diz. None: não há conserto a oferecer.
pub fn mend_label(f: Fix) -> Option<&'static str> {
    Some(match f {
        Fix::None => return None,
        Fix::PullPush => "Puxar e enviar",
        Fix::StashPull => "Guardar, puxar e devolver",
        Fix::Login => "Entrar no GitHub",
        Fix::Publish => "Publicar o ramo",
        Fix::Clash => "Resolver agora",
        Fix::GetGit => "Baixar o Git",
        Fix::Trust => "Confiar nesta pasta",
        Fix::Rely => "Ver e decidir",
    })
}

pub enum Body {
    File(Box<Editor>),
    Diff(Box<DiffView>),
}

pub struct Tab {
    pub id: u64,
    pub body: Body,
    /// Aberta só para espiar: a próxima toma o lugar dela.
    pub preview: bool,
}

impl Tab {
    pub fn file_tab(id: u64, path: &Path) -> Self {
        Self { id, body: Body::File(Box::new(Editor::open(path))), preview: false }
    }
    pub fn title(&self) -> String {
        match &self.body {
            Body::File(e) => e.name(),
            Body::Diff(d) => d.title.clone(),
        }
    }
    pub fn dirty(&self) -> bool {
        matches!(&self.body, Body::File(e) if e.dirty())
    }
    pub fn file(&self) -> Option<&Editor> {
        if let Body::File(e) = &self.body { Some(e) } else { None }
    }
}

pub struct Op {
    pub name: &'static str,
    pub pr: Arc<Progress>,
    pub since: Instant,
    pub quiet: bool,
}

/// Uma fila: o que entra nela acontece uma coisa de cada vez, na ordem.
pub struct Worker(Sender<Box<dyn FnOnce() + Send>>);
impl Worker {
    pub fn new(name: &str) -> Self {
        let (tx, rx) = channel::<Box<dyn FnOnce() + Send>>();
        let _ = std::thread::Builder::new().name(name.into()).stack_size(512 << 10).spawn(move || {
            while let Ok(f) = rx.recv() {
                f();
            }
        });
        Self(tx)
    }
    pub fn add(&self, f: impl FnOnce() + Send + 'static) {
        let _ = self.0.send(Box::new(f));
    }
    /// Espera a fila acabar, mas não para sempre.
    pub fn finish(&self, most: Duration) {
        let (tx, rx) = channel();
        self.add(move || {
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(most);
    }
}

pub struct Repo {
    pub place: Place,
    pub st: Status,
    /// Já leu a situação pelo menos uma vez.
    pub ready: bool,
    pub version: u64,
    pub fail: Option<String>,
    pub op: Option<Op>,
    /// Cor de cada arquivo e pasta, a partir da pasta aberta.
    pub marks: HashMap<String, Kind>,
    /// Pasta aberta dentro do repositório ("sub/pasta/"); vazio quando é a raiz.
    pub pre: String,
    pub web: Option<String>,
    /// Tem para onde enviar?
    pub remote: bool,

    pub history: bool,
    pub log: Vec<Commit>,
    pub rails: Vec<git::Row>,
    log_key: String,
    pub log_end: bool,
    pub log_busy: bool,
    pub incoming: Vec<Commit>,
    pub show_incoming: bool,
    /// Commits que ainda não foram para o GitHub.
    pub outgoing: HashSet<String>,
    pub log_sc: Scroll,
    pub log_sel: Option<String>,

    pub msg: Text,
    /// Versão da mensagem que já está anotada para a próxima abertura.
    msg_noted: u64,
    pub msg_sc: Scroll,
    pub amend: bool,
    pub sc: Scroll,
    pub sel: Option<String>,
    /// Última vez que o GitHub foi consultado.
    pub fetched: Option<i64>,
    pub fetch_try: Instant,

    busy: bool,
    again: bool,
    took: Duration,
    pub due: Option<Instant>,
    worker: Worker,
    /// Alterações na fila ou acontecendo, e desde quando.
    pub pending: u32,
    pub since: Instant,
    /// Um commit está sendo feito (pode demorar quando o projeto tem verificações próprias).
    pub committing: bool,
}

impl Repo {
    pub fn new(place: Place, open: &Path) -> Self {
        let pre = inside(&place.top, open).filter(|p| !p.is_empty()).map_or(String::new(), |p| p + "/");
        // A hora da última busca fica gravada pelo próprio git.
        let fetched = std::fs::metadata(place.dir.join("FETCH_HEAD"))
            .or_else(|_| std::fs::metadata(place.common.join("FETCH_HEAD")))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);
        Self {
            place,
            st: Status::default(),
            ready: false,
            version: 0,
            fail: None,
            op: None,
            marks: HashMap::new(),
            pre,
            web: None,
            remote: false,
            history: false,
            log: Vec::new(),
            rails: Vec::new(),
            log_key: String::new(),
            log_end: false,
            log_busy: false,
            incoming: Vec::new(),
            show_incoming: false,
            outgoing: HashSet::new(),
            log_sc: Scroll::default(),
            log_sel: None,
            msg: Text::default(),
            msg_noted: Text::default().version,
            msg_sc: Scroll::default(),
            amend: false,
            sc: Scroll::default(),
            sel: None,
            fetched,
            fetch_try: Instant::now(),
            busy: false,
            again: false,
            took: Duration::ZERO,
            due: None,
            worker: Worker::new("git: fila"),
            pending: 0,
            since: Instant::now(),
            committing: false,
        }
    }

    /// Espera terminar o que já foi pedido ao git: um commit cortado no meio deixaria o projeto travado.
    pub fn settle(&self, most: Duration) {
        self.worker.finish(most);
    }

    pub fn branch(&self) -> String {
        match &self.st.branch {
            Some(b) => b.clone(),
            None if self.st.oid.len() >= 7 => format!("solto em {}", &self.st.oid[..7]),
            None => "—".into(),
        }
    }

    /// Cores da árvore: cada arquivo mudado e todas as pastas acima dele.
    fn paint_marks(&mut self) {
        self.marks.clear();
        for f in &self.st.files {
            let Some(mut p) = f.path.strip_prefix(&self.pre) else { continue };
            self.marks.insert(p.to_owned(), f.kind);
            while let Some((d, _)) = p.rsplit_once('/') {
                let k = if f.kind == Kind::Conflict { Kind::Conflict } else { Kind::Modified };
                let e = self.marks.entry(d.to_owned()).or_insert(k);
                if k == Kind::Conflict {
                    *e = k;
                }
                p = d;
            }
        }
    }

    /// Situação de um arquivo, pelo caminho completo.
    pub fn mark(&self, path: &Path, root: &Path) -> Option<Kind> {
        if self.marks.is_empty() {
            return None;
        }
        self.marks.get(&inside(root, path)?).copied()
    }
}

pub struct Space {
    pub id: u32,
    pub path: PathBuf,
    pub name: String,
    pub repo: Option<Box<Repo>>,
    pub probing: bool,
    /// Por que o git não conseguiu abrir esta pasta.
    pub trouble: Option<Fail>,
    pub tree: Tree,
    pub tabs: Vec<Tab>,
    pub tab: usize,
    pub tab_off: Scroll,
    /// Última aba que a barra garantiu à vista.
    pub tab_shown: Option<usize>,
    pub terms: Vec<Term>,
    pub term: usize,
    pub term_open: bool,
    pub term_max: bool,
    /// O terminal só nasce quando o projeto aparece na tela.
    pub term_born: bool,
    /// Não nasceu: o projeto traz programas próprios e a pessoa ainda não disse se confia.
    pub term_held: bool,
    /// Onde o terminal foi desenhado, para nascer já do tamanho certo.
    pub term_rect: Rect,
    pub focus: Focus,
    pub search: Search,
    pub closed: Vec<PathBuf>,
    pub files: Option<Arc<Vec<String>>>,
    watches: Vec<Watch>,
}

impl Space {
    pub fn new(id: u32, path: &Path) -> Self {
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        Self {
            id,
            path: path.to_owned(),
            name,
            repo: None,
            probing: true,
            trouble: None,
            tree: Tree::new(path),
            tabs: Vec::new(),
            tab: 0,
            tab_off: Scroll::default(),
            tab_shown: None,
            terms: Vec::new(),
            term: 0,
            term_open: true,
            term_max: false,
            term_born: false,
            term_held: false,
            term_rect: Rect::default(),
            focus: Focus::Term,
            search: Search::default(),
            closed: Vec::new(),
            files: None,
            watches: Vec::new(),
        }
    }

    pub fn editor(&mut self) -> Option<&mut Editor> {
        match self.tabs.get_mut(self.tab).map(|t| &mut t.body) {
            Some(Body::File(e)) => Some(e),
            _ => None,
        }
    }
    pub fn shown_path(&self) -> Option<PathBuf> {
        self.tabs.get(self.tab).and_then(Tab::file).map(|e| e.path.clone())
    }
    /// Caminho a partir da raiz do repositório.
    pub fn rel(&self, p: &Path) -> Option<String> {
        let top = self.repo.as_ref().map_or(&self.path, |r| &r.place.top);
        p.strip_prefix(top).ok().map(|r| r.to_string_lossy().replace('\\', "/"))
    }
    pub fn changes(&self) -> usize {
        self.repo.as_ref().map_or(0, |r| r.st.files.len())
    }
    /// O git está no meio de algo que a pessoa pediu, e não é coisa de um instante.
    pub fn at_work(&self) -> bool {
        self.repo.as_ref().is_some_and(|r| r.op.as_ref().is_some_and(|o| !o.quiet) || r.pending > 0 && r.since.elapsed() > Duration::from_millis(300))
    }
}

/// Nomes que costumam guardar senha.
pub fn smells_secret(path: &str) -> bool {
    let n = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    if [".example", ".sample", ".template", ".exemplo"].iter().any(|s| n.ends_with(s)) {
        return false;
    }
    n == ".env"
        || n.starts_with(".env.")
        || n.ends_with(".pem")
        || n.ends_with(".pfx")
        || n.ends_with(".p12")
        || n.ends_with(".keystore")
        || n.ends_with(".jks")
        || n.starts_with("id_rsa")
        || n.starts_with("id_ed25519")
        || n.contains("credential") && n.ends_with(".json")
        || n.contains("service-account") && n.ends_with(".json")
        || matches!(n.as_str(), "secrets.json" | "senhas.txt" | "senha.txt" | ".npmrc" | ".netrc")
}

/// Nomes em uma frase só, sem encher a tela quando são muitos.
pub fn names(v: &[String]) -> String {
    const MOST: usize = 8;
    if v.len() <= MOST { v.join(", ") } else { format!("{} e mais {}", v[..MOST].join(", "), v.len() - MOST) }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

impl App {
    // ---- acesso ----

    pub fn now(&self) -> Option<&Space> {
        self.spaces.get(self.cur)
    }
    pub fn now_mut(&mut self) -> Option<&mut Space> {
        self.spaces.get_mut(self.cur)
    }
    pub fn by_id(&mut self, id: u32) -> Option<&mut Space> {
        self.spaces.iter_mut().find(|s| s.id == id)
    }
    pub fn repo(&self) -> Option<&Repo> {
        self.now()?.repo.as_deref()
    }
    pub fn repo_mut(&mut self) -> Option<&mut Repo> {
        self.now_mut()?.repo.as_deref_mut()
    }
    fn repo_of(&mut self, id: u32) -> Option<&mut Repo> {
        self.by_id(id)?.repo.as_deref_mut()
    }
    fn cur_id(&self) -> u32 {
        self.now().map_or(0, |s| s.id)
    }

    // ---- abrir e fechar projeto ----

    pub fn open_project(&mut self, path: &Path) {
        let path = clean(path);
        if !path.is_dir() {
            self.bad(format!("A pasta não existe mais: {}", path.display()));
            self.mem.recent.retain(|r| *r != path);
            return;
        }
        self.page = Page::Work;
        self.mem.touch(&path);
        if let Some(i) = self.spaces.iter().position(|s| same(&s.path, &path)) {
            self.show_project(i);
            return;
        }
        let id = self.fresh_id() as u32;
        let s = Space::new(id, &path);
        self.mem.paint(&s.name);
        self.spaces.push(s);
        self.show_project(self.spaces.len() - 1);
        self.probe(id);
        self.remember();
        if self.drafts.waiting {
            self.bring_drafts();
        }
    }

    /// Descobre o git da pasta e começa a vigiar.
    pub fn probe(&mut self, id: u32) {
        let Some(s) = self.by_id(id) else { return };
        s.probing = true;
        let path = s.path.clone();
        self.jobs.run(
            move || {
                let (p, bad) = match git::locate(&path) {
                    Ok(p) => (p, None),
                    Err(e) => (None, Some(e)),
                };
                let (remote, web) = p.as_ref().map(git::address).unwrap_or_default();
                (path, p, web, remote, bad)
            },
            move |a, (path, place, web, remote, bad)| {
                let jobs = a.jobs.clone();
                let noted = a.mem.noted(&path);
                let Some(s) = a.by_id(id) else { return };
                s.probing = false;
                s.trouble = bad;
                s.watches.clear();
                let root = place.as_ref().map_or(&path, |p| &p.top).clone();
                s.watches.extend(watch_dir(&jobs, id, &root, false));
                if let Some(p) = place {
                    // Cópia de trabalho: o miolo do git mora em outra pasta e também precisa ser vigiado.
                    if !p.common.starts_with(&p.top) {
                        s.watches.extend(watch_dir(&jobs, id, &p.common, true));
                    }
                    let keep = s.repo.take();
                    let mut r = Box::new(Repo::new(p, &path));
                    r.web = web;
                    r.remote = remote;
                    if let Some(k) = keep {
                        (r.msg, r.msg_noted) = (k.msg, k.msg_noted);
                    } else if let Some(m) = noted {
                        r.msg.load(&m);
                        r.msg_noted = r.msg.version;
                    }
                    s.repo = Some(r);
                    a.refresh(id);
                } else {
                    s.repo = None;
                }
            },
        );
    }

    pub fn show_project(&mut self, i: usize) {
        if i >= self.spaces.len() {
            return;
        }
        self.keep_focus();
        self.cur = i;
        self.page = Page::Work;
        self.focus = self.spaces[i].focus;
        let id = self.spaces[i].id;
        let p = self.spaces[i].path.clone();
        self.mem.touch(&p);
        self.refresh(id);
        self.retitle();
    }

    /// Guarda onde estava o teclado, para voltar igual.
    pub fn keep_focus(&mut self) {
        if self.focus != Focus::Garage
            && let Some(s) = self.spaces.get_mut(self.cur)
        {
            s.focus = self.focus;
        }
    }

    pub fn close_project(&mut self, i: usize) {
        let Some(s) = self.spaces.get(i) else { return };
        let dirty: Vec<String> = s.tabs.iter().filter(|t| t.dirty()).map(Tab::title).collect();
        let busy: Vec<String> = s.terms.iter().filter(|t| t.exited().is_none()).filter_map(|t| t.child.clone()).collect();
        let id = s.id;
        if dirty.is_empty() && busy.is_empty() {
            self.drop_project(id);
            return;
        }
        let mut why = String::new();
        if !dirty.is_empty() {
            why += &format!("Arquivos sem salvar: {}. ", names(&dirty));
        }
        if !busy.is_empty() {
            why += &format!("Rodando no terminal: {}. Vai ser encerrado.", busy.join(", "));
        }
        let m = Modal::new(format!("Fechar {}?", s.name), why).warn().cancel("Cancelar");
        self.modal = Some(if dirty.is_empty() {
            m.button("Fechar assim mesmo", Look::Danger, move |a, _| a.drop_project(id))
        } else {
            m.button("Fechar sem salvar", Look::Soft, move |a, _| a.drop_project(id)).button("Salvar e fechar", Look::Primary, move |a, _| {
                if a.save_all(Some(id)) {
                    a.drop_project(id);
                }
            })
        });
    }

    fn drop_project(&mut self, id: u32) {
        let Some(i) = self.spaces.iter().position(|s| s.id == id) else { return };
        self.keep_focus();
        self.spaces.remove(i);
        if self.cur > i || self.cur >= self.spaces.len() {
            self.cur = self.cur.saturating_sub(1);
        }
        if self.spaces.is_empty() {
            self.show_garage();
        } else if self.page == Page::Work {
            self.focus = self.spaces[self.cur].focus;
            let id = self.cur_id();
            self.refresh(id);
        }
        self.retitle();
        self.remember();
    }

    // ---- leitura da situação ----

    pub fn refresh(&mut self, id: u32) {
        let jobs = self.jobs.clone();
        let Some(r) = self.repo_of(id) else { return };
        if r.busy {
            r.again = true;
            return;
        }
        r.busy = true;
        r.due = None;
        let p = r.place.clone();
        jobs.run(
            move || {
                let t = Instant::now();
                (git::status(&p), t.elapsed())
            },
            move |a, (st, took)| a.got_status(id, st, took),
        );
    }

    fn got_status(&mut self, id: u32, st: Res<Status>, took: Duration) {
        let Some(r) = self.repo_of(id) else { return };
        r.busy = false;
        r.took = took;
        if std::mem::take(&mut r.again) {
            r.due = Some(Instant::now() + (took * 2).max(Duration::from_millis(150)));
        }
        let first = !r.ready;
        match st {
            Err(e) => {
                r.fail = Some(e.title);
                r.ready = true;
                return;
            }
            Ok(st) => {
                r.fail = None;
                r.ready = true;
                if r.st == st && !first {
                    return;
                }
                let moved = r.st.oid != st.oid || r.st.branch != st.branch;
                r.st = st;
                r.version += 1;
                r.paint_marks();
                if r.sel.as_ref().is_some_and(|s| !r.st.files.iter().any(|f| f.path == *s)) {
                    r.sel = None;
                }
                let key = format!("{}|{:?}|{}|{}", r.st.oid, r.st.upstream, r.st.ahead, r.st.behind);
                if r.log_key != key {
                    r.log_key = key;
                    self.load_log(id);
                }
                if moved {
                    self.load_heads(id);
                }
            }
        }
        self.reload_diff(id);
    }

    /// Relê o histórico desde o começo.
    fn load_log(&mut self, id: u32) {
        let jobs = self.jobs.clone();
        let Some(r) = self.repo_of(id) else { return };
        if r.st.empty {
            r.log.clear();
            r.rails.clear();
            r.log_end = true;
            return;
        }
        let (p, behind, ahead, n) = (r.place.clone(), r.st.behind, r.st.ahead, r.log.len().clamp(150, 1200));
        r.log_busy = true;
        let key = r.log_key.clone();
        jobs.run(
            move || {
                let inc = if behind > 0 { git::log(&p, "HEAD..@{upstream}", 0, 400).unwrap_or_default() } else { Vec::new() };
                let out: HashSet<String> =
                    if ahead > 0 { git::log(&p, "@{upstream}..HEAD", 0, 400).unwrap_or_default().into_iter().map(|c| c.id).collect() } else { HashSet::new() };
                (git::log(&p, "HEAD", 0, n), inc, out)
            },
            move |a, (log, inc, out)| {
                let Some(r) = a.repo_of(id) else { return };
                r.log_busy = false;
                if r.log_key != key {
                    return;
                }
                if let Ok(l) = log {
                    r.log_end = l.len() < n;
                    r.rails = git::lay_out(&l);
                    r.log = l;
                }
                r.incoming = inc;
                r.outgoing = out;
            },
        );
    }

    pub fn more_log(&mut self, id: u32) {
        let jobs = self.jobs.clone();
        let Some(r) = self.repo_of(id) else { return };
        if r.log_busy || r.log_end || r.log.is_empty() {
            return;
        }
        r.log_busy = true;
        let (p, skip, key) = (r.place.clone(), r.log.len(), r.log_key.clone());
        jobs.run(
            move || git::log(&p, "HEAD", skip, 300),
            move |a, l| {
                let Some(r) = a.repo_of(id) else { return };
                r.log_busy = false;
                if let Ok(l) = l
                    && r.log_key == key
                    && r.log.len() == skip
                {
                    r.log_end = l.len() < 300;
                    r.log.extend(l);
                    r.rails = git::lay_out(&r.log);
                }
            },
        );
    }

    /// Versão do último commit de cada arquivo aberto, para a marca ao lado das linhas.
    fn load_heads(&mut self, id: u32) {
        let paths: Vec<PathBuf> = self.by_id(id).map(|s| s.tabs.iter().filter_map(Tab::file).map(|e| e.path.clone()).collect()).unwrap_or_default();
        for p in paths {
            self.load_head(id, &p);
        }
    }
    pub fn load_head(&mut self, id: u32, path: &Path) {
        let jobs = self.jobs.clone();
        let Some(s) = self.by_id(id) else { return };
        let (Some(rel), Some(r)) = (s.rel(path), &s.repo) else { return };
        let (p, path) = (r.place.clone(), path.to_owned());
        jobs.run(
            move || git::head_text(&p, &rel),
            move |a, t| {
                let Some(s) = a.by_id(id) else { return };
                for tab in &mut s.tabs {
                    if let Body::File(e) = &mut tab.body
                        && e.path == path
                    {
                        e.set_head(t.as_deref());
                    }
                }
            },
        );
    }

    /// Relê as diferenças da aba "Mudanças", se ela existir.
    fn reload_diff(&mut self, id: u32) {
        let jobs = self.jobs.clone();
        let Some(s) = self.by_id(id) else { return };
        let Some(r) = &s.repo else { return };
        let (p, st, v) = (r.place.clone(), r.st.clone(), r.version);
        for t in &mut s.tabs {
            let Body::Diff(d) = &mut t.body else { continue };
            if d.what != What::Work || d.seen == v {
                continue;
            }
            d.seen = v;
            d.loading = true;
            let (p, st, tab) = (p.clone(), st.clone(), t.id);
            jobs.run(move || diffview::load(&p, &What::Work, &st), move |a, l| a.got_diff(id, tab, l, v));
        }
    }

    fn got_diff(&mut self, id: u32, tab: u64, l: Res<diffview::Loaded>, v: u64) {
        let Some(s) = self.by_id(id) else { return };
        let Some(Body::Diff(d)) = s.tabs.iter_mut().find(|t| t.id == tab).map(|t| &mut t.body) else { return };
        if d.seen != v {
            return;
        }
        match l {
            Ok(l) => d.set(l),
            Err(e) => {
                d.loading = false;
                d.fail = Some(e.title);
            }
        }
    }

    // ---- abas ----

    pub fn open_diff(&mut self, what: What, title: &str, file: Option<&str>) {
        let tab = self.fresh_id();
        let jobs = self.jobs.clone();
        let Some(s) = self.now_mut() else { return };
        let Some(r) = &s.repo else { return };
        let id = s.id;
        if let Some(i) = s.tabs.iter().position(|t| matches!(&t.body, Body::Diff(d) if d.what == what)) {
            s.tab = i;
            if let (Body::Diff(d), Some(f)) = (&mut s.tabs[i].body, file) {
                d.reveal(f);
            }
        } else {
            let (p, st, v) = (r.place.clone(), r.st.clone(), r.version);
            let mut d = DiffView::new(what.clone(), title);
            d.seen = v;
            if let Some(f) = file {
                d.reveal(f);
            }
            // Um commit espiado depois do outro usa a mesma aba.
            let preview = what != What::Work;
            s.place_tab(Tab { id: tab, body: Body::Diff(Box::new(d)), preview });
            jobs.run(move || diffview::load(&p, &what, &st), move |a, l| a.got_diff(id, tab, l, v));
        }
        s.term_max = false;
        self.page = Page::Work;
    }

    pub fn open_file(&mut self, path: &Path, at: Option<(usize, usize)>, keep: bool) {
        let tab = self.fresh_id();
        let Some(s) = self.now_mut() else { return };
        let id = s.id;
        s.term_max = false;
        if let Some(i) = s.tabs.iter().position(|t| t.file().is_some_and(|e| same(&e.path, path))) {
            s.tab = i;
            s.tabs[i].preview &= !keep;
        } else {
            let e = Editor::open(path);
            s.place_tab(Tab { id: tab, body: Body::File(Box::new(e)), preview: !keep });
            self.load_head(id, path);
        }
        if let Some((l, c)) = at
            && let Some(e) = self.now_mut().and_then(Space::editor)
        {
            e.go(l, c);
        }
        self.page = Page::Work;
        self.reveal_in_tree();
        self.remember();
    }

    fn reveal_in_tree(&mut self) {
        let Some(s) = self.now_mut() else { return };
        if let Some(rel) = s.shown_path().and_then(|p| p.strip_prefix(&s.path).ok().map(|r| r.to_string_lossy().replace('\\', "/")))
            && s.tree.sel.as_ref() != Some(&rel)
        {
            s.tree.select(&rel);
        }
    }

    pub fn open_from_tree(&mut self, rel: &str, keep: bool) {
        let Some(s) = self.now() else { return };
        let p = s.tree.full(rel);
        self.open_file(&p, None, keep);
        if keep {
            self.focus = Focus::Tab;
        }
    }

    /// Caminho a partir da raiz do repositório.
    pub fn open_rel(&mut self, rel: &str, line: Option<usize>) {
        if guard::strays(rel.as_bytes()) {
            self.info("Esse nome leva para fora do projeto, então não abri");
            return;
        }
        let Some(s) = self.now() else { return };
        let p = guard::under(s.repo.as_ref().map_or(&s.path, |r| &r.place.top), rel);
        self.open_file(&p, line.map(|l| (l, 0)), true);
        self.focus = Focus::Tab;
    }

    pub fn show_tab(&mut self, i: usize) {
        let Some(s) = self.now_mut() else { return };
        if i < s.tabs.len() {
            s.tab = i;
            s.term_max = false;
            self.focus = Focus::Tab;
            self.reveal_in_tree();
        }
    }

    pub fn close_tab(&mut self, i: usize) {
        let Some(s) = self.now_mut() else { return };
        let Some(t) = s.tabs.get(i) else { return };
        let (id, title) = (t.id, t.title());
        if t.dirty() {
            self.modal = Some(
                Modal::new(format!("Salvar {title} antes de fechar?"), "Sem salvar, o que você mudou neste arquivo se perde.")
                    .warn()
                    .cancel("Cancelar")
                    .button("Não salvar", Look::Soft, move |a, _| a.drop_tab(id))
                    .button("Salvar", Look::Primary, move |a, _| {
                        a.save_asking(id, true);
                    }),
            );
            return;
        }
        self.drop_tab(id);
    }

    pub fn drop_tab(&mut self, id: u64) {
        let Some(s) = self.now_mut() else { return };
        let Some(i) = s.tabs.iter().position(|t| t.id == id) else { return };
        let t = s.tabs.remove(i);
        if let Some(e) = t.file() {
            s.closed.push(e.path.clone());
        }
        if s.tab > i || s.tab >= s.tabs.len() {
            s.tab = s.tab.saturating_sub(1);
        }
        if s.tabs.is_empty() {
            s.term_open = true;
            if self.focus == Focus::Tab {
                self.focus = Focus::Term;
            }
        }
        self.remember();
    }

    /// Fecha várias de uma vez. As que têm algo sem salvar ficam abertas.
    pub fn close_tabs(&mut self, which: impl Fn(usize) -> bool) {
        let Some(s) = self.now() else { return };
        let v: Vec<(u64, bool)> = s.tabs.iter().enumerate().filter(|(i, _)| which(*i)).map(|(_, t)| (t.id, t.dirty())).collect();
        let kept = v.iter().filter(|x| x.1).count();
        for (id, _) in v.into_iter().filter(|x| !x.1) {
            self.drop_tab(id);
        }
        if kept > 0 {
            self.info(if kept == 1 {
                "Uma aba continua aberta: tem mudança sem salvar".to_owned()
            } else {
                format!("{kept} abas continuam abertas: têm mudanças sem salvar")
            });
        }
    }

    fn save_tab(&mut self, id: u64) -> bool {
        let Some(s) = self.now_mut() else { return false };
        let Some(t) = s.tabs.iter_mut().find(|t| t.id == id) else { return false };
        t.preview = false;
        let Body::File(e) = &mut t.body else { return false };
        let was = e.enc;
        let r = e.save();
        let changed = e.enc != was;
        let settings = same(&e.path, &crate::settings::Settings::file());
        let solved = (r.is_ok() && e.clashes() == 0 && e.had_clash).then(|| e.path.clone());
        match r {
            Ok(()) => {
                if changed {
                    self.info("Salvo em UTF-8: o formato antigo do arquivo não aceita uma das letras que você usou");
                }
                if settings {
                    self.set = crate::settings::Settings::load();
                    self.apply_theme();
                }
                if let Some(r) = self.repo_mut() {
                    r.due = Some(Instant::now() + Duration::from_millis(40));
                }
                if let Some(p) = solved {
                    self.solved(&p);
                }
                true
            }
            Err(e) => {
                self.bad(e);
                false
            }
        }
    }

    pub fn save(&mut self) {
        if let Some(id) = self.now().and_then(|s| s.tabs.get(s.tab)).map(|t| t.id) {
            self.save_asking(id, false);
        }
    }

    /// Salva o que falta, em um projeto ou em todos. No primeiro que não der, para e mostra qual é.
    pub fn save_all(&mut self, only: Option<u32>) -> bool {
        let (cur, page) = (self.cur, self.page);
        let mine = self.spaces.iter().enumerate().filter(|(_, s)| only.is_none_or(|id| s.id == id));
        let todo: Vec<(usize, u64)> = mine.flat_map(|(i, s)| s.tabs.iter().filter(|t| t.dirty()).map(move |t| (i, t.id))).collect();
        for (i, id) in todo {
            self.cur = i;
            let done = self.save_asking(id, false);
            self.cur = cur;
            if !done {
                self.show_project(i);
                if let Some(n) = self.spaces[i].tabs.iter().position(|t| t.id == id) {
                    self.show_tab(n);
                }
                return false;
            }
        }
        self.page = page;
        true
    }

    /// Salva e, se pedirem, fecha a aba. Antes olha o disco: outro programa pode ter acabado de gravar no mesmo arquivo.
    /// Devolve se salvou; quando não, a pergunta ou o motivo já está na tela.
    fn save_asking(&mut self, id: u64, close: bool) -> bool {
        let Some(Body::File(e)) = self.now_mut().and_then(|s| s.tabs.iter_mut().find(|t| t.id == id)).map(|t| &mut t.body) else { return false };
        e.check_disk();
        if e.conflict {
            self.modal = Some(
                Modal::new("O arquivo mudou fora do Turbo", "Outro programa gravou neste arquivo depois que você começou a editar.")
                    .warn()
                    .cancel("Cancelar")
                    .button("Ficar com o de fora", Look::Soft, move |a, _| {
                        if let Some(Body::File(e)) = a.now_mut().and_then(|s| s.tabs.iter_mut().find(|t| t.id == id)).map(|t| &mut t.body) {
                            e.reload();
                        }
                        if close {
                            a.drop_tab(id);
                        }
                    })
                    .button("Gravar o meu por cima", Look::Danger, move |a, _| {
                        if a.save_tab(id) && close {
                            a.drop_tab(id);
                        }
                    }),
            );
            return false;
        }
        let done = self.save_tab(id);
        if done && close {
            self.drop_tab(id);
        }
        done
    }

    // ---- fila do git ----

    /// Alteração no repositório: entra na fila, avisa o erro em português e relê a situação.
    /// Vale para o projeto `id`, mesmo que a tela já esteja em outro quando ela terminar.
    pub fn git_in<T: Send + 'static>(
        &mut self,
        id: u32,
        work: impl FnOnce(&Place) -> Res<T> + Send + 'static,
        done: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        self.git_try(id, work, done, move |a, mut e| {
            if e.fix == Fix::StashPull {
                // "Guardar e puxar" só conserta um pull.
                e.fix = Fix::None;
                e.title += ". Faça um commit ou guarde para depois, e tente de novo";
            }
            a.fail_in(id, e);
        });
    }
    /// O mesmo, no projeto que está na tela.
    pub fn git_do<T: Send + 'static>(&mut self, work: impl FnOnce(&Place) -> Res<T> + Send + 'static, done: impl FnOnce(&mut App, T) + Send + 'static) {
        self.git_in(self.cur_id(), work, done);
    }

    pub fn git_try<T: Send + 'static>(
        &mut self,
        id: u32,
        work: impl FnOnce(&Place) -> Res<T> + Send + 'static,
        done: impl FnOnce(&mut App, T) + Send + 'static,
        bad: impl FnOnce(&mut App, Fail) + Send + 'static,
    ) {
        let jobs = self.jobs.clone();
        let Some(top) = self.repo_of(id).map(|r| r.place.top.clone()) else { return };
        let ask = guard::pending(&top);
        if !ask.is_empty() {
            self.ask_rely(id, ask, move |a| a.git_try(id, work, done, bad));
            return;
        }
        let Some(r) = self.repo_of(id) else { return };
        if r.pending == 0 {
            r.since = Instant::now();
        }
        r.pending += 1;
        let p = r.place.clone();
        r.worker.add(move || {
            // Um defeito aqui não pode calar a fila do projeto.
            let out =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&p))).unwrap_or_else(|_| Err(Fail::new("Algo deu errado por dentro do Turbo")));
            jobs.send(Box::new(move |a: &mut App| {
                if let Some(r) = a.repo_of(id) {
                    r.pending = r.pending.saturating_sub(1);
                }
                match out {
                    Ok(v) => done(a, v),
                    Err(e) => bad(a, e),
                }
                a.refresh(id);
            }));
        });
    }

    /// O projeto traz programas próprios e a pessoa ainda não disse se confia. `go` é o que ela tinha pedido.
    fn ask_rely(&mut self, id: u32, v: Vec<guard::Extra>, go: impl FnOnce(&mut App) + 'static) {
        let Some(home) = self.folder_of(id).and_then(|p| guard::home(&p)) else { return };
        let list = v.iter().map(guard::Extra::say).collect::<Vec<_>>().join("\n");
        self.modal = Some(
            Modal::new(
                "Confiar neste projeto?",
                "Os ajustes de git dele fazem o que está abaixo no seu computador. Se o projeto é seu ou da sua equipe, pode confiar. Se a pasta veio de fora, confira antes com quem mandou.",
            )
            .warn()
            .detail(&list)
            .cancel("Cancelar")
            .button("Confiar e continuar", Look::Primary, move |a, _| {
                home.trust(&v);
                a.set.trusted = guard::dump();
                a.set.save();
                if let Some(s) = a.by_id(id) {
                    s.term_born &= !std::mem::take(&mut s.term_held);
                }
                go(a);
                // Se nem para ler tinha dado, abre agora.
                if a.repo_of(id).is_some() { a.refresh(id) } else { a.probe(id) }
            }),
        );
    }

    fn folder_of(&mut self, id: u32) -> Option<PathBuf> {
        self.by_id(id).map(|s| s.repo.as_ref().map_or(&s.path, |r| &r.place.top).clone())
    }

    /// Aviso de um projeto que não está à vista leva o nome dele na frente.
    fn named(&self, id: u32, s: impl Into<String>) -> String {
        let s = s.into();
        if self.cur_id() == id && self.page == Page::Work {
            return s;
        }
        self.spaces.iter().find(|p| p.id == id).map_or(s.clone(), |p| format!("{}: {s}", p.name))
    }
    pub fn good_in(&mut self, id: u32, s: impl Into<String>) {
        let s = self.named(id, s);
        self.good(s);
    }

    pub fn fail(&mut self, e: Fail) {
        self.fail_in(self.cur_id(), e);
    }
    /// O conserto oferecido vale para o projeto onde deu errado.
    pub fn fail_in(&mut self, id: u32, e: Fail) {
        if e.title == "Cancelado" {
            self.info("Cancelado");
            return;
        }
        let mut t = Toast::new(Tone::Bad, self.named(id, e.title)).detail(e.detail).raw(e.raw);
        let fix = e.fix;
        if let Some(l) = mend_label(fix) {
            t = t.action(l, move |a| a.mend(id, fix));
        }
        self.toast(t);
    }

    /// Faz o conserto que o aviso ofereceu.
    pub fn mend(&mut self, id: u32, fix: Fix) {
        match fix {
            Fix::None => {}
            Fix::PullPush => self.sync_in(id),
            Fix::StashPull => self.pull_in(id, None, true),
            Fix::Login => self.login(),
            Fix::Publish => self.push_in(id, false),
            Fix::Clash => self.open_clash(id),
            Fix::GetGit => sys::open_external("https://git-scm.com/download/win"),
            Fix::Rely => {
                let ask = self.folder_of(id).map(|p| guard::pending(&p)).unwrap_or_default();
                if ask.is_empty() {
                    self.probe(id);
                } else {
                    self.ask_rely(id, ask, |a| a.good("Combinado: este projeto agora funciona por inteiro"));
                }
            }
            Fix::Trust => {
                let Some(p) = self.by_id(id).map(|s| s.path.clone()) else { return };
                self.jobs.run(
                    move || git::trust(&p),
                    move |a, r| match r {
                        Ok(()) => a.probe(id),
                        Err(e) => a.fail_in(id, e),
                    },
                );
            }
        }
    }

    /// Abre o primeiro arquivo em conflito, já no trecho que bateu.
    pub fn open_clash(&mut self, id: u32) {
        let Some(i) = self.spaces.iter().position(|s| s.id == id) else { return };
        if self.cur != i || self.page != Page::Work {
            self.show_project(i);
        }
        match self.repo().and_then(|r| r.st.files.iter().find(|f| f.kind == Kind::Conflict)).map(|f| f.path.clone()) {
            Some(p) => self.open_rel(&p, None),
            None => self.info("Não há mais conflito para resolver"),
        }
    }

    /// Salvou um arquivo em conflito sem nenhuma marca sobrando: ele está resolvido.
    fn solved(&mut self, path: &Path) {
        let Some(s) = self.now() else { return };
        let (id, Some(rel), Some(r)) = (s.id, s.rel(path), &s.repo) else { return };
        if !r.st.files.iter().any(|f| f.path == rel && f.kind == Kind::Conflict) {
            return;
        }
        let (left, midway) = (r.st.conflicts() - 1, r.st.midway.is_some());
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
        self.git_in(
            id,
            move |p| git::stage(p, &[rel]),
            move |a, ()| {
                let t = Toast::new(Tone::Good, a.named(id, format!("{name}: conflito resolvido")));
                a.toast(match left {
                    0 if midway => t.detail("Era o último. Agora é só concluir, no painel do Git"),
                    0 => t,
                    1 => t.detail("Falta 1 arquivo").action("Abrir", move |a| a.open_clash(id)),
                    n => t.detail(format!("Faltam {n} arquivos")).action("Abrir o próximo", move |a| a.open_clash(id)),
                });
            },
        );
    }

    pub fn login(&mut self) {
        let cmd = if sys::gh().is_some() { "gh auth login --hostname github.com --git-protocol https --web" } else { "git credential-manager github login" };
        self.run_in_terminal(cmd);
    }

    // ---- pôr no commit, desfazer ----

    pub fn stage_paths(&mut self, paths: Vec<String>, on: bool) {
        let Some(r) = self.repo_mut() else { return };
        let empty = r.st.empty;
        for f in r.st.files.iter_mut().filter(|f| paths.contains(&f.path)) {
            // Na tela muda na hora; o git confirma logo depois.
            f.staged = if on { Staged::Yes } else { Staged::No };
        }
        let mut all = paths;
        // Arquivo renomeado leva junto o nome antigo.
        let olds: Vec<String> = r.st.files.iter().filter(|f| all.contains(&f.path)).filter_map(|f| f.from.clone()).collect();
        if !on {
            all.extend(olds);
        }
        self.git_do(move |p| if on { git::stage(p, &all) } else { git::unstage(p, &all, empty) }, |_, ()| {});
    }

    pub fn stage_all(&mut self, on: bool) {
        let paths = self.repo().map(|r| r.st.files.iter().filter(|f| f.kind != Kind::Conflict).map(|f| f.path.clone()).collect()).unwrap_or_default();
        self.stage_paths(paths, on);
    }

    pub fn stage_hunk(&mut self, patch: String, on: bool) {
        self.git_do(move |p| git::apply_hunk(p, &patch, true, !on), |_, ()| {});
    }

    pub fn discard_hunk(&mut self, path: String, patch: String) {
        let back = patch.clone();
        let id = self.cur_id();
        self.git_in(
            id,
            move |p| git::apply_hunk(p, &patch, false, true),
            move |a, ()| {
                a.check_files();
                a.toast(Toast::new(Tone::Info, format!("Trecho desfeito em {}", path.rsplit('/').next().unwrap_or(&path))).action("Voltar atrás", move |a| {
                    a.git_in(id, move |p| git::apply_hunk(p, &back, false, false), |a, ()| a.check_files());
                }));
            },
        );
    }

    pub fn ask_discard(&mut self, paths: Vec<String>) {
        let id = self.cur_id();
        let Some(r) = self.repo() else { return };
        let all = |k: Kind| r.st.files.iter().filter(|f| paths.contains(&f.path)).all(|f| f.kind == k);
        if paths.is_empty() {
            return;
        }
        let what = if paths.len() == 1 { paths[0].rsplit('/').next().unwrap_or("").to_owned() } else { format!("{} arquivos", paths.len()) };
        if all(Kind::Deleted) {
            // Trazer de volta um arquivo apagado não perde nada.
            self.discard(id, paths, true);
            return;
        }
        let m = if all(Kind::Untracked) {
            Modal::new(format!("Mandar {what} para a Lixeira?"), "Não está em nenhum commit, então só dá para recuperar pela Lixeira do Windows.")
        } else {
            Modal::new(
                format!("Desfazer as mudanças em {what}?"),
                "Volta para como estava no último commit. A versão de agora vai para a Lixeira do Windows, caso você se arrependa.",
            )
        };
        let label = if all(Kind::Untracked) { "Mandar para a Lixeira" } else { "Desfazer" };
        self.modal = Some(m.warn().cancel("Cancelar").button(label, Look::Danger, move |a, _| a.discard(id, paths, false)));
    }

    fn discard(&mut self, id: u32, paths: Vec<String>, back: bool) {
        let Some(r) = self.repo_of(id) else { return };
        let st = r.st.clone();
        let n = paths.len();
        self.git_in(
            id,
            move |p| git::discard(p, &st, &paths),
            move |a, ()| {
                a.check_files();
                if back {
                    a.good_in(id, if n == 1 { "Arquivo de volta".to_owned() } else { format!("{n} arquivos de volta") });
                } else {
                    a.good_in(
                        id,
                        format!(
                            "{}. A versão de antes está na Lixeira",
                            if n == 1 { "Mudanças desfeitas".to_owned() } else { format!("Mudanças desfeitas em {n} arquivos") }
                        ),
                    );
                }
            },
        );
    }

    /// Confere se algum arquivo aberto mudou no disco.
    pub fn check_files(&mut self) {
        for s in &mut self.spaces {
            for t in &mut s.tabs {
                if let Body::File(e) = &mut t.body {
                    e.check_disk();
                }
            }
        }
    }

    // ---- commit ----

    pub fn commit(&mut self, push: bool) {
        let id = self.cur_id();
        let Some(r) = self.repo_mut() else { return };
        if r.committing {
            return;
        }
        let ask = guard::pending(&r.place.top);
        if !ask.is_empty() {
            self.ask_rely(id, ask, move |a| a.commit(push));
            return;
        }
        let Some(r) = self.repo_mut() else { return };
        let msg = r.msg.text().trim().to_owned();
        let amend = r.amend;
        if r.st.conflicts() > 0 {
            self.toast(
                Toast::new(Tone::Bad, "Antes falta resolver o conflito: abra o arquivo e escolha o que fica").action("Abrir", move |a| a.open_clash(id)),
            );
            return;
        }
        let midway = r.st.midway;
        if let Some(m) = midway
            && m != Midway::Merge
        {
            self.git_do(move |p| git::finish_midway(p, m, false), move |a, ()| a.good_in(id, "Continuei de onde tinha parado"));
            return;
        }
        if msg.is_empty() && !amend && midway.is_none() {
            self.focus = Focus::Commit;
            self.panel = Panel::Git;
            self.left_open = true;
            self.info("Escreva em uma linha o que mudou, para o commit ter nome");
            return;
        }
        let all = r.st.staged() == 0;
        if r.st.files.is_empty() && !amend && midway.is_none() {
            self.info("Não há mudanças para guardar");
            return;
        }
        let risky: Vec<String> =
            r.st.files
                .iter()
                .filter(|f| (all || f.staged != Staged::No) && matches!(f.kind, Kind::Untracked | Kind::Added) && smells_secret(&f.path))
                .map(|f| f.path.clone())
                .collect();
        if !risky.is_empty() {
            self.modal = Some(
                Modal::new("Tem arquivo que parece guardar senha", "Depois que uma senha vai para o GitHub, tirar de lá não basta: ela precisa ser trocada.")
                    .warn()
                    .detail(&risky.join("\n"))
                    .cancel("Cancelar")
                    .button("Incluir assim mesmo", Look::Danger, move |a, _| a.commit_now(id, push, all)),
            );
            return;
        }
        self.commit_now(id, push, all);
    }

    fn commit_now(&mut self, id: u32, push: bool, all: bool) {
        let Some(r) = self.repo_of(id) else { return };
        r.committing = true;
        let (msg, amend, merge) = (r.msg.text().trim().to_owned(), r.amend, r.st.midway == Some(Midway::Merge));
        let title = msg.lines().next().unwrap_or("").to_owned();
        self.git_try(
            id,
            move |p| {
                if merge && msg.is_empty() {
                    if all {
                        git::stage_everything(p)?;
                    }
                    return git::finish_midway(p, Midway::Merge, false);
                }
                git::commit(p, &msg, all && !amend, amend)
            },
            move |a, ()| {
                if let Some(r) = a.repo_of(id) {
                    r.committing = false;
                    r.msg.load("");
                    r.amend = false;
                }
                if push {
                    a.push_in(id, false);
                } else if amend {
                    a.good_in(id, "Último commit emendado");
                } else {
                    a.good_in(id, if title.is_empty() { "Commit feito".into() } else { format!("Commit feito: {title}") });
                }
            },
            move |a, e| {
                if let Some(r) = a.repo_of(id) {
                    r.committing = false;
                }
                if e.title == git::NO_NAME {
                    a.ask_identity(id, push, all, "");
                } else {
                    // O commit saiu; o que bateu foram as mudanças que estavam separadas.
                    if e.fix == Fix::Clash
                        && let Some(r) = a.repo_of(id)
                    {
                        r.msg.load("");
                    }
                    a.fail_in(id, e);
                }
            },
        );
    }

    /// Primeiro commit neste computador: o git precisa de nome e e-mail.
    fn ask_identity(&mut self, id: u32, push: bool, all: bool, typed: &str) {
        self.modal = Some(
            Modal::new(
                "Quem está fazendo este commit?",
                "O git grava nome e e-mail em cada commit. É só dizer uma vez neste computador. Os dois aparecem para quem vê o projeto no GitHub.",
            )
            .field(typed, "Seu Nome <voce@exemplo.com>")
            .cancel("Cancelar")
            .button("Guardar e fazer o commit", Look::Primary, move |a, s| {
                let Some((name, mail)) = read_identity(s) else {
                    a.info("Escreva o nome e o e-mail, assim: Maria Silva <maria@exemplo.com>");
                    a.ask_identity(id, push, all, s);
                    return;
                };
                a.git_in(id, move |_| git::set_identity(&name, &mail), move |a, ()| a.commit_now(id, push, all));
            }),
        );
    }

    pub fn set_amend(&mut self, on: bool) {
        let id = self.cur_id();
        let Some(r) = self.repo_mut() else { return };
        r.amend = on;
        if on && r.msg.is_blank() {
            self.git_do(git::last_message, move |a, m| {
                if let Some(r) = a.repo_of(id)
                    && r.msg.is_blank()
                {
                    r.msg.load(&m);
                }
            });
        }
        self.focus = Focus::Commit;
    }

    pub fn uncommit(&mut self) {
        let id = self.cur_id();
        self.git_do(git::uncommit, move |a, m| {
            if let Some(r) = a.repo_of(id)
                && r.msg.is_blank()
            {
                r.msg.load(&m);
            }
            a.good_in(id, "Último commit desfeito. As mudanças continuam aqui, prontas para um novo");
        });
    }

    pub fn abort_midway(&mut self) {
        let id = self.cur_id();
        let Some(m) = self.repo().and_then(|r| r.st.midway) else { return };
        self.modal = Some(
            Modal::new("Cancelar e voltar ao que era antes?", "O que você já resolveu dos conflitos se perde.").warn().cancel("Continuar resolvendo").button(
                "Voltar ao que era",
                Look::Danger,
                move |a, _| {
                    a.git_in(
                        id,
                        move |p| git::finish_midway(p, m, true),
                        move |a, ()| {
                            a.check_files();
                            a.good_in(id, "Voltou ao que era antes");
                        },
                    );
                },
            ),
        );
    }

    // ---- internet ----

    pub fn net(
        &mut self,
        id: u32,
        name: &'static str,
        quiet: bool,
        work: impl FnOnce(&Place, &Arc<Progress>) -> Res<()> + Send + 'static,
        done: impl FnOnce(&mut App) + Send + 'static,
    ) {
        let jobs = self.jobs.clone();
        let Some(r) = self.repo_of(id) else { return };
        if r.op.as_ref().is_some_and(|o| !o.quiet) {
            return;
        }
        let ask = guard::pending(&r.place.top);
        if !ask.is_empty() {
            // A conferida automática não pergunta nada: só não acontece.
            if !quiet {
                self.ask_rely(id, ask, move |a| a.net(id, name, quiet, work, done));
            }
            return;
        }
        let Some(r) = self.repo_of(id) else { return };
        let pr = Arc::new(Progress::default());
        r.op = Some(Op { name, pr: pr.clone(), since: Instant::now(), quiet });
        let p = r.place.clone();
        let mine = pr.clone();
        jobs.run(
            move || work(&p, &pr),
            move |a, res| {
                if let Some(r) = a.repo_of(id) {
                    // Outra operação pode ter tomado o lugar desta.
                    if r.op.as_ref().is_some_and(|o| Arc::ptr_eq(&o.pr, &mine)) {
                        r.op = None;
                    }
                }
                match res {
                    Ok(()) => done(a),
                    Err(e) if !quiet => a.fail_in(id, e),
                    Err(_) => {}
                }
                a.check_files();
                a.refresh(id);
            },
        );
    }

    pub fn fetch(&mut self, id: u32, quiet: bool) {
        if let Some(r) = self.repo_of(id) {
            r.fetch_try = Instant::now();
        }
        self.net(
            id,
            "Fetch",
            quiet,
            move |p, pr| git::fetch(p, pr, quiet),
            move |a| {
                let Some(r) = a.repo_of(id) else { return };
                r.fetched = Some(git::now());
                if !quiet {
                    let p = r.place.clone();
                    a.jobs.run(
                        move || git::status_brief(&p.top),
                        move |a, st| {
                            let Ok(st) = st else { return };
                            let msg = match (st.behind, st.ahead) {
                                _ if st.upstream.is_none() => "Conferido. Este ramo ainda não está no GitHub".to_owned(),
                                (0, 0) => "Nada novo no GitHub: está em dia".to_owned(),
                                (0, n) => format!("Nada novo no GitHub. Falta enviar {}", plural(n as usize, "commit seu", "commits seus")),
                                (n, _) => format!("{} no GitHub para puxar", plural(n as usize, "commit novo", "commits novos")),
                            };
                            a.good_in(id, msg);
                        },
                    );
                }
            },
        );
    }

    pub fn pull(&mut self, rebase: Option<bool>, stash: bool) {
        self.pull_in(self.cur_id(), rebase, stash);
    }
    pub fn pull_in(&mut self, id: u32, rebase: Option<bool>, stash: bool) {
        let rebase = rebase.unwrap_or(self.set.rebase);
        let Some(r) = self.repo_of(id) else { return };
        if r.st.upstream.is_none() {
            self.info("Este ramo ainda não existe no GitHub, então não há o que puxar");
            return;
        }
        let n = r.st.behind;
        self.net(
            id,
            "Pull",
            false,
            move |p, pr| git::pull(p, pr, rebase, stash),
            move |a| {
                if let Some(r) = a.repo_of(id) {
                    r.fetched = Some(git::now());
                }
                a.good_in(
                    id,
                    if n > 0 { format!("{} do GitHub", plural(n as usize, "commit puxado", "commits puxados")) } else { "Pull feito: está em dia".into() },
                );
            },
        );
    }

    pub fn push(&mut self, force: bool) {
        self.push_in(self.cur_id(), force);
    }
    pub fn push_in(&mut self, id: u32, force: bool) {
        let Some(r) = self.repo_of(id) else { return };
        let (st, remote) = (r.st.clone(), r.remote);
        if st.empty {
            self.info("Faça o primeiro commit antes de enviar");
            return;
        }
        if !remote {
            if self.cur_id() == id {
                self.publish_repo();
            } else {
                let s = self.named(id, "o commit ficou só no computador, porque o projeto ainda não está no GitHub");
                self.info(s);
            }
            return;
        }
        let new = st.upstream.is_none() || st.gone;
        self.net(
            id,
            "Push",
            false,
            move |p, pr| git::push(p, pr, &st, force),
            move |a| {
                let branch = a.repo_of(id).map(|r| r.branch()).unwrap_or_default();
                if new {
                    let title = a.named(id, format!("Ramo {branch} publicado no GitHub"));
                    a.toast(Toast::new(Tone::Good, title).action("Criar pull request", move |a| a.open_pr_in(id)));
                } else {
                    a.good_in(id, "Enviado para o GitHub");
                }
            },
        );
    }

    pub fn ask_force_push(&mut self) {
        let id = self.cur_id();
        self.modal = Some(
            Modal::new("Enviar à força?", "O GitHub passa a ter exatamente o que está aqui, e o que só existe lá se perde. Se alguém enviou algo novo que você ainda não viu, o git recusa.")
                .warn()
                .cancel("Cancelar")
                .button("Enviar à força", Look::Danger, move |a, _| a.push_in(id, true)),
        );
    }

    /// Puxa e depois envia.
    pub fn sync(&mut self) {
        self.sync_in(self.cur_id());
    }
    pub fn sync_in(&mut self, id: u32) {
        let rebase = self.set.rebase;
        let Some(r) = self.repo_of(id) else { return };
        let st = r.st.clone();
        self.net(
            id,
            "Sincronizar",
            false,
            move |p, pr| {
                git::pull(p, pr, rebase, true)?;
                git::push(p, pr, &st, false)
            },
            move |a| a.good_in(id, "Em dia com o GitHub: puxado e enviado"),
        );
    }

    pub fn cancel_op(&mut self) {
        if let Some(o) = self.repo().and_then(|r| r.op.as_ref()) {
            let pr = o.pr.clone();
            std::thread::spawn(move || pr.cancel());
        }
    }

    // ---- ramos ----

    pub fn pick_branch(&mut self) {
        let Some(r) = self.repo() else { return };
        let p = r.place.clone();
        let mut k = Picker::new(Pick::Branches, "Trocar de ramo, ou digite um nome novo para criar", Vec::new());
        k.tall = true;
        k.loading = true;
        k.tabs = vec![(Pick::Branches, "Ramos"), (Pick::Worktrees, "Cópias de trabalho"), (Pick::Stashes, "Guardados")];
        k.empty = "Nenhum ramo com esse nome".into();
        k.tag = self.fresh_id();
        let tag = k.tag;
        self.picker = Some(k);
        self.jobs.run(
            move || git::branches(&p),
            move |a, v| match v {
                Ok(v) => a.fill_branches(v, tag),
                Err(e) => a.fail(e),
            },
        );
    }

    fn fill_branches(&mut self, v: Vec<Branch>, tag: u64) {
        let now = git::now();
        let accent = self.ui.t.accent;
        let Some(k) = self.picker.as_mut().filter(|k| k.tag == tag) else { return };
        let names: std::collections::HashSet<String> = v.iter().map(|b| b.name.to_lowercase()).collect();
        let items = v
            .into_iter()
            .map(|b| {
                let place = match (&b.at, b.remote) {
                    (Some(p), _) => format!("aberto em {}  ·  ", p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())),
                    (None, true) => "só no GitHub  ·  ".into(),
                    _ => String::new(),
                };
                let (title, right, sub) = (b.name.clone(), git::ago(b.when, now), format!("{place}{}  ·  {}", b.author, b.subject));
                let ic = if b.at.is_some() {
                    icon::I_FOLDER_GIT_2
                } else if b.remote {
                    icon::I_GLOBE
                } else {
                    icon::I_GIT_BRANCH
                };
                let cur = b.current;
                let del = b.name.clone();
                let mut it = Item::new(title, move |a| a.switch_to(b.clone())).icon(ic).sub(sub).right(right).checked(cur);
                if cur {
                    let old = del.clone();
                    return it.color(accent).extra(icon::I_PENCIL, "Mudar o nome deste ramo", move |a| a.ask_rename_branch(&old));
                }
                let from = del.clone();
                it = it.extra(icon::I_GIT_MERGE, "Juntar este ramo no que está aberto", move |a| a.ask_merge(from.clone()));
                if ic == icon::I_GIT_BRANCH {
                    it = it.extra(icon::I_TRASH, "Apagar este ramo do computador", move |a| a.ask_delete_branch(del.clone()));
                }
                it
            })
            .collect();
        k.set_items(items);
        k.from_text = Some(std::rc::Rc::new(move |s: &str| {
            let name = branch_name(s);
            (!name.is_empty() && !names.contains(&name.to_lowercase())).then(|| {
                let n = name.clone();
                Item::new(format!("Criar o ramo {name}"), move |a| a.create_branch(n.clone()))
                    .icon(icon::I_GIT_BRANCH_PLUS)
                    .sub("A partir de onde você está agora, com as mudanças junto")
            })
        }));
    }

    pub fn create_branch(&mut self, name: String) {
        let (id, n) = (self.cur_id(), name.clone());
        self.git_in(id, move |p| git::create_branch(p, &n), move |a, ()| a.good_in(id, format!("Ramo {name} criado")));
    }

    /// Lista para escolher que ramo entra no que está aberto.
    pub fn pick_merge(&mut self) {
        let Some(r) = self.repo() else { return };
        let p = r.place.clone();
        let mut k = Picker::new(Pick::Other, &format!("Juntar qual ramo em {}?", r.branch()), Vec::new());
        k.tall = true;
        k.loading = true;
        k.empty = "Nenhum outro ramo com esse nome".into();
        k.tag = self.fresh_id();
        let tag = k.tag;
        self.picker = Some(k);
        self.jobs.run(
            move || git::branches(&p),
            move |a, v| match v {
                Ok(v) => {
                    let now = git::now();
                    let Some(k) = a.picker.as_mut().filter(|k| k.tag == tag) else { return };
                    let items = v
                        .into_iter()
                        .filter(|b| !b.current)
                        .map(|b| {
                            let n = b.name.clone();
                            Item::new(b.name, move |a| a.ask_merge(n.clone()))
                                .icon(icon::I_GIT_MERGE)
                                .sub(format!("{}  ·  {}", b.author, b.subject))
                                .right(git::ago(b.when, now))
                        })
                        .collect();
                    k.set_items(items);
                }
                Err(e) => a.fail(e),
            },
        );
    }

    pub fn rename_branch(&mut self) {
        match self.repo().map(|r| r.st.branch.clone()) {
            Some(Some(b)) => self.ask_rename_branch(&b),
            Some(None) => self.info("O projeto está parado em um commit, fora de qualquer ramo"),
            None => {}
        }
    }

    fn ask_rename_branch(&mut self, old: &str) {
        let id = self.cur_id();
        let was = old.to_owned();
        self.modal = Some(
            Modal::new("Novo nome do ramo", "Muda só no seu computador. Se ele já foi enviado, o próximo envio cria o ramo com o nome novo no GitHub.")
                .field(old, "Nome do ramo")
                .cancel("Cancelar")
                .button("Mudar o nome", Look::Primary, move |a, s| {
                    let n = branch_name(s);
                    if n.is_empty() || n == was {
                        return;
                    }
                    let m = n.clone();
                    a.git_in(id, move |p| git::rename_branch(p, &n), move |a, ()| a.good_in(id, format!("O ramo agora se chama {m}")));
                }),
        );
    }

    /// Junta outro ramo no que está aberto.
    fn ask_merge(&mut self, from: String) {
        let id = self.cur_id();
        let Some(r) = self.repo() else { return };
        let here = r.branch();
        self.modal = Some(
            Modal::new(format!("Juntar {from} em {here}?"), format!("Os commits de {from} entram em {here}, só no seu computador, até você enviar. Se os dois lados mudaram o mesmo trecho, o Turbo mostra onde escolher."))
                .cancel("Cancelar")
                .button("Juntar", Look::Primary, move |a, _| {
                    let n = from.clone();
                    a.git_in(id, move |p| git::merge(p, &n), move |a, some| {
                        a.check_files();
                        a.good_in(id, if some { format!("{from} juntado em {here}") } else { format!("Nada a juntar: {here} já tem tudo o que há em {from}") });
                    });
                }),
        );
    }

    pub fn switch_to(&mut self, b: Branch) {
        if b.current {
            return;
        }
        if let Some(at) = &b.at {
            // O git não deixa o mesmo ramo em duas pastas: vai para a pasta onde ele já está.
            self.open_project(at);
            return;
        }
        let id = self.cur_id();
        let name = b.name.split_once('/').filter(|_| b.remote).map_or(b.name.clone(), |x| x.1.to_owned());
        let again = b.clone();
        self.git_try(
            id,
            move |p| git::switch(p, &b),
            move |a, ()| {
                a.check_files();
                a.good_in(id, format!("Agora no ramo {name}"));
            },
            move |a, e| {
                if e.fix != Fix::StashPull {
                    a.fail_in(id, e);
                    return;
                }
                a.modal = Some(
                    Modal::new(
                        "Suas mudanças atrapalham a troca",
                        "Os mesmos arquivos são diferentes no outro ramo. Posso guardar o que você mudou e trocar; depois é só devolver em Guardados.",
                    )
                    .warn()
                    .cancel("Cancelar")
                    .button("Guardar e trocar", Look::Primary, move |a, _| {
                        let n = again.name.clone();
                        a.git_in(
                            id,
                            move |p| {
                                git::stash_push(p, &format!("antes de ir para {}", again.name))?;
                                git::switch(p, &again)
                            },
                            move |a, ()| {
                                a.check_files();
                                a.good_in(id, format!("Agora no ramo {n}. O que você tinha mudado está em Guardados"));
                            },
                        );
                    }),
                );
            },
        );
    }

    fn ask_delete_branch(&mut self, name: String) {
        let id = self.cur_id();
        self.modal = Some(
            Modal::new(
                format!("Apagar o ramo {name}?"),
                "Só deste computador. Se ele tiver algum commit que não está em outro lugar, o git recusa e nada se perde.",
            )
            .warn()
            .cancel("Cancelar")
            .button("Apagar", Look::Danger, move |a, _| {
                let n = name.clone();
                a.git_try(
                    id,
                    move |p| git::delete_branch(p, &n),
                    move |a, ()| a.good_in(id, format!("Ramo {name} apagado")),
                    move |a, e| {
                        if e.detail.contains("not fully merged") {
                            a.bad("Não apaguei: esse ramo tem trabalho que não está em nenhum outro lugar");
                        } else {
                            a.fail_in(id, e);
                        }
                    },
                );
            }),
        );
    }

    // ---- cópias de trabalho ----

    pub fn pick_worktree(&mut self) {
        let Some(r) = self.repo() else { return };
        let (p, here) = (r.place.clone(), r.place.top.clone());
        let mut k = Picker::new(Pick::Worktrees, "Abrir uma cópia de trabalho, ou digite um nome para criar", Vec::new());
        k.tall = true;
        k.loading = true;
        k.tabs = vec![(Pick::Branches, "Ramos"), (Pick::Worktrees, "Cópias de trabalho"), (Pick::Stashes, "Guardados")];
        k.empty = "Nenhuma cópia com esse nome".into();
        k.tag = self.fresh_id();
        let tag = k.tag;
        self.picker = Some(k);
        self.jobs.run(
            move || {
                let main = git::worktrees(&p)?;
                let ago = git::branches(&p).unwrap_or_default();
                Ok((main, ago))
            },
            move |a, v: Res<_>| match v {
                Ok((v, br)) => {
                    let now = git::now();
                    let Some(k) = a.picker.as_mut().filter(|k| k.tag == tag) else { return };
                    let base = v.first().map(|w: &git::Worktree| w.path.clone()).unwrap_or_default();
                    let items = v
                        .into_iter()
                        .map(|w| {
                            let name = w.path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                            let when = w.branch.as_ref().and_then(|b| br.iter().find(|x| x.name == *b)).map_or(String::new(), |b| git::ago(b.when, now));
                            let sub = format!(
                                "{}{}",
                                w.branch.clone().unwrap_or_else(|| "fora de um ramo".into()),
                                if w.missing { "  ·  a pasta sumiu" } else { "" }
                            );
                            let (open, del) = (w.path.clone(), w.path.clone());
                            let mut it = Item::new(name, move |a| a.open_project(&open))
                                .icon(if w.main { icon::I_FOLDER_GIT } else { icon::I_FOLDER_GIT_2 })
                                .sub(sub)
                                .right(when)
                                .checked(same(&w.path, &here));
                            if !w.main {
                                it = it.extra(icon::I_TRASH, "Tirar esta cópia do computador", move |a| a.ask_remove_worktree(del.clone()));
                            }
                            it
                        })
                        .collect();
                    k.set_items(items);
                    k.from_text = Some(std::rc::Rc::new(move |s: &str| {
                        let name = branch_name(s);
                        (!name.is_empty()).then(|| {
                            let dir = base.with_file_name(format!(
                                "{}-{}",
                                base.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()),
                                name.replace('/', "-")
                            ));
                            let (n, d) = (name.clone(), dir.clone());
                            Item::new(format!("Criar a cópia {name}"), move |a| a.create_worktree(n.clone(), d.clone()))
                                .icon(icon::I_FOLDER_PLUS)
                                .sub(format!("Ramo novo em {}", dir.display()))
                        })
                    }));
                }
                Err(e) => a.fail(e),
            },
        );
    }

    fn create_worktree(&mut self, name: String, dir: PathBuf) {
        self.info(format!("Criando a cópia {name}…"));
        let d = dir.clone();
        self.git_do(
            move |p| {
                let known = git::branches(p)?.iter().any(|b| !b.remote && b.name == name);
                git::add_worktree(p, &d, &name, !known)
            },
            move |a, ()| a.open_project(&dir),
        );
    }

    fn ask_remove_worktree(&mut self, dir: PathBuf) {
        let Some(place) = self.repo().map(|r| r.place.clone()) else { return };
        let name = dir.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        self.modal = Some(
            Modal::new(
                format!("Tirar a cópia {name}?"),
                "A pasta sai do computador e o ramo continua existindo. Se houver algo sem commit lá dentro, o git recusa e nada se perde.",
            )
            .warn()
            .cancel("Cancelar")
            .button("Tirar", Look::Danger, move |a, _| a.remove_worktree(place, dir)),
        );
    }

    fn remove_worktree(&mut self, place: Place, dir: PathBuf) {
        // Uma aba aberta nesta pasta segura os arquivos dela.
        let ids: Vec<u32> = self.spaces.iter().filter(|s| inside(&dir, &s.path).is_some()).map(|s| s.id).collect();
        for id in ids {
            self.drop_project(id);
        }
        let name = dir.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        self.info(format!("Tirando {name} do computador…"));
        self.jobs.run(
            move || {
                // Só mexe quando ninguém mais está usando a pasta: apagar pela metade seria pior.
                let t = Instant::now();
                while dir.exists() && !sys::is_free(&dir) {
                    if t.elapsed() > Duration::from_secs(4) {
                        return Err(Fail::new("Outro programa está usando essa pasta. Feche o que estiver aberto nela e tente de novo"));
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
                git::remove_worktree(&place, &dir)
            },
            move |a, r| match r {
                Ok(()) => {
                    a.good(format!("{name} saiu do computador"));
                    crate::garage::rescan(a);
                }
                Err(e) => a.fail(e),
            },
        );
    }

    // ---- guardados ----

    pub fn pick_stash(&mut self) {
        let Some(r) = self.repo() else { return };
        let p = r.place.clone();
        let mut k = Picker::new(Pick::Stashes, "Devolver mudanças guardadas", Vec::new());
        k.tall = true;
        k.loading = true;
        k.tabs = vec![(Pick::Branches, "Ramos"), (Pick::Worktrees, "Cópias de trabalho"), (Pick::Stashes, "Guardados")];
        k.empty = "Nada guardado".into();
        k.foot = "Enter devolve as mudanças para a pasta. O olho mostra o que tem dentro".into();
        k.tag = self.fresh_id();
        let tag = k.tag;
        self.picker = Some(k);
        self.jobs.run(
            move || git::stashes(&p),
            move |a, v| match v {
                Ok(v) => {
                    let now = git::now();
                    let Some(k) = a.picker.as_mut().filter(|k| k.tag == tag) else { return };
                    let items = v
                        .into_iter()
                        .map(|s| {
                            let title = if s.text.is_empty() { "Mudanças sem nome".to_owned() } else { s.text.clone() };
                            let (pop, see, del) = (s.id.clone(), s.id.clone(), s.id);
                            let (t1, t2) = (title.clone(), title.clone());
                            Item::new(title, move |a| a.give_back(pop.clone()))
                                .icon(icon::I_ARCHIVE)
                                .sub(if s.branch.is_empty() { String::new() } else { format!("guardado no ramo {}", s.branch) })
                                .right(git::ago(s.when, now))
                                .extra(icon::I_EYE, "Ver o que tem dentro", move |a| {
                                    a.picker = None;
                                    a.open_diff(What::Stash(see.clone()), &t1, None);
                                })
                                .extra(icon::I_TRASH, "Jogar fora", move |a| a.ask_drop_stash(del.clone(), &t2))
                        })
                        .collect();
                    k.set_items(items);
                }
                Err(e) => a.fail(e),
            },
        );
    }

    /// Devolve o que estava guardado para a pasta.
    fn give_back(&mut self, code: String) {
        let id = self.cur_id();
        self.git_in(
            id,
            move |p| git::stash_pop(p, &code),
            move |a, ()| {
                a.check_files();
                a.good_in(id, "Mudanças devolvidas para a pasta");
            },
        );
    }

    fn ask_drop_stash(&mut self, code: String, title: &str) {
        let id = self.cur_id();
        self.modal = Some(
            Modal::new(format!("Jogar fora \"{title}\"?"), "O que está guardado aí some de vez, sem passar pela Lixeira.").warn().cancel("Cancelar").button(
                "Jogar fora",
                Look::Danger,
                move |a, _| {
                    a.git_in(id, move |p| git::stash_drop(p, &code), move |a, ()| a.good_in(id, "Guardado jogado fora"));
                },
            ),
        );
    }

    pub fn ask_stash(&mut self) {
        let id = self.cur_id();
        let Some(r) = self.repo() else { return };
        // Já vem com um nome que ajuda a achar. Quem quiser outro só digita por cima.
        let Some(first) = r.st.files.first().map(|f| f.path.rsplit('/').next().unwrap_or(&f.path)) else {
            self.info("Não há mudanças para guardar");
            return;
        };
        let name = if r.st.files.len() == 1 { first.to_owned() } else { format!("{first} e mais {}", r.st.files.len() - 1) };
        self.modal = Some(
            Modal::new("Guardar as mudanças para depois?", "A pasta volta ao último commit e o que você mudou fica em Guardados, para devolver quando quiser.")
                .field(&name, "Um nome para achar depois")
                .cancel("Cancelar")
                .button("Guardar", Look::Primary, move |a, name| {
                    let n = name.to_owned();
                    a.git_in(
                        id,
                        move |p| git::stash_push(p, &n),
                        move |a, code| {
                            a.check_files();
                            let title = a.named(id, "Mudanças guardadas");
                            a.toast(Toast::new(Tone::Good, title).action("Devolver", move |a| {
                                a.git_in(id, move |p| git::stash_pop(p, &code), |a, ()| a.check_files());
                            }));
                        },
                    );
                }),
        );
    }

    // ---- internet: páginas ----

    pub fn open_web(&mut self) {
        let Some(r) = self.repo() else { return };
        match (&r.web, &r.st.branch) {
            (Some(w), Some(b)) if r.st.upstream.is_some() && !r.st.gone => sys::open_external(format!("{w}/tree/{b}")),
            (Some(w), _) => sys::open_external(w),
            _ => self.info("Este projeto ainda não está no GitHub"),
        }
    }
    pub fn open_pr(&mut self) {
        self.open_pr_in(self.cur_id());
    }
    fn open_pr_in(&mut self, id: u32) {
        let Some(r) = self.repo_of(id) else { return };
        if let (Some(w), Some(b)) = (&r.web, &r.st.branch) {
            sys::open_external(format!("{w}/compare/{b}?expand=1"));
        }
    }
    pub fn open_commit_web(&mut self, id: &str) {
        if let Some(w) = self.repo().and_then(|r| r.web.as_ref()) {
            sys::open_external(format!("{w}/commit/{id}"));
        }
    }

    // ---- chegou aviso do vigia ----

    pub fn disk_changed(&mut self, id: u32, paths: Vec<String>, in_git: bool) {
        let cur = self.cur_id() == id && self.page == Page::Work;
        let Some(s) = self.by_id(id) else { return };
        let pre = s.repo.as_ref().map_or(String::new(), |r| r.pre.replace('/', "\\"));
        let work: Vec<String> =
            paths.iter().filter(|p| !p.starts_with(".git\\") && *p != ".git").filter_map(|p| p.strip_prefix(pre.as_str())).map(str::to_owned).collect();
        if !in_git && (!work.is_empty() || paths.is_empty()) {
            s.tree.changed(&work);
            s.files = None;
        }
        if let Some(r) = &mut s.repo {
            // Fora da vista não precisa de pressa.
            let wait = if cur { Duration::from_millis(40).max(r.took / 2) } else { Duration::from_millis(2500) };
            let at = Instant::now() + wait;
            r.due = Some(r.due.map_or(at, |d| d.min(at)));
        } else if paths.iter().any(|p| p == ".git") {
            self.probe(id);
        }
        self.check_files();
    }

    /// A mensagem de commit que está sendo escrita também volta na próxima abertura.
    pub fn note_messages(&mut self) {
        let mut new = false;
        for s in &mut self.spaces {
            let Some(r) = s.repo.as_deref_mut().filter(|r| r.msg_noted != r.msg.version) else { continue };
            r.msg_noted = r.msg.version;
            // A do último commit e a que o git sugere numa junção não são da pessoa.
            let own = !r.amend && r.st.midway.is_none();
            new |= self.mem.note(&s.path, &if own { r.msg.text() } else { String::new() });
        }
        if new {
            self.remember();
        }
    }

    /// Trabalho com hora marcada: reler a situação e buscar novidades de tempos em tempos.
    pub fn tick(&mut self) {
        self.note_messages();
        let now = Instant::now();
        let mut due = Vec::new();
        let mut next: Option<Instant> = None;
        for s in &self.spaces {
            if let Some(d) = s.repo.as_ref().and_then(|r| r.due) {
                if d <= now {
                    due.push(s.id);
                } else {
                    next = Some(next.map_or(d, |n| n.min(d)));
                }
            }
        }
        for id in due {
            self.refresh(id);
        }
        if self.set.auto_fetch > 0 && !self.headless {
            let gap = Duration::from_secs(u64::from(self.set.auto_fetch) * 60);
            let mut go = None;
            if let Some(s) = self.now()
                && let Some(r) = &s.repo
                && r.ready
                && r.remote
                && r.op.is_none()
            {
                let old = r.fetched.is_none_or(|f| git::now() - f >= gap.as_secs() as i64);
                let again = r.fetch_try + if r.version < 2 { Duration::from_secs(2) } else { gap };
                if old && now >= again && self.ui.focused_window {
                    go = Some(s.id);
                } else if self.ui.focused_window {
                    next = Some(next.map_or(again.max(now + Duration::from_secs(30)), |n| n.min(again.max(now + Duration::from_secs(30)))));
                }
            }
            if let Some(id) = go {
                self.fetch(id, true);
            }
        }
        for t in [self.update_tick(now), self.draft_tick(now)].into_iter().flatten() {
            next = Some(next.map_or(t, |n| n.min(t)));
        }
        if let Some(n) = next {
            self.ui.wake_at(n);
        }
    }
}

impl Space {
    /// Reabre uma aba da última vez, no fim da fila.
    pub fn restore(&mut self, t: Tab) {
        self.tabs.push(t);
    }

    /// Põe a aba na tela, no lugar da que estava só sendo espiada.
    fn place_tab(&mut self, t: Tab) {
        if t.preview
            && let Some(i) = self.tabs.iter().position(|x| x.preview && !x.dirty())
        {
            self.tabs[i] = t;
            self.tab = i;
            return;
        }
        let i = if self.tabs.is_empty() { 0 } else { self.tab + 1 };
        self.tabs.insert(i, t);
        self.tab = i;
    }
}

fn watch_dir(jobs: &Jobs, id: u32, dir: &Path, in_git: bool) -> Option<Watch> {
    let jobs = jobs.clone();
    watch::start(dir, move |v| {
        // Dentro do miolo do git, só interessa o que muda ramos e situação.
        if in_git && !v.is_empty() && !v.iter().any(|p| !watch::noisy(&format!(".git\\{p}"))) {
            return;
        }
        let j: Job = Box::new(move |a: &mut App| a.disk_changed(id, v, in_git));
        jobs.send(j);
    })
}

/// Caminho limpo: sem barra no fim, sem "\\?\", com a letra do disco maiúscula.
pub fn clean(p: &Path) -> PathBuf {
    let s = p.to_string_lossy().replace('/', "\\");
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s).trim_matches('"');
    let s = if s.len() > 3 { s.trim_end_matches('\\') } else { s };
    let mut c = s.chars();
    match (c.next(), s.as_bytes().get(1)) {
        (Some(d), Some(b':')) => PathBuf::from(format!("{}{}", d.to_ascii_uppercase(), c.as_str())),
        _ => PathBuf::from(s),
    }
}

pub fn same(a: &Path, b: &Path) -> bool {
    clean(a).to_string_lossy().to_lowercase() == clean(b).to_string_lossy().to_lowercase()
}

/// Caminho de `p` a partir de `base`, com "/" e sem ligar para maiúscula. Vazio se for a mesma pasta.
pub fn inside(base: &Path, p: &Path) -> Option<String> {
    let (b, q) = (clean(base).to_string_lossy().to_lowercase(), clean(p).to_string_lossy().into_owned());
    let low = q.to_lowercase();
    let rest = low.strip_prefix(b.trim_end_matches('\\'))?;
    if rest.is_empty() {
        return Some(String::new());
    }
    if !rest.starts_with('\\') {
        return None;
    }
    Some(q.get(q.len().checked_sub(rest.len())? + 1..)?.replace('\\', "/"))
}

/// "Maria Silva <maria@exemplo.com>", em qualquer ordem -> (nome, e-mail).
fn read_identity(s: &str) -> Option<(String, String)> {
    let mail = s.split_whitespace().find(|w| w.contains('@'))?;
    let name = s.replace(mail, " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let mail = mail.trim_matches(['<', '>', ',', ';', '(', ')']);
    let (user, host) = mail.split_once('@')?;
    let name = name.trim_matches(['<', '>', ',', ';', ' ']).to_owned();
    (!user.is_empty() && host.contains('.') && !name.is_empty()).then(|| (name, mail.to_owned()))
}

/// Transforma o que a pessoa digitou em nome de ramo que o git aceita.
pub fn branch_name(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        let c = if c.is_whitespace() { '-' } else { c };
        if c.is_control()
            || "~^:?*[\\\"<>|".contains(c)
            || c == '-' && out.ends_with('-')
            || c == '.' && out.ends_with('.')
            || c == '/' && (out.is_empty() || out.ends_with('/'))
        {
            continue;
        }
        out.push(c);
    }
    let out = out.trim_matches(['-', '.', '/']);
    out.strip_suffix(".lock").unwrap_or(out).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nome_de_ramo_aceitavel() {
        assert_eq!(branch_name("  nova tela  de login "), "nova-tela-de-login");
        assert_eq!(branch_name("feat/ção: x?"), "feat/ção-x");
        assert_eq!(branch_name("//a..b/"), "a.b");
        assert_eq!(branch_name("???"), "");
    }

    #[test]
    fn cheiro_de_senha() {
        for s in [".env", "app/.env.local", "chave.pem", "x/id_rsa", "google-credentials.json"] {
            assert!(smells_secret(s), "{s}");
        }
        for s in [".env.example", "src/environment.ts", "credentials.ts", "README.md"] {
            assert!(!smells_secret(s), "{s}");
        }
    }

    #[test]
    fn caminhos_iguais() {
        assert!(same(Path::new(r"d:\Projetos\X\"), Path::new(r"D:/projetos/x")));
        assert_eq!(clean(Path::new("d:\\")), PathBuf::from("D:\\"));
        assert_eq!(clean(Path::new(r"\\?\D:\a")), PathBuf::from(r"D:\a"));
    }

    #[test]
    fn caminho_dentro_da_pasta() {
        let f = |a: &str, b: &str| inside(Path::new(a), Path::new(b));
        assert_eq!(f(r"D:\Proj", r"d:\proj\Ação\X.ts"), Some("Ação/X.ts".into()));
        assert_eq!(f(r"D:\Proj", r"D:\Proj"), Some(String::new()));
        assert_eq!(f(r"D:\Proj", r"D:\Projeto\a"), None);
        assert_eq!(f(r"D:\", r"D:\a\b"), Some("a/b".into()));
    }

    #[test]
    fn nome_e_email() {
        let ok = Some(("Maria Silva".to_owned(), "maria@exemplo.com".to_owned()));
        assert_eq!(read_identity("Maria Silva <maria@exemplo.com>"), ok);
        assert_eq!(read_identity(" maria@exemplo.com, Maria  Silva"), ok);
        assert_eq!(read_identity("maria@exemplo.com"), None);
        assert_eq!(read_identity("Maria"), None);
    }
}
