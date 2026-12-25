//! Árvore de arquivos do projeto. Lê cada pasta só quando ela é aberta.

use crate::app::{App, Focus};
use crate::geom::Rect;
use crate::git::Kind;
use crate::icon;
use crate::pop::{Acts, Menu};
use crate::ui::{Align, Field, LEFT, RIGHT, Scroll, Ui, vk};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    dir: bool,
}

#[derive(Clone, Debug)]
struct Row {
    path: String,
    depth: i32,
    dir: bool,
    open: bool,
    /// Lugar do nome que está sendo escrito.
    edit: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Naming {
    File,
    Folder,
    Rename,
}

struct Edit {
    what: Naming,
    /// Pasta onde nasce, ou o caminho que muda de nome.
    at: String,
    f: Field,
}

pub struct Tree {
    pub root: PathBuf,
    open: BTreeSet<String>,
    dirs: HashMap<String, Vec<Entry>>,
    rows: Vec<Row>,
    stale: bool,
    pub sel: Option<String>,
    sc: Scroll,
    edit: Option<Edit>,
    ignored: HashSet<String>,
    asked: HashSet<String>,
    reveal: bool,
}

fn parent(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |x| x.0)
}
fn name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}
fn join(dir: &str, n: &str) -> String {
    if dir.is_empty() { n.to_owned() } else { format!("{dir}/{n}") }
}

/// Ordem de gente: "item 2" antes de "item 10", sem ligar para maiúscula.
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let num = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = 0u64;
                    while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                        n = n.saturating_mul(10).saturating_add(u64::from(d));
                        it.next();
                    }
                    n
                };
                let (m, n) = (num(&mut x), num(&mut y));
                if m != n {
                    return m.cmp(&n);
                }
            }
            (Some(p), Some(q)) => {
                let (p, q) = (crate::pop::fold(p), crate::pop::fold(q));
                if p != q {
                    return p.cmp(&q);
                }
                x.next();
                y.next();
            }
        }
    }
}

