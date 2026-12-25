//! Comandos, atalhos e a paleta (Ctrl+Shift+P), onde se acha qualquer comando, projeto ou arquivo escrevendo.

use crate::app::{App, Focus, Page, Panel};
use crate::diffview::What;
use crate::garage;
use crate::git;
use crate::icon::{self, Icon};
use crate::pop::{Item, Menu, Modal, Pick, Picker};
use crate::prefs;
use crate::settings::Settings;
use crate::space::Space;
use crate::term;
use crate::ui::{Look, vk};
use crate::win;
use std::path::Path;
use std::sync::Arc;

const C: u8 = 1;
const S: u8 = 2;
const A: u8 = 4;

pub struct Cmd {
    pub name: &'static str,
    icon: Icon,
    keys: &'static [(u16, u8)],
    /// Vale mesmo com o teclado no terminal.
    term: bool,
    ok: fn(&App) -> bool,
    run: fn(&mut App),
}

const fn k(c: char) -> u16 {
    c as u16
}

fn always(_: &App) -> bool {
    true
}
fn open(a: &App) -> bool {
    a.now().is_some()
}
fn repo(a: &App) -> bool {
    a.repo().is_some()
}
fn on_file(a: &App) -> bool {
    a.page_now() == Page::Work && a.now().is_some_and(|s| !s.term_max && s.tabs.get(s.tab).is_some_and(|t| t.file().is_some()))
}
fn on_tab(a: &App) -> bool {
    a.page_now() == Page::Work && a.now().is_some_and(|s| !s.tabs.is_empty())
}
fn in_term(a: &App) -> bool {
    a.page_now() == Page::Work && a.focus == Focus::Term && a.now().is_some_and(|s| !s.terms.is_empty())
}
fn not_term(a: &App) -> bool {
    on_tab(a) && !in_term(a)
}

macro_rules! cmds {
    ($($name:literal, $icon:ident, [$($key:expr),*], $term:literal, $ok:expr, $run:expr;)*) => {
        &[$(Cmd { name: $name, icon: icon::$icon, keys: &[$($key),*], term: $term, ok: $ok, run: $run }),*]
    };
}

pub static CMDS: &[Cmd] = cmds![
    // O F1 também vale, mas fica fora dos menus: programas de ditado e de gravação costumam tomar essa tecla.
    "Todos os comandos", I_COMMAND, [(k('P'), C | S), (vk::F1, 0)], true, always, palette;
    "Ir para arquivo", I_FILE_SEARCH, [(k('P'), C)], true, open, pick_file;
    "Garagem: todos os projetos", I_GAUGE, [(k('H'), C | S)], true, always, App::show_garage;
    "Abrir pasta…", I_FOLDER_OPEN, [(k('O'), C)], false, always, App::ask_folder;
    "Clonar do GitHub…", I_CLOUD_DOWNLOAD, [], false, always, garage::pick_clone;
    "Projeto novo…", I_FOLDER_PLUS, [], false, always, garage::ask_new;
    "Próximo projeto", I_ARROW_RIGHT, [(vk::TAB, C)], true, open, |a| step_project(a, 1);
    "Projeto anterior", I_ARROW_LEFT_RIGHT, [(vk::TAB, C | S)], true, open, |a| step_project(a, -1);
    "Fechar projeto", I_X, [], false, open, |a| a.close_project(a.cur);

    "Fetch: conferir novidades no GitHub", I_REFRESH_CW, [(vk::F5, 0)], true, always, |a| {
        if a.page_now() == Page::Garage {
            garage::fetch_all(a);
        } else if let Some(id) = a.now().map(|s| s.id) {
            a.fetch(id, false);
        }
    };
    "Pull: puxar do GitHub", I_ARROW_DOWN_TO_LINE, [(vk::DOWN, C | S)], true, repo, |a| a.pull(None, false);
    "Push: enviar para o GitHub", I_ARROW_UP_FROM_LINE, [(vk::UP, C | S)], true, repo, |a| a.push(false);
    "Sincronizar: puxar e enviar", I_ARROW_DOWN_UP, [], false, repo, App::sync;
    "Pull com rebase", I_ARROW_DOWN_TO_LINE, [], false, repo, |a| a.pull(Some(true), false);
    "Push à força…", I_ARROW_UP_FROM_LINE, [], false, repo, App::ask_force_push;
    "Fazer commit", I_GIT_COMMIT_HORIZONTAL, [(vk::ENTER, C)], false, commit_here, |a| a.commit(false);
    "Fazer commit e enviar", I_GIT_COMMIT_HORIZONTAL, [(vk::ENTER, C | S)], false, commit_here, |a| a.commit(true);
    "Desfazer o último commit", I_UNDO_2, [], false, repo, App::ask_uncommit;
    "Ver o que mudou", I_FILE_DIFF, [(k('D'), C | S)], true, not_editing, see_changes;
    "Trocar de ramo…", I_GIT_BRANCH, [(k('B'), C | S)], true, repo, App::pick_branch;
    "Juntar outro ramo neste…", I_GIT_MERGE, [], false, repo, App::pick_merge;
    "Mudar o nome do ramo…", I_PENCIL, [], false, repo, App::rename_branch;
    "Cópias de trabalho…", I_FOLDER_GIT_2, [], false, repo, App::pick_worktree;
    "Guardar mudanças para depois…", I_ARCHIVE, [], false, repo, App::ask_stash;
    "Devolver mudanças guardadas…", I_ARCHIVE, [], false, repo, App::pick_stash;
    "Histórico de commits", I_GIT_GRAPH, [], false, repo, see_history;
    "Abrir no GitHub", I_GLOBE, [], false, repo, App::open_web;
    "Criar pull request no GitHub", I_GIT_PULL_REQUEST, [], false, repo, App::open_pr;
    "Publicar o projeto no GitHub…", I_CLOUD_UPLOAD, [], false, not_online, App::publish_repo;

    "Mostrar o painel do Git", I_GIT_BRANCH, [(k('G'), C | S)], true, open, |a| a.toggle_panel(Panel::Git);
    "Mostrar os arquivos", I_LIST_TREE, [(k('E'), C | S)], true, open, |a| a.toggle_panel(Panel::Files);
    "Procurar no projeto", I_SEARCH, [(k('F'), C | S)], true, open, search;
    "Mostrar ou esconder a lateral", I_PANEL_LEFT, [(k('B'), C)], false, open, App::toggle_left;

    "Terminal: mostrar ou esconder", I_SQUARE_TERMINAL, [(k('J'), C), (vk::GRAVE, C)], true, open, App::toggle_term;
    "Novo terminal", I_PLUS, [(vk::GRAVE, C | S)], true, open, |a| a.new_terminal(None, None, None);
    "Só o terminal, ou voltar ao normal", I_MAXIMIZE_2, [(vk::ESC, S)], true, on_tab, |a| {
        if let Some(s) = a.now_mut() {
            s.term_max = !s.term_max;
            s.term_open = true;
        }
        a.back_to_work();
    };
    "Rodar um script do projeto…", I_PLAY, [(k('X'), C | S)], true, open, pick_script;

    "Salvar", I_SAVE, [(k('S'), C)], false, on_file, App::save;
    "Procurar neste arquivo", I_SEARCH, [(k('F'), C)], false, on_file, |a| find(a, false);
    "Trocar texto neste arquivo", I_REPLACE, [(k('H'), C)], false, on_file, |a| find(a, true);
    "Achar o próximo", I_CHEVRON_DOWN, [(vk::F3, 0)], false, on_file, |a| find_next(a, false);
    "Achar o anterior", I_CHEVRON_UP, [(vk::F3, S)], false, on_file, |a| find_next(a, true);
    "Ir para linha…", I_LIST_FILTER, [(k('G'), C)], false, on_file, pick_line;
    "Quebrar linhas compridas", I_TEXT_WRAP, [(k('Z'), A)], false, on_file, flip_wrap;
    "Próxima aba", I_ARROW_RIGHT, [(vk::PGDN, C)], true, open, |a| step_tab(a, 1);
    "Aba anterior", I_ARROW_LEFT_RIGHT, [(vk::PGUP, C)], true, open, |a| step_tab(a, -1);
    "Fechar aba", I_X, [(k('W'), C), (k('W'), C | S)], false, not_term, |a| {
        if let Some(i) = a.now().map(|s| s.tab) {
            a.close_tab(i);
        }
    };
    "Reabrir o arquivo que fechei", I_ROTATE_CCW, [(k('T'), C | S)], false, not_term, reopen;

    "Mudar entre claro e escuro", I_SUN, [(k('L'), C | S)], true, always, App::flip_theme;
    "Aumentar tudo", I_PLUS, [(vk::PLUS, C), (vk::PLUS, C | S)], true, always, |a| a.zoom(1);
    "Diminuir tudo", I_MINUS, [(vk::MINUS, C)], true, always, |a| a.zoom(-1);
    "Tamanho normal", I_ROTATE_CCW, [(k('0'), C)], true, always, |a| a.zoom(0);
    "Tela cheia", I_MAXIMIZE_2, [(vk::F11, 0)], true, always, |_| win::toggle_full();
    "Ajustes", I_SETTINGS, [(vk::COMMA, C)], true, always, prefs::enter;
    "Procurar versão nova do Turbo", I_REFRESH_CW, [], true, always, |a| a.look_for_update(true);
    "Sobre o Turbo", I_INFO, [], true, always, App::about;
    "Abrir o arquivo de ajustes", I_FILE_TEXT, [], false, open, |a| {
        a.set.save();
        a.open_file(&Settings::file(), None, true);
    };
];