impl Tree {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            open: BTreeSet::new(),
            dirs: HashMap::new(),
            rows: Vec::new(),
            stale: true,
            sel: None,
            sc: Scroll::default(),
            edit: None,
            ignored: HashSet::new(),
            asked: HashSet::new(),
            reveal: false,
        }
    }

    pub fn full(&self, rel: &str) -> PathBuf {
        if rel.is_empty() { self.root.clone() } else { self.root.join(rel.replace('/', "\\")) }
    }

    fn read(&mut self, rel: &str) {
        let mut v: Vec<Entry> = std::fs::read_dir(self.full(rel))
            .map(|d| {
                d.filter_map(Result::ok)
                    .map(|e| Entry { name: e.file_name().to_string_lossy().into_owned(), dir: e.path().is_dir() })
                    .filter(|e| e.name != ".git")
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| natural(&a.name, &b.name)));
        self.dirs.insert(rel.to_owned(), v);
    }

    /// Algo mudou no disco. Lista vazia: relê tudo o que está aberto.
    pub fn changed(&mut self, paths: &[String]) {
        if paths.is_empty() {
            self.dirs.clear();
            self.asked.clear();
        }
        for p in paths {
            let p = p.replace('\\', "/");
            let d = parent(&p).to_owned();
            if self.dirs.remove(&d).is_some() {
                self.asked.remove(&d);
            }
        }
        self.stale = true;
    }

    fn rebuild(&mut self) {
        self.stale = false;
        let mut rows = Vec::new();
        self.walk("", 0, &mut rows);
        self.rows = rows;
    }

    fn walk(&mut self, dir: &str, depth: i32, out: &mut Vec<Row>) {
        if !self.dirs.contains_key(dir) {
            self.read(dir);
        }
        if let Some(e) = &self.edit
            && e.what != Naming::Rename
            && e.at == dir
        {
            out.push(Row { path: join(dir, "\0"), depth, dir: e.what == Naming::Folder, open: false, edit: true });
        }
        for e in self.dirs.get(dir).cloned().unwrap_or_default() {
            let path = join(dir, &e.name);
            let open = e.dir && self.open.contains(&path);
            let edit = self.edit.as_ref().is_some_and(|x| x.what == Naming::Rename && x.at == path);
            out.push(Row { path: path.clone(), depth, dir: e.dir, open, edit });
            if open {
                self.walk(&path, depth + 1, out);
            }
        }
    }

    /// Pastas à vista que ainda não se sabe o que o git ignora.
    pub fn unasked(&mut self) -> Vec<String> {
        let mut v = Vec::new();
        for (d, es) in &self.dirs {
            if self.asked.insert(d.clone()) {
                v.extend(es.iter().map(|e| join(d, &e.name)));
            }
        }
        v
    }
    pub fn set_ignored(&mut self, asked: &[String], hit: Vec<String>) {
        for a in asked {
            self.ignored.remove(a);
        }
        self.ignored.extend(hit);
    }

    pub fn select(&mut self, rel: &str) {
        let mut d = parent(rel);
        while !d.is_empty() {
            self.stale |= self.open.insert(d.to_owned());
            d = parent(d);
        }
        self.sel = Some(rel.to_owned());
        self.reveal = true;
    }
    pub fn collapse(&mut self) {
        self.open.clear();
        self.stale = true;
    }

    /// Começa a escrever o nome de um arquivo novo, de uma pasta nova ou de algo que já existe.
    pub fn begin(&mut self, what: Naming) {
        let sel = self.sel.clone().unwrap_or_default();
        let at = if what == Naming::Rename {
            if sel.is_empty() {
                return;
            }
            sel
        } else if self.rows.iter().any(|r| r.path == sel && r.dir) {
            self.open.insert(sel.clone());
            sel
        } else {
            parent(&sel).to_owned()
        };
        let mut f = Field::new(if what == Naming::Rename { name(&at) } else { "" });
        if what == Naming::Rename {
            // Deixa o nome escolhido e a extensão de fora.
            let n = f.text().rfind('.').filter(|i| *i > 0).unwrap_or(f.text().len());
            f.t.set(crate::text::pos(0, 0), false);
            f.t.set(crate::text::pos(0, n), true);
        }
        self.edit = Some(Edit { what, at, f });
        self.stale = true;
        self.reveal = true;
    }

    fn finish(&mut self) -> Result<Option<(String, bool)>, String> {
        let Some(e) = self.edit.take() else { return Ok(None) };
        self.stale = true;
        let n = e.f.text().trim().replace('\\', "/");
        if n.is_empty() {
            return Ok(None);
        }
        if n.split('/').any(|p| p.is_empty() || p == ".." || p.contains(['<', '>', ':', '"', '|', '?', '*'])) {
            return Err("Esse nome tem letras que o Windows não aceita".into());
        }
        let dir = if e.what == Naming::Rename { parent(&e.at) } else { &e.at };
        let rel = join(dir, &n);
        if rel == e.at {
            return Ok(None);
        }
        let to = self.full(&rel);
        // No Windows "Nota.md" e "nota.md" são o mesmo arquivo: trocar só a maiúscula pode.
        if to.exists() && !(e.what == Naming::Rename && rel.to_lowercase() == e.at.to_lowercase()) {
            return Err(format!("Já existe \"{n}\" nesta pasta"));
        }
        let r = (|| {
            if let Some(d) = to.parent() {
                std::fs::create_dir_all(d)?;
            }
            match e.what {
                Naming::File => std::fs::write(&to, b""),
                Naming::Folder => std::fs::create_dir(&to),
                Naming::Rename => std::fs::rename(self.full(&e.at), &to),
            }
        })();
        r.map_err(|e| format!("O Windows não deixou: {e}"))?;
        self.changed(&[]);
        self.select(&rel);
        Ok(Some((rel, e.what == Naming::File)))
    }

    pub fn draw(&mut self, ui: &mut Ui, acts: &mut Acts, r: Rect, focused: bool, marks: &HashMap<String, Kind>) {
        if self.stale {
            self.rebuild();
        }
        let rh = ui.s(26);
        let mut r = r;
        let mut head = r.cut_top(ui.s(32));
        ui.g.rect(Rect::new(head.x, head.bottom() - 1, head.w, 1), ui.t.border_soft);
        head.cut_left(ui.s(12));
        head.cut_right(ui.s(6));
        for (i, tip, k) in [(icon::I_ROWS_2, "Fechar todas as pastas", 0), (icon::I_FOLDER_PLUS, "Nova pasta", 1), (icon::I_FILE_PLUS, "Novo arquivo", 2)] {
            if ui.icon_btn(head.cut_right(ui.s(26)).centered(ui.s(24), ui.s(24)), i, false, tip, "") {
                match k {
                    0 => self.collapse(),
                    1 => self.begin(Naming::Folder),
                    _ => self.begin(Naming::File),
                }
                acts.add(|a| a.focus = Focus::Tree);
                ui.again = true;
            }
        }
        let title = self.root.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let st = ui.bold(ui.t.text);
        ui.text_in(head, &title, st, Align::Left);

        if focused {
            self.keys(ui, acts, (r.h / rh).max(1) as usize);
        }
        if self.stale {
            self.rebuild();
        }
        let content = self.rows.len() as i32 * rh + ui.s(40);
        if std::mem::take(&mut self.reveal) {
            let want =
                if self.edit.is_some() { self.rows.iter().position(|x| x.edit) } else { self.rows.iter().position(|x| Some(&x.path) == self.sel.as_ref()) };
            if let Some(i) = want {
                let i = i as i32;
                self.sc.reveal((i * rh - rh) as f32, ((i + 2) * rh) as f32, r.h as f32);
            }
        }
        let off = ui.scroll(&mut self.sc, r, content);
        ui.g.push_clip(r);
        let first = (off / rh).max(0) as usize;
        let mut click = None;
        let mut end_edit = false;
        for i in first..(first + (r.h / rh) as usize + 2).min(self.rows.len()) {
            let row = self.rows[i].clone();
            let b = Rect::new(r.x, r.y + i as i32 * rh - off, r.w, rh);
            let picked = Some(&row.path) == self.sel.as_ref();
            if picked && !row.edit {
                let inner = b.inset(ui.s(4), 0);
                if focused {
                    ui.g.round_border(inner, ui.s(4), ui.t.picked, ui.t.picked_border, 1);
                } else {
                    ui.g.round(inner, ui.s(4), ui.t.active);
                }
            } else if ui.over(b) && !row.edit {
                ui.g.round(b.inset(ui.s(4), 0), ui.s(4), ui.t.hover);
            }
            let step = ui.s(18);
            for d in 0..row.depth {
                ui.g.rect(Rect::new(b.x + ui.s(20) + d * step, b.y, 1, b.h), ui.t.guide);
            }
            let mut c = b;
            c.cut_left(ui.s(12) + row.depth * step);
            c.cut_right(ui.s(12));
            let n = if row.edit { "" } else { name(&row.path) };
            let hidden = self.is_ignored(&row.path);
            let ic = if row.dir { icon::for_folder(n, row.open) } else { icon::for_file(n) };
            ui.file_icon(c.cut_left(ui.s(17)), ic, hidden);
            c.cut_left(ui.s(6));
            if row.edit {
                let Some(e) = &mut self.edit else { continue };
                let fb = Rect::new(c.x - ui.s(3), c.y + ui.s(1), c.w + ui.s(6), c.h - ui.s(2));
                ui.g.round_border(fb, ui.s(3), ui.t.paper, ui.t.accent, 1);
                let hint = if e.what == Naming::Folder { "nome da pasta" } else { "nome do arquivo" };
                ui.field(fb.inset(ui.s(5), 0), &mut e.f, focused, hint, 14.0);
                if ui.inp.pressed[LEFT] && !b.contains(ui.inp.mx, ui.inp.my) {
                    end_edit = true;
                }
                continue;
            }
            let k = marks.get(&row.path);
            let color = match k {
                _ if hidden => ui.t.faint,
                Some(Kind::Conflict) => ui.t.conflict,
                Some(Kind::Added | Kind::Untracked) => ui.t.added,
                Some(Kind::Deleted) => ui.t.deleted,
                Some(_) => ui.t.modified,
                None => ui.t.text,
            };
            if let Some(k) = k
                && !row.dir
            {
                let l = match k {
                    Kind::Conflict => "!",
                    Kind::Untracked | Kind::Added => "N",
                    Kind::Renamed => "R",
                    _ => "M",
                };
                let st = ui.small(color);
                ui.text_in(c.cut_right(ui.s(14)), l, st, Align::Right);
            }
            let st = ui.st(color);
            ui.text_in(c, n, st, Align::Left);
            if ui.pressed(b) || ui.right_clicked(b) {
                click = Some(row);
            }
        }
        ui.g.pop_clip();
        ui.scrollbar(0x0007_4ee1, &mut self.sc, r, content);
        if end_edit {
            self.end_edit(acts);
        }
        if let Some(row) = click {
            self.sel = Some(row.path.clone());
            acts.add(|a| a.focus = Focus::Tree);
            if ui.inp.pressed[RIGHT] {
                self.menu(ui, acts, &row.path, row.dir);
            } else if row.dir {
                self.toggle(&row.path);
            } else {
                let keep = ui.inp.clicks >= 2;
                acts.add(move |a| a.open_from_tree(&row.path, keep));
            }
            ui.again = true;
        } else if (ui.inp.pressed[LEFT] || ui.inp.pressed[RIGHT]) && ui.over(r) && self.edit.is_none() {
            self.sel = None;
            acts.add(|a| a.focus = Focus::Tree);
            if ui.inp.pressed[RIGHT] {
                self.menu(ui, acts, "", true);
            }
        }
    }

    /// Está numa pasta ignorada, ou é ignorado ele mesmo?
    fn is_ignored(&self, p: &str) -> bool {
        let mut p = p;
        while !p.is_empty() {
            if self.ignored.contains(p) {
                return true;
            }
            p = parent(p);
        }
        false
    }

    fn toggle(&mut self, p: &str) {
        if !self.open.remove(p) {
            self.open.insert(p.to_owned());
        }
        self.stale = true;
    }

    fn end_edit(&mut self, acts: &mut Acts) {
        match self.finish() {
            Ok(Some((rel, true))) => acts.add(move |a| a.open_from_tree(&rel, true)),
            Ok(_) => {}
            Err(e) => acts.add(move |a| a.bad(e)),
        }
    }

    fn keys(&mut self, ui: &mut Ui, acts: &mut Acts, page: usize) {
        if self.edit.is_some() {
            if ui.inp.plain(vk::ENTER) {
                self.end_edit(acts);
            } else if ui.inp.plain(vk::ESC) {
                self.edit = None;
                self.stale = true;
            }
            return;
        }
        let at = self.rows.iter().position(|r| Some(&r.path) == self.sel.as_ref());
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        let mut to = None;
        if ui.inp.plain(vk::DOWN) {
            to = Some(at.map_or(0, |a| (a + 1).min(n - 1)));
        } else if ui.inp.plain(vk::UP) {
            to = Some(at.map_or(0, |a| a.saturating_sub(1)));
        } else if ui.inp.plain(vk::PGDN) {
            to = Some((at.unwrap_or(0) + page).min(n - 1));
        } else if ui.inp.plain(vk::PGUP) {
            to = Some(at.unwrap_or(0).saturating_sub(page));
        } else if ui.inp.plain(vk::HOME) {
            to = Some(0);
        } else if ui.inp.plain(vk::END) {
            to = Some(n - 1);
        }
        if let Some(t) = to {
            self.sel = Some(self.rows[t].path.clone());
            self.reveal = true;
            return;
        }
        let Some(row) = at.map(|a| self.rows[a].clone()) else { return };
        if ui.inp.plain(vk::RIGHT) {
            if row.dir && !row.open {
                self.toggle(&row.path);
            }
        } else if ui.inp.plain(vk::LEFT) {
            if row.dir && row.open {
                self.toggle(&row.path);
            } else if !parent(&row.path).is_empty() {
                self.sel = Some(parent(&row.path).to_owned());
                self.reveal = true;
            }
        } else if ui.inp.plain(vk::ENTER) {
            if row.dir {
                self.toggle(&row.path);
            } else {
                acts.add(move |a| a.open_from_tree(&row.path, true));
            }
        } else if ui.inp.plain(vk::SPACE) {
            if !row.dir {
                acts.add(move |a| a.open_from_tree(&row.path, false));
            }
            ui.inp.text.clear();
        } else if ui.inp.plain(vk::F2) {
            self.begin(Naming::Rename);
        } else if ui.inp.plain(vk::DELETE) {
            acts.add(move |a| a.ask_recycle(row.path));
        }
    }

    fn menu(&self, ui: &Ui, acts: &mut Acts, rel: &str, dir: bool) {
        let (x, y) = (ui.inp.mx, ui.inp.my);
        let full = self.full(rel);
        let rel = rel.to_owned();
        let mut m = Menu::new(x, y);
        let begin = |w: Naming| {
            move |a: &mut App| {
                a.focus = Focus::Tree;
                if let Some(s) = a.now_mut() {
                    s.tree.begin(w);
                }
            }
        };
        if !dir {
            let p = rel.clone();
            m = m.item("Abrir", "Enter", icon::I_FILE, move |a| a.open_from_tree(&p, true));
            let p = full.clone();
            m = m.item("Abrir com o programa padrão", "", icon::I_EXTERNAL_LINK, move |_| crate::sys::open_external(&p)).sep();
        }
        m = m.item("Novo arquivo", "", icon::I_FILE_PLUS, begin(Naming::File)).item("Nova pasta", "", icon::I_FOLDER_PLUS, begin(Naming::Folder)).sep();
        let at = if dir { full.clone() } else { full.parent().map(Path::to_owned).unwrap_or_default() };
        m = m.item("Abrir terminal aqui", "", icon::I_SQUARE_TERMINAL, move |a| a.new_terminal_at(at));
        let p = full.clone();
        m = m.item("Mostrar no Explorador", "", icon::I_FOLDER_SEARCH, move |_| crate::sys::reveal(&p));
        let p = full.to_string_lossy().into_owned();
        m = m.item("Copiar caminho", "", icon::I_COPY, move |_| crate::sys::clipboard_set(&p));
        if !rel.is_empty() {
            let p = rel.clone();
            m = m.plain("Copiar caminho a partir do projeto", "", move |_| crate::sys::clipboard_set(&p)).sep();
            m = m.item("Mudar o nome", "F2", icon::I_PENCIL, begin(Naming::Rename));
            m = m.item("Mandar para a Lixeira", "Delete", icon::I_TRASH, move |a| a.ask_recycle(rel)).danger();
        }
        acts.add(move |a| a.menu = Some(m));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordem_de_gente() {
        let mut v = vec!["item 10", "Item 2", "área", "beta", "item 1"];
        v.sort_by(|a, b| natural(a, b));
        assert_eq!(v, ["área", "beta", "item 1", "Item 2", "item 10"]);
    }

    #[test]
    fn criar_renomear_e_recusar() {
        let d = std::env::temp_dir().join(format!("turbo-arvore-{}", std::process::id()));
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("LEIA.md"), "x").unwrap();
        let mut t = Tree::new(&d);
        t.rebuild();
        assert_eq!(t.rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), ["src", "LEIA.md"], "pastas primeiro");
        t.sel = Some("src".into());
        t.begin(Naming::File);
        t.edit.as_mut().unwrap().f.set("a/novo.rs");
        assert_eq!(t.finish(), Ok(Some(("src/a/novo.rs".into(), true))));
        t.rebuild();
        assert!(t.rows.iter().any(|r| r.path == "src/a/novo.rs"), "abre as pastas até ele");
        t.begin(Naming::Rename);
        t.edit.as_mut().unwrap().f.set("ação.rs");
        t.finish().unwrap();
        assert!(d.join("src/a/ação.rs").exists());
        t.sel = Some("LEIA.md".into());
        t.begin(Naming::Rename);
        t.edit.as_mut().unwrap().f.set("leia.md");
        assert!(t.finish().is_ok(), "trocar só maiúscula pode");
        t.sel = None;
        t.begin(Naming::File);
        t.edit.as_mut().unwrap().f.set("src");
        assert!(t.finish().is_err(), "não passa por cima do que existe");
        t.begin(Naming::File);
        t.edit.as_mut().unwrap().f.set("..\\fora.txt");
        assert!(t.finish().is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