pub fn flip_wrap(a: &mut App) {
    if let Some(e) = a.now_mut().and_then(Space::editor) {
        e.wrap = !e.wrap;
    }
}

fn commit_here(a: &App) -> bool {
    repo(a) && a.page_now() == Page::Work && matches!(a.focus, Focus::Commit | Focus::Changes)
}
fn not_online(a: &App) -> bool {
    a.repo().is_some_and(|r| !r.remote)
}
/// No editor de texto Ctrl+Shift+D duplica a linha.
fn not_editing(a: &App) -> bool {
    repo(a) && !(a.focus == Focus::Tab && on_file(a))
}

fn key_name(v: u16, m: u8) -> String {
    let mut s = String::new();
    for (bit, n) in [(C, "Ctrl+"), (S, "Shift+"), (A, "Alt+")] {
        if m & bit != 0 {
            s += n;
        }
    }
    s + &match v {
        vk::TAB => "Tab".into(),
        vk::ENTER => "Enter".into(),
        vk::ESC => "Esc".into(),
        vk::UP => "↑".into(),
        vk::DOWN => "↓".into(),
        vk::PGUP => "PgUp".into(),
        vk::PGDN => "PgDn".into(),
        vk::GRAVE => "'".into(),
        vk::PLUS => "=".into(),
        vk::MINUS => "-".into(),
        vk::COMMA => ",".into(),
        0x70..=0x7b => format!("F{}", v - 0x6f),
        _ => char::from_u32(u32::from(v)).unwrap_or('?').to_string(),
    }
}

/// Antes de desenhar: a tecla deste quadro é um atalho?
pub fn hotkeys(a: &mut App) {
    let Some(key) = a.ui.inp.key else { return };
    let bits = (u8::from(key.m.ctrl) * C) | (u8::from(key.m.shift) * S) | (u8::from(key.m.alt) * A);
    let palette_key = key.vk == vk::F1 && bits == 0 || key.vk == k('P') && bits == C | S;
    if a.popup_open() {
        if palette_key && a.picker.is_some() {
            a.picker = None;
            a.ui.inp.key = None;
        }
        return;
    }
    let term = in_term(a);
    if bits == C && (k('1')..=k('9')).contains(&key.vk) {
        a.ui.inp.key = None;
        let i = (key.vk - k('1')) as usize;
        if i < a.spaces.len() {
            a.show_project(i);
        }
        return;
    }
    // No terminal, Ctrl+Shift+T e Ctrl+Shift+W são do terminal, como no Terminal do Windows.
    if term && bits == C | S && (key.vk == k('T') || key.vk == k('W')) {
        a.ui.inp.key = None;
        if key.vk == k('T') {
            a.new_terminal(None, None, None);
        } else if let Some(i) = a.now().map(|s| s.term) {
            a.close_term(i);
        }
        return;
    }
    // Esc numa tela cheia (Garagem, Ajustes) volta para o projeto.
    let clearing = a.page == Page::Garage && a.garage.typing();
    if key.vk == vk::ESC && bits == 0 && a.page != Page::Work && a.now().is_some() && !clearing {
        a.ui.inp.key = None;
        a.page = Page::Work;
        a.back_to_work();
        return;
    }
    let hit = CMDS.iter().find(|c| c.keys.contains(&(key.vk, bits)) && (c.term || !term) && (c.ok)(a));
    if let Some(c) = hit {
        a.ui.inp.key = None;
        a.ui.inp.text.clear();
        (c.run)(a);
        a.ui.again = true;
    }
}

// ---- a paleta ----

pub fn palette(a: &mut App) {
    let mut items: Vec<Item> = CMDS
        .iter()
        .filter(|c| (c.ok)(a) && c.name != "Todos os comandos")
        .map(|c| Item::new(c.name, c.run).icon(c.icon).right(c.keys.first().map_or(String::new(), |x| key_name(x.0, x.1))))
        .collect();
    let mut known: Vec<std::path::PathBuf> = a.spaces.iter().map(|s| s.path.clone()).collect();
    for p in a.garage.paths().chain(a.mem.recent.clone()) {
        if !known.iter().any(|q| crate::space::same(q, &p)) && known.len() < 200 {
            known.push(p);
        }
    }
    items.extend(known.into_iter().map(|p| project_item(a, &p)));
    let mut k = Picker::new(Pick::Commands, "Comando, projeto ou arquivo", items);
    k.empty = "Nada com esse nome".into();
    a.picker = Some(k);
    with_files(a, Pick::Commands);
}

fn project_item(a: &App, p: &Path) -> Item {
    let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
    let q = p.to_owned();
    let dir = p.parent().map_or(String::new(), |d| d.display().to_string());
    Item::new(name.clone(), move |a| a.open_project(&q)).icon(icon::I_FOLDER_GIT_2).color(a.ui.t.tint(a.mem.tint(&name))).sub(dir).right("projeto")
}

pub fn pick_file(a: &mut App) {
    let mut k = Picker::new(Pick::Files, "Nome do arquivo", Vec::new());
    k.loading = true;
    k.empty = "Nenhum arquivo com esse nome".into();
    a.picker = Some(k);
    with_files(a, Pick::Files);
}

/// Junta os arquivos do projeto à lista aberta, lendo do disco se ainda não foram lidos.
fn with_files(a: &mut App, kind: Pick) {
    let Some(s) = a.now() else { return };
    let id = s.id;
    let (root, git) = match &s.repo {
        Some(r) => (r.place.top.clone(), true),
        None => (s.path.clone(), false),
    };
    if let Some(f) = s.files.clone() {
        add_files(a, kind, &root, &f);
        return;
    }
    let r2 = root.clone();
    a.jobs.run(
        move || if git { git::files(&root).unwrap_or_default() } else { walk(&root) },
        move |a, v| {
            let v = Arc::new(v);
            let cur = a.now().is_some_and(|s| s.id == id);
            if let Some(s) = a.by_id(id) {
                s.files = Some(v.clone());
            }
            if cur {
                add_files(a, kind, &r2, &v);
            }
        },
    );
}

fn walk(root: &Path) -> Vec<String> {
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(|e| !matches!(e.file_name().to_str(), Some(".git" | "node_modules")))
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .take(20_000)
        .filter_map(|e| Some(e.path().strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/")))
        .collect()
}

fn add_files(a: &mut App, kind: Pick, root: &Path, files: &[String]) {
    let Some(p) = a.picker.as_mut().filter(|p| p.kind == kind) else { return };
    let root: Arc<Path> = root.into();
    let mut items = std::mem::take(&mut p.items);
    items.extend(files.iter().take(20_000).map(|f| {
        let (dir, name) = f.rsplit_once('/').unwrap_or(("", f));
        let (rel, root) = (f.clone(), root.clone());
        Item::new(name, move |a| {
            a.open_file(&root.join(rel.replace('/', "\\")), None, true);
            a.focus = Focus::Tab;
        })
        .file(icon::for_file(name))
        .sub(dir)
    }));
    p.set_items(items);
}

pub fn pick_line(a: &mut App) {
    let Some(n) = a.now_mut().and_then(Space::editor).map(|e| e.t.lines.len()) else { return };
    let mut p = Picker::new(Pick::Line, "Número da linha", Vec::new());
    p.empty = format!("O arquivo tem {n} linhas");
    p.from_text = Some(std::rc::Rc::new(move |s: &str| {
        let mut it = s.split([':', ',']);
        let l: usize = it.next()?.trim().parse().ok()?;
        let c: usize = it.next().and_then(|c| c.trim().parse().ok()).unwrap_or(1);
        let l = l.clamp(1, n);
        Some(
            Item::new(format!("Ir para a linha {l}"), move |a| {
                if let Some(e) = a.now_mut().and_then(Space::editor) {
                    e.go(l - 1, c.saturating_sub(1));
                }
                a.focus = Focus::Tab;
            })
            .icon(icon::I_CORNER_DOWN_LEFT),
        )
    }));
    a.picker = Some(p);
}

/// Scripts do package.json e os comandos comuns de cada tipo de projeto.
pub fn pick_script(a: &mut App) {
    let Some(s) = a.now() else { return };
    let v = scripts(&s.path);
    if v.is_empty() {
        a.info("Não achei scripts neste projeto. Eu procuro em package.json, Cargo.toml, go.mod e arquivos .bat, .cmd e .ps1");
        return;
    }
    let items = v
        .into_iter()
        .map(|(name, line, about)| {
            let l = line.clone();
            Item::new(name, move |a| a.run_in_terminal(&l)).icon(icon::I_PLAY).sub(about).right(line)
        })
        .collect();
    a.picker = Some(Picker::new(Pick::Scripts, "Rodar no terminal", items));
}

/// (nome, linha para o terminal, o que faz)
fn scripts(dir: &Path) -> Vec<(String, String, String)> {
    let has = |f: &str| dir.join(f).exists();
    let mut v = Vec::new();
    if let Some(j) = std::fs::read(dir.join("package.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        && let Some(m) = j["scripts"].as_object()
    {
        let tool = if has("pnpm-lock.yaml") {
            "pnpm"
        } else if has("yarn.lock") {
            "yarn"
        } else if has("bun.lock") || has("bun.lockb") {
            "bun"
        } else {
            "npm"
        };
        for (n, c) in m {
            v.push((n.clone(), format!("{tool} run {n}"), c.as_str().unwrap_or("").to_owned()));
        }
        // O que mais se usa vem primeiro.
        let rank = |n: &str| ["dev", "start", "build", "test"].iter().position(|x| *x == n).unwrap_or(9);
        v.sort_by_key(|x| rank(&x.0));
        v.push(("instalar dependências".into(), format!("{tool} install"), String::new()));
    }
    if has("Cargo.toml") {
        for (n, c) in [("rodar", "cargo run"), ("compilar", "cargo build --release"), ("testar", "cargo test")] {
            v.push((n.into(), c.into(), String::new()));
        }
    }
    if has("go.mod") {
        for (n, c) in [("rodar", "go run ."), ("testar", "go test ./...")] {
            v.push((n.into(), c.into(), String::new()));
        }
    }
    if let Ok(d) = std::fs::read_dir(dir) {
        for f in d.filter_map(Result::ok) {
            let n = f.file_name().to_string_lossy().into_owned();
            let low = n.to_lowercase();
            let bat = low.ends_with(".bat") || low.ends_with(".cmd");
            if bat || low.ends_with(".ps1") {
                v.push((n.clone(), if n.contains(' ') { format!("& \".\\{n}\"") } else { format!(".\\{n}") }, String::new()));
            }
        }
    }
    v
}

// ---- ações pequenas ----

fn step_project(a: &mut App, d: i32) {
    let n = a.spaces.len() as i32;
    if n > 0 {
        a.show_project((a.cur as i32 + d).rem_euclid(n) as usize);
    }
}

fn step_tab(a: &mut App, d: i32) {
    let term = in_term(a);
    let Some(s) = a.now_mut() else { return };
    if term {
        let n = s.terms.len() as i32;
        s.term = (s.term as i32 + d).rem_euclid(n.max(1)) as usize;
    } else if !s.tabs.is_empty() {
        let i = (s.tab as i32 + d).rem_euclid(s.tabs.len() as i32) as usize;
        a.show_tab(i);
    }
}

fn find(a: &mut App, replace: bool) {
    a.focus = Focus::Tab;
    if let Some(e) = a.now_mut().and_then(Space::editor) {
        e.open_find(replace);
    }
}
fn find_next(a: &mut App, back: bool) {
    if let Some(e) = a.now_mut().and_then(Space::editor) {
        e.find_next(back);
    }
}

fn search(a: &mut App) {
    // O que está escolhido no editor ou no terminal já vai para o campo.
    let mut with = None;
    if a.focus == Focus::Tab
        && let Some(e) = a.now_mut().and_then(Space::editor)
    {
        with = Some(e.t.sel_text());
    }
    let mine = a.focus == Focus::Search && a.left_open && a.panel == Panel::Search;
    a.toggle_panel(Panel::Search);
    if !mine && let Some(s) = a.now_mut() {
        s.search.open(with.as_deref());
    }
}

pub fn see_changes(a: &mut App) {
    a.open_diff(What::Work, "Mudanças", None);
    a.focus = Focus::Tab;
}
fn see_history(a: &mut App) {
    if let Some(r) = a.repo_mut() {
        r.history = true;
    }
    a.page = Page::Work;
    a.left_open = true;
    a.panel = Panel::Git;
    a.focus = Focus::History;
}

fn reopen(a: &mut App) {
    if let Some(p) = a.now_mut().and_then(|s| s.closed.pop()) {
        a.open_file(&p, None, true);
        a.focus = Focus::Tab;
    }
}

impl App {
    pub fn shell_menu(&mut self, x: i32, y: i32) {
        if self.shells.is_empty() {
            self.shells = term::shells();
        }
        let mut m = Menu::new(x, y);
        for s in self.shells.clone() {
            let name = s.name.clone();
            m = m.item(name, "", icon::I_SQUARE_TERMINAL, move |a| a.new_terminal(Some(s), None, None));
        }
        m = m.sep();
        for s in self.shells.clone() {
            let on = s.name == self.set.shell;
            m = m.check(format!("Abrir sempre {}", s.name), on, move |a| {
                a.set.shell = s.name;
                a.set.save();
            });
        }
        self.menu = Some(m);
    }

    pub fn ask_term_name(&mut self, i: usize, now: &str) {
        self.modal = Some(Modal::new("Nome deste terminal", "").field(now, "Ex.: servidor, agente do site").cancel("Cancelar").button(
            "Guardar",
            Look::Primary,
            move |a, s| {
                if let Some(t) = a.now_mut().and_then(|x| x.terms.get_mut(i)) {
                    t.label = Some(s.to_owned());
                }
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn nenhum_atalho_repetido() {
        let mut seen = HashSet::new();
        for c in CMDS {
            for x in c.keys {
                // Ctrl+Shift+W e T têm dono diferente no terminal, e isso é de propósito.
                assert!(seen.insert(*x), "{} usa {} de novo", c.name, key_name(x.0, x.1));
            }
        }
        let names: HashSet<_> = CMDS.iter().map(|c| c.name).collect();
        assert_eq!(names.len(), CMDS.len(), "nomes repetidos");
    }

    #[test]
    fn nomes_das_teclas() {
        assert_eq!(key_name(k('P'), C | S), "Ctrl+Shift+P");
        assert_eq!(key_name(vk::F11, 0), "F11");
        assert_eq!(key_name(vk::DOWN, C | S), "Ctrl+Shift+↓");
    }

    #[test]
    fn scripts_do_projeto() {
        let d = std::env::temp_dir().join(format!("turbo-scripts-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("package.json"), r#"{"scripts":{"lint":"eslint","dev":"vite"}}"#).unwrap();
        std::fs::write(d.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(d.join("abrir tudo.bat"), "").unwrap();
        let v = scripts(&d);
        assert_eq!(v[0], ("dev".into(), "pnpm run dev".into(), "vite".into()));
        assert!(v.iter().any(|x| x.1 == "& \".\\abrir tudo.bat\""));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
