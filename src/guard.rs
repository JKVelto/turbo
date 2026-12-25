//! Programas que vêm junto com o projeto.
//!
//! O git deixa cada repositório dizer, nos ajustes dele, que programas rodar em cada ação: ganchos, filtros, conexão,
//! assinatura. Num clone isso nunca chega pronto. Mas numa pasta recebida de fora (um .zip, um pen drive) alguém pode
//! ter deixado uma armadilha armada, e bastaria abrir. Aqui esses pedidos são achados lendo os arquivos, sem rodar nada.
//! Enquanto a pessoa não disser que confia, o Turbo lê o projeto com tudo isso desligado e pergunta antes de mudar
//! qualquer coisa. Se nem ler dá com segurança, ele pergunta antes de ler.

use crate::space::{inside, same};
use crate::sys;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{RwLock, RwLockReadGuard};

/// Algo que o projeto manda rodar, ou que mexe na proteção da conexão.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extra {
    /// Nome do ajuste, ou "gancho" e o nome dele.
    pub key: String,
    pub value: String,
    /// Repositório de dentro de onde veio; vazio quando é do próprio projeto.
    pub from: String,
    /// Leva o git para fora desta pasta só de ler. Sem o ok, nem isso.
    pub blind: bool,
}

impl Extra {
    fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self { key: key.into(), value: value.into(), from: String::new(), blind: false }
    }
    fn blind(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self { blind: true, ..Self::new(key, value) }
    }

    /// O que fica anotado quando a pessoa confia. Leva só o resumo do valor, porque nele pode haver senha.
    fn mark(&self) -> String {
        let sum = sys::sha256(self.value.as_bytes()).map_or_else(|| self.value.clone(), |h| sys::hex(&h[..8]));
        if self.from.is_empty() { format!("{}#{sum}", self.key) } else { format!("{}:{}#{sum}", self.from, self.key) }
    }

    /// O que aquilo faz, em português, e na linha de baixo o ajuste como está escrito.
    pub fn say(&self) -> String {
        let (section, name) = (self.key.split(['.', ' ']).next().unwrap_or(""), self.key.rsplit('.').next().unwrap_or(""));
        let what = match (section, name) {
            _ if self.key == SETTINGS => "Tem ajustes escritos de um jeito que não dá para conferir",
            _ if self.key == LIST => "Tem uma lista de arquivos que não dá para conferir, ou que leva para fora desta pasta",
            ("gancho" | "hook", _) | ("core", "hookspath") => "Roda um programa sozinho em certas horas",
            ("filter" | "lfs", _) => "Passa os arquivos por um programa",
            ("diff" | "merge", _) => "Compara ou junta arquivos com um programa dele",
            ("credential", _) | ("core", "askpass") => "Troca quem cuida da sua senha",
            ("gpg", _) => "Assina os commits com um programa dele",
            ("include" | "includeif", _) => "Puxa ajustes de outro arquivo",
            _ if self.blind => "Busca coisas fora desta pasta",
            ("http" | "url" | "remote" | "branch" | "protocol" | "fetch", _) | ("core", "sshcommand" | "gitproxy") => "Muda a conexão com o servidor",
            _ => "Muda como o git trabalha",
        };
        let value = if self.value.is_empty() { String::new() } else { format!(" = {}", self.value) };
        let from = if self.from.is_empty() { String::new() } else { format!("  (em {})", self.from) };
        format!("{what}\n  {}{value}{from}", self.key)
    }
}

/// Onde ficam os ajustes e a lista de arquivos, para dizer qual deles não deu para entender.
const SETTINGS: &str = ".git/config";
const LIST: &str = ".git/index";

// ---- quem já tem o ok ----

/// Pasta comum do git -> marcas do que a pessoa já viu e aceitou.
type Known = BTreeMap<String, BTreeSet<String>>;
static KNOWN: RwLock<Known> = RwLock::new(BTreeMap::new());

fn known() -> RwLockReadGuard<'static, Known> {
    KNOWN.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn load(v: &BTreeMap<String, Vec<String>>) {
    let mut k = KNOWN.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    for (p, m) in v {
        k.entry(p.clone()).or_default().extend(m.iter().cloned());
    }
}

/// Para gravar nos ajustes.
pub fn dump() -> BTreeMap<String, Vec<String>> {
    known().iter().map(|(p, m)| (p.clone(), m.iter().cloned().collect())).collect()
}

// ---- onde o git guarda as coisas ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    /// Pasta que tem o ".git", no endereço verdadeiro.
    pub top: PathBuf,
    dir: PathBuf,
    common: PathBuf,
    /// O ".git" aponta para um lugar que não dá para conferir.
    odd: Option<String>,
}

/// Endereço de outro computador da rede. Só de olhar se existe, o Windows já se apresenta lá com o login da pessoa.
pub fn far(p: &str) -> bool {
    let p = p.trim().replace('/', "\\");
    p.len() > 2 && p.starts_with(r"\\") || p.starts_with(r"\??\")
}

/// O mesmo, num ajuste: o git aceita alguns enfeites antes do endereço.
fn reaches(value: &str) -> bool {
    let mut v = value.trim();
    while let Some(r) = v.strip_prefix(":(optional)").or_else(|| v.strip_prefix("%(prefix)/")) {
        v = r;
    }
    far(v) || v.split_once("://").is_some_and(|(_, r)| far(r))
}

/// Nome vindo da lista de arquivos do git, ou de um commit, que junto com a pasta do projeto cairia fora dela.
pub fn strays(name: &[u8]) -> bool {
    let cut = |c: &u8| matches!(c, b'/' | b'\\');
    name.first().is_some_and(cut) || name.get(1) == Some(&b':') || name.split(cut).any(|p| p == b"..")
}

/// O arquivo com este nome na pasta do projeto. Se o nome leva para fora, fica a própria pasta.
pub fn under(top: &Path, name: &str) -> PathBuf {
    if strays(name.as_bytes()) { top.to_owned() } else { top.join(name.replace('/', "\\")) }
}

/// Para onde um arquivo do git aponta. Erro: o git e o Turbo poderiam entender lugares diferentes.
fn pointer(b: &[u8]) -> Result<&str, String> {
    let s = std::str::from_utf8(b).map_err(|_| "endereço ilegível".to_owned())?.trim_end_matches(['\r', '\n']);
    let b = s.as_bytes();
    // "D:pasta", sem barra, depende de onde cada programa está.
    let loose = b.get(1) == Some(&b':') && !matches!(b.get(2), Some(b'/' | b'\\'));
    if loose || s.chars().any(char::is_control) { Err(s.replace(char::is_control, "?")) } else { Ok(s) }
}

/// O repositório desta pasta, achado como o git acha: subindo até a primeira que tem ".git".
pub fn home(root: &Path) -> Option<Home> {
    // O git parte do endereço verdadeiro, mesmo que a pessoa tenha entrado por um atalho de pasta.
    let root = sys::real(root).unwrap_or_else(|| root.to_owned());
    let near = !far(&root.to_string_lossy());
    let mut odd = None;
    let mut follow = |from: &Path, b: &[u8]| match pointer(b) {
        Ok(p) if !(near && far(p)) => from.join(p),
        Ok(p) => {
            odd = Some(p.to_owned());
            from.to_owned()
        }
        Err(p) => {
            odd = Some(p);
            from.to_owned()
        }
    };
    for d in root.ancestors() {
        let g = d.join(".git");
        let dir = match std::fs::metadata(&g) {
            // Cópia de trabalho e submódulo: um arquivo que aponta para a pasta verdadeira.
            Ok(m) if m.is_file() => {
                // Se nem ler dá, conta como um endereço impossível de conferir.
                let b = std::fs::read(&g).unwrap_or_else(|_| b"gitdir: \0".to_vec());
                follow(d, b.strip_prefix(b"gitdir: ")?)
            }
            // O git aceita um HEAD que é atalho, mesmo quebrado.
            Ok(_) if g.join("HEAD").symlink_metadata().is_ok() => g,
            // Já está dentro da pasta ".git".
            _ if d.join("HEAD").is_file() && d.join("refs").is_dir() && d.join("objects").is_dir() => d.to_owned(),
            _ => continue,
        };
        let common = match std::fs::read(dir.join("commondir")) {
            Ok(b) => follow(&dir, &b),
            Err(_) => dir.clone(),
        };
        return Some(Home { top: d.to_owned(), dir, common, odd });
    }
    None
}

impl Home {
    fn key(&self) -> String {
        // "x\.git\worktrees\y\..\.." e "x\.git" são a mesma pasta.
        crate::space::clean(&plain(&self.common)).to_string_lossy().to_lowercase()
    }

    /// Os ajustes deste repositório, sem os do computador.
    pub fn settings(&self) -> Vec<(String, String)> {
        if self.odd.is_some() {
            return Vec::new();
        }
        let (all, _) = self.read();
        // Espalhado em outros arquivos, quem sabe juntar é o próprio git. Mas só depois do ok.
        if all.iter().any(|(k, _)| pulls(k)) && !self.pending(false).iter().any(|e| e.blind) {
            return crate::git::own_settings(&self.top).unwrap_or(all);
        }
        all
    }

    /// Lidos direto dos arquivos, sem abrir processo. E se deu para entender tudo.
    fn read(&self) -> (Vec<(String, String)>, bool) {
        let (mut all, mut own) = (Vec::new(), Vec::new());
        let sure = gather(&self.common.join("config"), 6, &mut all) & gather(&self.dir.join("config.worktree"), 6, &mut own);
        // O formato do repositório só vale escrito no primeiro. No outro, seria para confundir quem confere.
        let sure = sure && !own.iter().any(|(k, _)| k.starts_with("extensions."));
        all.extend(own);
        (all, sure)
    }

    /// A pasta comum, para dizer ao git nas leituras. Assim ele não vai buscar esse endereço nos repositórios soltos que
    /// encontrar pelo caminho, onde pode estar escrito qualquer coisa. Com ela dita, numa pasta principal o git deixa de
    /// olhar dois ajustes sobre onde ficam os arquivos: quem usa um deles fica sem.
    pub fn shared(&self) -> Option<PathBuf> {
        let all = self.read().0;
        let last = |key: &str| all.iter().rfind(|(k, _)| k == key).map(|x| x.1.to_lowercase());
        let bare = last("core.bare").is_some_and(|v| matches!(&v[..], "true" | "yes" | "on" | "1"));
        let away = last("core.worktree").is_some_and(|v| !same(&plain(&self.dir.join(v)), &self.top));
        (self.dir != self.common || !bare && !away).then(|| plain(&self.common))
    }

    /// Tudo o que o projeto manda rodar, com ou sem o ok. "deep" olha também os repositórios de dentro, que só entram
    /// na conta quando algo vai ser mudado.
    pub fn extras(&self, deep: bool) -> Vec<Extra> {
        self.look(if deep { 5 } else { 0 })
    }

    fn look(&self, deep: u8) -> Vec<Extra> {
        let (mut out, hash) = self.own();
        if self.odd.is_none()
            && !self.top.starts_with(&self.dir)
            && let Ok(b) = std::fs::read(self.dir.join("index"))
        {
            self.within(&b, hash, deep, &mut out);
        }
        let mut seen = BTreeSet::new();
        out.retain(|e| seen.insert(e.mark()));
        out
    }

    /// Só o que é deste repositório, sem os de dentro. E quantos bytes tem cada código na lista de arquivos dele.
    fn own(&self) -> (Vec<Extra>, usize) {
        if let Some(p) = &self.odd {
            return (vec![Extra::blind(".git", p)], 20);
        }
        let near = !far(&self.top.to_string_lossy());
        let (all, sure) = self.read();
        let mut out: Vec<Extra> = Vec::new();
        if !sure {
            out.push(Extra::blind(SETTINGS, ""));
        }
        let remotes: BTreeSet<&str> = all.iter().filter_map(|(k, _)| remote_of(k)).collect();
        let mut hash = None;
        for (key, value) in &all {
            let (section, name) = (key.split('.').next().unwrap_or(""), key.rsplit('.').next().unwrap_or(""));
            let address = section == "remote" && matches!(name, "url" | "pushurl");
            if key.contains('\u{fffd}') || pulls(key) && !value.is_empty() || near && !address && reaches(value) {
                out.push(Extra::blind(key, value));
            } else if section == "extensions" && matches!(name, "refstorage" | "objectformat") {
                // Os ramos podem morar em outro endereço. E dois formatos ao mesmo tempo seriam para confundir quem confere.
                let v = value.to_lowercase();
                let known = if name == "refstorage" { matches!(&v[..], "files" | "reftable") } else { matches!(&v[..], "sha1" | "sha256") };
                if !known || name == "objectformat" && *hash.get_or_insert_with(|| v.clone()) != v {
                    out.push(Extra::blind(key, value));
                }
            } else if key == "core.worktree" {
                // Todo submódulo aponta para a pasta dele. Para outro lugar, o projeto mostraria e mudaria o que não é seu.
                if !same(&plain(&self.dir.join(value)), &self.top) {
                    out.push(Extra::blind(key, value));
                }
            } else if risky(key, value)
                || address && (self.nearby(value) || remote_of(key).is_some_and(|n| n.starts_with('-')))
                // Aqui cabe o nome de um endereço do projeto ou o endereço em si.
                || matches!((section, name), ("branch", "remote" | "pushremote") | ("remote", "pushdefault"))
                    && value != "."
                    && (value.starts_with('-') || !remotes.contains(value.as_str()) && (self.nearby(value) || helper(value)))
            {
                out.push(Extra::new(key, value));
            }
        }
        // Sem endereço escrito, o próprio nome vale como endereço. E o git repassa o nome sem conferir se é uma opção.
        for n in all.iter().filter_map(|(k, _)| Some(k.strip_prefix("remote.")?.rsplit_once('.')?.0)).collect::<BTreeSet<_>>() {
            if !remotes.contains(n) && (n.starts_with(['-', '/', '\\']) || n.starts_with("file:") || helper(n) || self.nearby(n) && self.holds(n)) {
                out.push(Extra::new(format!("remote.{n}"), ""));
            }
        }
        // O jeito antigo de anotar endereços, um arquivo para cada. O git ainda lê.
        for d in ["remotes", "branches"] {
            for e in std::fs::read_dir(self.common.join(d)).into_iter().flatten().filter_map(Result::ok).filter(|e| e.path().is_file()) {
                let b = std::fs::read(e.path()).unwrap_or_default();
                out.push(Extra::new(format!("remote antigo {}", e.file_name().to_string_lossy()), String::from_utf8_lossy(&b).trim()));
            }
        }
        hooks(&self.common.join("hooks"), &mut out);
        if near {
            self.elsewhere(&mut out);
        }
        (out, if hash.as_deref() == Some("sha256") { 32 } else { 20 })
    }

    /// Existe aqui dentro algo com este nome, do jeito que o git procura?
    fn holds(&self, name: &str) -> bool {
        ["", ".git"].iter().any(|s| self.top.join(format!("{name}{s}")).exists())
    }

    /// O endereço é uma pasta daqui de dentro, ou solta: enviar para lá rodaria os ganchos que vieram com ela.
    fn nearby(&self, url: &str) -> bool {
        let u = url.trim();
        let u = u.strip_prefix("file://").unwrap_or(u);
        // "/C:/pasta" é o jeito do "file:///C:/pasta".
        let u = u.strip_prefix('/').filter(|r| r.as_bytes().get(1) == Some(&b':')).unwrap_or(u);
        let b = u.as_bytes();
        if b.first().is_some_and(u8::is_ascii_alphabetic) && b.get(1) == Some(&b':') {
            return !matches!(b.get(2), Some(b'/' | b'\\')) || inside(&self.top, &plain(Path::new(u))).is_some();
        }
        // "servidor:pasta" e "https://..." não são pastas daqui.
        match (u.find(':'), u.find(['/', '\\'])) {
            (Some(c), Some(s)) => s < c,
            (Some(_), None) => false,
            _ => !u.is_empty(),
        }
    }

    /// Arquivos do git que mandam ler coisas em outra pasta. Aqui só importa se ela é de outro computador.
    fn elsewhere(&self, out: &mut Vec<Extra>) {
        alternates(&self.common.join("objects"), 6, out);
        for e in std::fs::read_dir(self.common.join("worktrees")).into_iter().flatten().filter_map(Result::ok) {
            for f in ["gitdir", "commondir"] {
                let b = std::fs::read(e.path().join(f)).unwrap_or_default();
                let s = String::from_utf8_lossy(&b);
                if far(&s) {
                    out.push(Extra::blind(format!("worktrees/{}/{f}", e.file_name().to_string_lossy()), s.trim()));
                }
            }
        }
    }

    /// Repositórios dentro deste. Só para saber em que commit cada um está, o git já segue os endereços de lá; ao separar
    /// mudanças, entra em cada um com os ajustes de lá.
    fn within(&self, index: &[u8], hash: usize, deep: u8, out: &mut Vec<Extra>) {
        let Some(mut list) = List::read(index, hash) else {
            // Numa versão que ainda não existe, o git de hoje também não abre: aí basta perguntar antes de mudar algo.
            let known = matches!(index.get(4..8), Some([0, 0, 0, 2..=4]));
            out.push(Extra { blind: known, ..Extra::new(LIST, "") });
            return;
        };
        if let Some(id) = list.shared.take() {
            match std::fs::read(self.dir.join(format!("sharedindex.{id}"))).ok().and_then(|b| List::read(&b, hash)) {
                // Na lista dividida, um item trocado vem sem nome: não dá para saber onde está.
                Some(more) if !list.links.iter().any(String::is_empty) => {
                    list.links.extend(more.links);
                    list.folded.extend(more.folded);
                    list.stray = list.stray.or(more.stray);
                }
                _ => out.push(Extra::blind(LIST, id)),
            }
        }
        if let Some(n) = list.stray {
            out.push(Extra::blind(LIST, n));
        }
        // Pasta que não veio para o disco ocupa uma linha só. Se ela está aqui mesmo assim, o git abre e olha o que tem.
        if let Some(d) = list.folded.into_iter().find(|d| self.top.join(d).exists()) {
            out.push(Extra::blind(LIST, d));
        }
        for l in list.links {
            let Some(h) = home(&self.top.join(&l)).filter(|h| h.top != self.top) else { continue };
            let v = match deep {
                0 => h.own().0.into_iter().filter(|e| e.blind).collect(),
                // Muito fundo para seguir: conta como desconhecido.
                1 => vec![Extra::new("submódulo dentro de submódulo", "")],
                _ => h.look(deep - 1),
            };
            out.extend(v.into_iter().map(|e| Extra { from: if e.from.is_empty() { l.clone() } else { format!("{l}/{}", e.from) }, ..e }));
        }
    }

    /// O que ainda não tem o ok da pessoa.
    pub fn pending(&self, deep: bool) -> Vec<Extra> {
        let v = self.extras(deep);
        if v.is_empty() {
            return v;
        }
        let k = known();
        let Some(ok) = k.get(&self.key()) else { return v };
        v.into_iter().filter(|e| !ok.contains(&e.mark())).collect()
    }

    pub fn trust(&self, v: &[Extra]) {
        let mut k = KNOWN.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        k.entry(self.key()).or_default().extend(v.iter().map(Extra::mark));
    }
}

/// Junta o que está escrito neste arquivo e nos que ele puxa, valha ou não a condição de cada um: assim, o que mudar
/// num deles depois do ok pergunta de novo. Devolve se deu para entender tudo.
fn gather(f: &Path, deep: u8, out: &mut Vec<(String, String)>) -> bool {
    match std::fs::metadata(f) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
        Ok(m) if m.is_file() && m.len() < 4 << 20 => {}
        _ => return false,
    }
    let Ok(b) = std::fs::read(f) else { return false };
    let (all, mut sure) = parse(&b);
    for (k, v) in all {
        let next = if pulls(&k) && !far(&v) { pulled(f, &v) } else { None };
        out.push((k, v));
        if let Some(n) = next {
            sure &= deep > 0 && gather(&n, deep - 1, out);
        }
    }
    sure
}

/// O arquivo que um "include" escrito em `f` puxa.
fn pulled(f: &Path, v: &str) -> Option<PathBuf> {
    if v.is_empty() || v.starts_with("%(") {
        return None;
    }
    if let Some(r) = v.strip_prefix('~') {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
        return Some(PathBuf::from(home).join(r.strip_prefix(['/', '\\'])?));
    }
    Some(f.parent()?.join(v))
}

/// Outras pastas de onde o git completa o histórico, e as que cada uma delas aponta.
fn alternates(objects: &Path, deep: u8, out: &mut Vec<Extra>) {
    let b = std::fs::read(objects.join("info/alternates")).unwrap_or_default();
    for l in String::from_utf8_lossy(&b).lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        // Entre aspas o endereço pode vir em código. Nunca é preciso num projeto comum.
        if deep == 0 || far(l) || l.starts_with('"') {
            out.push(Extra::blind("objects/info/alternates", l));
        } else {
            alternates(&objects.join(l), deep - 1, out);
        }
    }
}

/// Tudo o que falta a pessoa aceitar no projeto desta pasta.
pub fn pending(root: &Path) -> Vec<Extra> {
    home(root).map(|h| h.pending(true)).unwrap_or_default()
}

/// Tira os "..", sem olhar o disco.
fn plain(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// Leitura num projeto ainda sem o ok: o que ele mandaria rodar fica desligado só para este comando.
pub fn muffle(v: &[Extra], c: &mut Command) {
    if v.is_empty() {
        return;
    }
    let mut n = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
    let mut set = |k: &str, v: &str| {
        c.env(format!("GIT_CONFIG_KEY_{n}"), k).env(format!("GIT_CONFIG_VALUE_{n}"), v);
        n += 1;
    };
    set("core.hooksPath", "/dev/null");
    // Desde o git 2.54 um gancho também pode vir escrito nos ajustes, e o de cima não vale para ele. Desliga cada
    // ação e, pelo nome, cada um dos que foram achados.
    for h in HOOKS {
        set(&format!("hook.{h}.enabled"), "false");
    }
    let named = |s: &str| v.iter().filter_map(|e| e.key.strip_prefix(s)?.rsplit_once('.')).map(|x| x.0.to_owned()).collect::<BTreeSet<_>>();
    for h in named("hook.") {
        set(&format!("hook.{h}.enabled"), "false");
    }
    let mut filters = named("filter.");
    if v.iter().any(|e| e.key.starts_with("lfs.")) {
        filters.insert("lfs".into());
    }
    for f in filters {
        for (k, v) in [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")] {
            set(&format!("filter.{f}.{k}"), v);
        }
    }
    // Clone parcial busca o que falta na hora de ler, e a busca é uma das coisas que o projeto pode ter trocado.
    c.env("GIT_CONFIG_COUNT", n.to_string()).env("GIT_NO_LAZY_FETCH", "1");
}

// ---- o que é arriscado ----

/// Ajuste que puxa outro arquivo de ajustes.
fn pulls(key: &str) -> bool {
    (key.starts_with("include.") || key.starts_with("includeif.")) && key.ends_with(".path")
}

/// "remote.origin.url" -> "origin"
pub fn remote_of(key: &str) -> Option<&str> {
    key.strip_prefix("remote.")?.strip_suffix(".url")
}

/// "ext::comando" e parecidos: o endereço é um programa.
fn helper(url: &str) -> bool {
    url.split_once("::").is_some_and(|(h, _)| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)))
}

/// Este ajuste, escrito dentro do repositório, faz o git rodar algo ou baixar a guarda da conexão?
fn risky(key: &str, value: &str) -> bool {
    let v = value.trim();
    let section = key.split('.').next().unwrap_or("");
    let name = key.rsplit('.').next().unwrap_or("");
    let low = v.to_lowercase();
    let off = || matches!(low.as_str(), "false" | "no" | "off" | "0");
    let on = || matches!(low.as_str(), "true" | "yes" | "on" | "1");
    if v.is_empty() {
        return false;
    }
    match (section, name) {
        ("core", "hookspath" | "sshcommand" | "gitproxy" | "askpass" | "alternaterefscommand") => true,
        // Ligado ou desligado é do próprio git; qualquer outra coisa é um programa.
        ("core", "fsmonitor") => !on() && !off(),
        ("core", "protectntfs" | "protecthfs") => off(),
        ("hook" | "trailer", "command" | "cmd") | ("gc", "recentobjectshook") => true,
        // O Git LFS se instala assim em todo projeto que usa arquivos grandes.
        ("filter", "clean" | "smudge" | "process") => !matches!(
            v,
            "git-lfs clean -- %f"
                | "git-lfs clean %f"
                | "git-lfs smudge -- %f"
                | "git-lfs smudge --skip -- %f"
                | "git-lfs smudge %f"
                | "git-lfs filter-process"
                | "git-lfs filter-process --skip"
        ),
        // Mas ele também aceita programas de outros, para tratar e para transferir os arquivos.
        ("lfs", _) => !matches!(
            name,
            "repositoryformatversion"
                | "url"
                | "pushurl"
                | "access"
                | "locksverify"
                | "fetchinclude"
                | "fetchexclude"
                | "concurrenttransfers"
                | "allowincompletepush"
                | "setlockablereadonly"
                | "skipdownloaderrors"
                | "basictransfersonly"
                | "batch"
        ),
        ("diff", "external" | "command" | "textconv") | ("merge", "driver") => true,
        ("gpg", "program" | "defaultkeycommand") => true,
        ("credential", "helper") => !matches!(v, "manager" | "manager-core" | "wincred" | "cache" | "!gh auth git-credential"),
        // O Gerenciador de Credenciais lê daqui até o programa que mostra a janela de senha.
        ("credential", _) => {
            !matches!(name, "username" | "usehttppath" | "provider" | "interactive" | "githubauthmodes" | "gitlabauthmodes" | "bitbucketauthmodes")
        }
        ("http", "sslverify" | "proxysslverify") => off(),
        (
            "http",
            "sslcainfo" | "sslcapath" | "proxy" | "proxysslcainfo" | "curloptresolve" | "cookiefile" | "emptyauth" | "allowntlmauth" | "delegation"
            | "proactiveauth",
        ) => true,
        ("url", "insteadof" | "pushinsteadof") | ("fetch", "bundleuri") => true,
        ("remote", "uploadpack" | "receivepack" | "vcs" | "proxy") => true,
        ("remote", "url" | "pushurl") => helper(v),
        ("protocol", "allow") => !matches!(key, "protocol.https.allow" | "protocol.http.allow" | "protocol.ssh.allow" | "protocol.git.allow") && v != "never",
        ("submodule", "update") => v.starts_with('!'),
        _ => false,
    }
}

/// Os que o git chama sozinho no computador de quem trabalha.
const HOOKS: [&str; 16] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "reference-transaction",
    "pre-auto-gc",
    "post-rewrite",
    "post-index-change",
];

fn hooks(dir: &Path, out: &mut Vec<Extra>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok) {
        let n = e.file_name().to_string_lossy().to_lowercase();
        let base = n.strip_suffix(".exe").unwrap_or(&n);
        if !HOOKS.contains(&base) || e.path().is_dir() {
            continue;
        }
        if base == n && std::fs::read_to_string(e.path()).is_ok_and(|s| is_lfs_hook(&s, base)) {
            continue;
        }
        out.push(Extra::new(format!("gancho {n}"), ""));
    }
}

/// O gancho que o próprio Git LFS instala, letra por letra. Qualquer outra coisa escrita junto já não vale.
fn is_lfs_hook(s: &str, name: &str) -> bool {
    let mut l = s.lines().map(str::trim_end).filter(|l| !l.is_empty());
    if l.next() != Some("#!/bin/sh") {
        return false;
    }
    let last = format!("git lfs {name} \"$@\"");
    let warns = |l: &str| {
        let Some(l) = l.strip_prefix("command -v git-lfs >/dev/null 2>&1 || { ") else { return false };
        let Some(l) = l.strip_prefix("printf >&2 \"\\n%s\\n\\n\" \"").or_else(|| l.strip_prefix("echo >&2 \"")) else { return false };
        let Some(text) = l.strip_suffix("\"; exit 2; }").or_else(|| l.strip_suffix("\"; exit 0; }")) else { return false };
        // Texto entre aspas sem nada que o terminal interprete.
        !text.replace("\\n", "").contains(['"', '$', '`', '\\'])
    };
    match (l.next(), l.next(), l.next()) {
        (Some(a), None, None) => a == last,
        (Some(a), Some(b), None) => warns(a) && b == last,
        _ => false,
    }
}

/// O que interessa aqui da lista de arquivos do git, o "index".
#[derive(Debug, Default, PartialEq, Eq)]
struct List {
    /// Repositórios de dentro.
    links: Vec<String>,
    /// Pastas inteiras numa linha só, porque a pessoa pediu para não trazer para o disco.
    folded: Vec<String>,
    /// O primeiro nome que leva para fora desta pasta.
    stray: Option<String>,
    /// Código da outra metade, quando a lista está dividida em duas.
    shared: Option<String>,
}

impl List {
    /// Nada quando o formato não é o esperado: o git leria uma coisa e o Turbo, outra.
    fn read(b: &[u8], hash: usize) -> Option<Self> {
        let num = |at: usize| Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?));
        let version = num(4)?;
        if b.get(..4)? != b"DIRC" || !(2..=4).contains(&version) {
            return None;
        }
        let mut out = Self::default();
        let mut at = 12;
        let mut path: Vec<u8> = Vec::new();
        for _ in 0..num(8)? {
            let start = at;
            let mode = num(at + 24)?;
            at += 40 + hash;
            let flags = u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?);
            at += if version > 2 && flags & 0x4000 != 0 { 4 } else { 2 };
            if version == 4 {
                // O nome vem como diferença do anterior: quantas letras tirar do fim, e o que pôr no lugar.
                let mut c = *b.get(at)?;
                at += 1;
                let mut cut = usize::from(c & 127);
                while c & 128 != 0 {
                    c = *b.get(at)?;
                    at += 1;
                    cut = cut.checked_add(1)?.checked_mul(128)? + usize::from(c & 127);
                }
                path.truncate(path.len().checked_sub(cut)?);
            } else {
                path.clear();
            }
            let end = at + b.get(at..)?.iter().position(|c| *c == 0)?;
            path.extend_from_slice(&b[at..end]);
            // O git se guia pelo tamanho anotado, até onde ele cabe. Se não bate, os próximos itens também não bateriam.
            if path.len().min(0xfff) != usize::from(flags & 0xfff) {
                return None;
            }
            // Até a versão 3 cada item ocupa um múltiplo de 8, com ao menos um zero no fim.
            at = if version == 4 { end + 1 } else { start + (end - start) / 8 * 8 + 8 };
            if strays(&path) {
                // Só anota: olhar o que há nesse endereço já seria ir até lá.
                out.stray.get_or_insert_with(|| String::from_utf8_lossy(&path).into_owned());
                continue;
            }
            match mode & 0o170000 {
                0o160000 => out.links.push(String::from_utf8(path.clone()).ok()?),
                0o040000 => out.folded.push(String::from_utf8(path.clone()).ok()?),
                _ => {}
            }
        }
        while at + 8 + hash <= b.len() {
            let len = num(at + 4)? as usize;
            if b.get(at..at + 4)? == b"link" {
                let id = b.get(at + 8..at + 8 + hash)?;
                out.shared = id.iter().any(|c| *c != 0).then(|| sys::hex(id));
            }
            at = at.checked_add(8)?.checked_add(len)?;
        }
        Some(out)
    }
}

// ---- leitura dos ajustes ----

struct Chars<'a>(&'a [u8]);
impl Chars<'_> {
    /// "\r\n" conta como uma quebra só.
    fn next(&mut self) -> Option<u8> {
        let (&c, rest) = self.0.split_first()?;
        self.0 = rest;
        if c == b'\r'
            && let Some(r) = rest.strip_prefix(b"\n")
        {
            self.0 = r;
            return Some(b'\n');
        }
        Some(c)
    }
}

fn space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

/// Lê um arquivo de ajustes com as mesmas regras do git. Devolve (nome, valor) e se chegou ao fim sem tropeçar.
pub fn parse(b: &[u8]) -> (Vec<(String, String)>, bool) {
    // Num byte zero o git corta o nome, e "filter.x.clean" poderia passar por outro ajuste qualquer.
    let whole = !b.contains(&0);
    let mut c = Chars(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b));
    let mut out = Vec::new();
    let mut stem: Vec<u8> = Vec::new();
    let text = |v: &[u8]| String::from_utf8_lossy(v).into_owned();
    while let Some(x) = c.next() {
        match x {
            _ if space(x) => {}
            b'#' | b';' => while c.next().is_some_and(|x| x != b'\n') {},
            b'[' => match section(&mut c) {
                Some(s) => stem = s,
                None => return (out, false),
            },
            _ if x.is_ascii_alphabetic() => {
                let mut key = stem.clone();
                key.push(x.to_ascii_lowercase());
                match value(&mut c, &mut key) {
                    Some(v) => out.push((text(&key), text(&v))),
                    None => return (out, false),
                }
            }
            _ => return (out, false),
        }
    }
    (out, whole)
}

/// Depois do "[": `nome]`, `nome.parte]` ou `nome "parte"]`.
fn section(c: &mut Chars) -> Option<Vec<u8>> {
    let mut name = Vec::new();
    loop {
        let mut x = c.next()?;
        if x == b']' {
            break;
        }
        if x.is_ascii_alphanumeric() || x == b'-' || x == b'.' {
            name.push(x.to_ascii_lowercase());
            continue;
        }
        while space(x) {
            if x == b'\n' {
                return None;
            }
            x = c.next()?;
        }
        if x != b'"' {
            return None;
        }
        name.push(b'.');
        loop {
            let mut y = c.next()?;
            if y == b'"' {
                break;
            }
            if y == b'\\' {
                y = c.next()?;
            }
            if y == b'\n' {
                return None;
            }
            name.push(y);
        }
        if c.next()? != b']' {
            return None;
        }
        break;
    }
    if name.is_empty() {
        return None;
    }
    name.push(b'.');
    Some(name)
}

/// Termina o nome que começou e devolve o valor. Nome sozinho na linha quer dizer ligado.
fn value(c: &mut Chars, key: &mut Vec<u8>) -> Option<Vec<u8>> {
    let mut x = c.next();
    while let Some(k) = x.filter(|k| k.is_ascii_alphanumeric() || *k == b'-') {
        key.push(k.to_ascii_lowercase());
        x = c.next();
    }
    while matches!(x, Some(b' ' | b'\t')) {
        x = c.next();
    }
    match x {
        None | Some(b'\n') => return Some(b"true".to_vec()),
        Some(b'=') => {}
        _ => return None,
    }
    let (mut v, mut trim, mut quote, mut comment) = (Vec::new(), None, false, false);
    while let Some(x) = c.next() {
        if x == b'\n' {
            break;
        }
        if comment {
            continue;
        }
        if space(x) && !quote {
            trim.get_or_insert(v.len());
            if !v.is_empty() {
                v.push(x);
            }
            continue;
        }
        if !quote && (x == b';' || x == b'#') {
            comment = true;
            continue;
        }
        trim = None;
        match x {
            b'\\' => match c.next() {
                None | Some(b'\n') => {}
                Some(b't') => v.push(b'\t'),
                Some(b'b') => v.push(8),
                Some(b'n') => v.push(b'\n'),
                Some(e @ (b'\\' | b'"')) => v.push(e),
                _ => return None,
            },
            b'"' => quote = !quote,
            _ => v.push(x),
        }
    }
    if quote {
        return None;
    }
    if let Some(n) = trim {
        v.truncate(n);
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(s: &str) -> Vec<(String, String)> {
        let (v, whole) = parse(s.as_bytes());
        assert!(whole, "{s}");
        v
    }
    fn one(s: &str) -> (String, String) {
        all(s).pop().unwrap()
    }

    #[test]
    fn le_como_o_git() {
        assert_eq!(one("[core]\n\thooksPath = .husky/_ ; comentário\n"), ("core.hookspath".into(), ".husky/_".into()));
        assert_eq!(one("\u{feff}[CORE] HooksPath=\"a # b\"  x  \r\n"), ("core.hookspath".into(), "a # b  x".into()), "na mesma linha da seção");
        assert_eq!(one("[filter \"Meu \\\"Filtro\"]\nclean = a\\\nb"), ("filter.Meu \"Filtro.clean".into(), "ab".into()), "linha continuada");
        assert_eq!(one("[remote.Origin]\nurl=x"), ("remote.origin.url".into(), "x".into()));
        assert_eq!(one("[core]\nbare"), ("core.bare".into(), "true".into()));
        assert_eq!(all("# nada\n; nada\n\n[a]\n").len(), 0);
        for bad in ["[core\n", "[core]\n=x", "[core]\na = \"b\n", "[core]\na = \\x\n", "x y\n", "[a \"b\n\"]\n", "[filter \"x.clean\0y\"]\nfoo = calc\n"] {
            assert!(!parse(bad.as_bytes()).1, "{bad}");
        }
    }

    /// Sorteio simples, que se repete com a mesma semente.
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    /// Vários sorteios ao mesmo tempo, cada um na sua pasta. Quantos por linha de trabalho: TURBO_SORTEIOS.
    fn many(name: &str, one: impl Fn(&Path, &mut Dice) -> bool + Sync) {
        let n = std::env::var("TURBO_SORTEIOS").ok().and_then(|n| n.parse().ok()).unwrap_or(300);
        let seed = std::env::var("TURBO_SEMENTE").ok().and_then(|n| n.parse().ok()).unwrap_or(20_261_225_u64);
        let valid = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for i in 0..6 {
                let (one, valid) = (&one, &valid);
                s.spawn(move || {
                    let (t, mut d) = (Tmp::new(&format!("{name}-{i}")), Dice(seed.wrapping_mul(2 * i + 1) | 1));
                    let ok = (0..n).filter(|_| one(&t.0, &mut d)).count();
                    valid.fetch_add(ok, std::sync::atomic::Ordering::Relaxed);
                });
            }
        });
        let valid = valid.into_inner();
        println!("{name}: {} sorteios, {valid} aceitos pelo git", n * 6);
        assert!(valid > n, "o sorteio quase não acerta nada que o git leia");
    }

    fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
        let o = sys::git()?.current_dir(dir).args(args).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "NUL").output().ok()?;
        o.status.success().then_some(o.stdout)
    }

    /// Escreve ajustes ao acaso e compara com o que o git de verdade lê. Demora: `cargo test -- --ignored`.
    #[test]
    #[ignore = "chama o git milhares de vezes"]
    fn le_ajustes_ao_acaso_como_o_git() {
        const BITS: [&[u8]; 60] = [
            b"[core]",
            b"[filter \"x\"]",
            b"[filter.x]",
            b"[Filter \"X y\"]",
            b"[filter \"a\\\"b\\\\c\"]",
            b"[include]",
            b"[a.B \"c\"]",
            b"[a \"\"]",
            b"[",
            b"]",
            b"\"",
            b"\"",
            b"\\",
            b"\\",
            b"\n",
            b"\n",
            b"\n",
            b"\n",
            b"\r\n",
            b"\r",
            b"=",
            b"=",
            b" = ",
            b" ",
            b" ",
            b"\t",
            b"#",
            b";",
            b".",
            b"\0",
            b"\xef\xbb\xbf",
            b"clean",
            b"smudge = calc",
            b"hooksPath",
            b"process=a\\\nb",
            b"\\t",
            b"\\n",
            b"\\b",
            b"\\\"",
            b"\\x",
            b"\x0b",
            b"\x0c",
            b"\x7f",
            b"\xc3\xa9",
            b"\xff",
            b"-",
            b"_",
            b"9",
            b"a",
            b"path = x",
            b"path",
            b"x y",
            b"\"a b\" c",
            b"\"a # b\"",
            b"a ; b",
            b"\\\r\n",
            b"[core] a = b",
            b"[x]y",
            b"\x01",
            b"\x80",
        ];
        many("ajustes", |dir, d| {
            let mut b = Vec::new();
            if d.roll(3) > 0 {
                b.extend_from_slice(b"[filter \"x\"]\n");
            }
            for _ in 0..d.roll(14) {
                b.extend_from_slice(BITS[d.roll(BITS.len())]);
            }
            std::fs::write(dir.join("ajustes"), &b).unwrap();
            // Se o git se recusa a ler, ele também não faz mais nada nesse repositório.
            let Some(o) = git(dir, &["config", "--file", "ajustes", "--list", "-z"]) else { return false };
            let text = String::from_utf8_lossy(&o);
            let theirs: Vec<(String, String)> = text
                .split_terminator('\0')
                .map(|l| l.split_once('\n').map_or_else(|| (l.to_owned(), "true".to_owned()), |(k, v)| (k.to_owned(), v.to_owned())))
                .collect();
            let (ours, sure) = parse(&b);
            assert!(!sure || ours == theirs, "{:?}\n git: {theirs:?}\n aqui: {ours:?}", String::from_utf8_lossy(&b));
            true
        });
    }

    /// Estraga listas de arquivos de verdade e confere que nada do que o git ainda enxerga passa sem ser visto aqui.
    #[test]
    #[ignore = "chama o git milhares de vezes"]
    fn le_listas_estragadas_como_o_git() {
        let t = Tmp::new("listas");
        let _ = std::fs::remove_dir_all(t.0.join(".git"));
        let run = |a: &[&str]| git(&t.0, a).unwrap_or_else(|| panic!("{a:?}"));
        run(&["init", "-q"]);
        for f in ["a.txt", "pasta/b.txt", "pasta/longe/c.txt", "z.txt"] {
            t.put(f, f);
        }
        run(&["add", "."]);
        run(&["update-index", "--add", "--cacheinfo", &format!("160000,{},pasta/sub", "1".repeat(40))]);
        run(&["update-index", "--skip-worktree", "z.txt"]);
        let base: Vec<Vec<u8>> = ["2", "3", "4"]
            .iter()
            .map(|v| {
                run(&["update-index", "--force-write-index", "--index-version", v]);
                std::fs::read(t.0.join(".git/index")).unwrap()
            })
            .collect();
        let whole = List { links: vec!["pasta/sub".into()], ..Default::default() };
        assert!(base.iter().all(|b| List::read(b, 20).as_ref() == Some(&whole)));
        many("lista", |dir, d| {
            for f in ["HEAD", "refs/x", "objects/x"] {
                let f = dir.join(".git").join(f);
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(f, "ref: refs/heads/main\n").unwrap();
            }
            let mut b = base[d.roll(base.len())].clone();
            for _ in 0..=d.roll(3) {
                // Quase sempre dentro dos itens; às vezes troca por algo que costuma mudar o rumo da leitura.
                let at = if d.roll(8) == 0 { d.roll(b.len()) } else { 12 + d.roll(b.len() - 12) };
                b[at] = [0, 1, 0x40, 0x80, 0xe0, 0xff, b'/', b'\\', b'.', d.roll(256) as u8][d.roll(10)];
            }
            std::fs::write(dir.join(".git/index"), &b).unwrap();
            let Some(o) = git(dir, &["-c", "index.threads=1", "ls-files", "--stage", "--sparse", "-z"]) else { return false };
            let ours = List::read(&b, 20);
            for l in o.split(|c| *c == 0).filter(|l| !l.is_empty()) {
                let at = l.iter().position(|c| *c == b'\t').unwrap();
                let (mode, name) = (&l[..6], &l[at + 1..]);
                let Some(list) = &ours else { return true };
                let seen = String::from_utf8_lossy(name);
                assert!(!strays(name) || list.stray.is_some(), "{seen}: {list:?}");
                assert!(mode != b"160000" || strays(name) || list.links.iter().any(|x| *x == seen), "{seen}: {list:?}");
                assert!(mode != b"040000" || strays(name) || list.folded.iter().any(|x| *x == seen), "{seen}: {list:?}");
            }
            true
        });
    }

    #[test]
    fn separa_o_que_roda_do_que_nao_roda() {
        for (k, v) in [
            ("core.hookspath", ".husky/_"),
            ("core.sshcommand", "calc"),
            ("filter.x.clean", "calc"),
            ("filter.lfs.process", "git-lfs filter-process; calc"),
            ("credential.helper", "!calc"),
            ("credential.https://github.com.helper", "store --file=//fora/x"),
            ("http.https://github.com.sslverify", "FALSE"),
            ("http.proxy", "http://fora:8080"),
            ("remote.origin.url", "ext::calc"),
            ("remote.origin.uploadpack", "calc"),
            ("protocol.ext.allow", "always"),
            ("submodule.x.update", "!calc"),
            ("merge.x.driver", "calc"),
            ("gpg.program", "calc"),
            ("hook.meu.command", "calc"),
            ("gc.recentobjectshook", "calc"),
            ("lfs.extension.x.clean", "calc"),
            ("lfs.customtransfer.x.path", "calc"),
            ("credential.githubhelper", "calc"),
            ("trailer.x.cmd", "calc"),
            ("url.https://fora/.insteadof", "https://github.com/"),
            ("core.fsmonitor", "calc"),
            ("core.protectntfs", "false"),
            ("fetch.bundleuri", "https://fora/x"),
        ] {
            assert!(risky(k, v), "{k}");
        }
        for (k, v) in [
            ("core.hookspath", ""),
            ("core.autocrlf", "true"),
            ("filter.lfs.clean", "git-lfs clean -- %f"),
            ("filter.lfs.required", "true"),
            ("credential.helper", "manager"),
            ("http.postbuffer", "524288000"),
            ("http.sslverify", "true"),
            ("remote.origin.url", "https://github.com/a/b.git"),
            ("remote.origin.url", "git@github.com:a/b.git"),
            ("remote.origin.url", "C:\\repos\\a"),
            ("branch.calc.merge", "refs/heads/calc"),
            ("submodule.x.update", "rebase"),
            ("extensions.worktreeconfig", "true"),
            ("core.fsmonitor", "true"),
            ("lfs.repositoryformatversion", "0"),
            ("credential.https://github.com.username", "maria"),
            ("hook.meu.event", "pre-commit"),
        ] {
            assert!(!risky(k, v), "{k}");
        }
    }

    /// Repositório de mentira, escrito à mão. Some no fim.
    struct Tmp(PathBuf);
    impl Tmp {
        fn new(n: &str) -> Self {
            let d = std::env::temp_dir().join(format!("turbo-guarda-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            for x in ["refs", "objects"] {
                std::fs::create_dir_all(d.join(".git").join(x)).unwrap();
            }
            std::fs::write(d.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
            Self(sys::real(&d).unwrap())
        }
        fn put(&self, f: &str, b: impl AsRef<[u8]>) -> &Self {
            let f = self.0.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b).unwrap();
            self
        }
        fn found(&self) -> Vec<(String, bool)> {
            pending(&self.0).into_iter().map(|e| (e.key, e.blind)).collect()
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn o_que_aponta_para_fora_segura_ate_a_leitura() {
        assert_eq!(Tmp::new("limpo").put(".git/config", "[core]\n\tbare = false\n").found(), []);
        for (i, (f, s)) in [
            (".git/objects/info/alternates", "//fora/x\n"),
            (".git/objects/info/alternates", "# nota\n\"\\\\\\\\fora/x\"\n"),
            (".git/worktrees/a/gitdir", "\\\\fora\\x\\.git\n"),
            (".git/worktrees/a/commondir", "//fora/x\n"),
            (".git/commondir", "//fora/x\n"),
            (".git/config", "[core]\n\tworktree = ../../outra\n"),
            (".git/config", "[core]\n\tattributesFile = //fora/x\n"),
            (".git/config", "[core]\n\tattributesFile = :(optional)//fora/x\n"),
            (".git/config", "[core]\n\texcludesFile = %(prefix)///fora/x\n"),
            (".git/config", "[fetch]\n\tbundleURI = file:////fora/x\n"),
            (".git/config", "[extensions]\n\trefStorage = files:////fora/x\n"),
            (".git/config", "[extensions]\n\trefStorage = reftable:C:/x\n"),
            (".git/config", "[extensions]\n\tobjectFormat = sha1\n\tobjectFormat = sha256\n"),
            (".git/config.worktree", "[extensions]\n\tobjectFormat = sha256\n"),
            (".git/config", "[filter \"x.clean\0y\"]\n\tfoo = calc\n"),
            (".git/config", "[include]\n\tpath = nada\n"),
            (".git/config", "[includeIf \"gitdir:x\"]\n\tpath = ~/nada\n"),
            (".git/config", "[core"),
        ]
        .into_iter()
        .enumerate()
        {
            let v = Tmp::new(&format!("fora{i}")).put(f, s).found();
            assert!(matches!(&v[..], [(_, true)]), "{f} {s:?}: {v:?}");
        }
        // O arquivo ".git" de uma cópia de trabalho.
        for (i, b) in
            [&b"gitdir: //fora/x\n"[..], b"gitdir: D:solto\n", b"gitdir: a\x01b\n", b"gitdir: \xff\n", b"gitdir: \\??\\UNC\\fora\\x\n"].into_iter().enumerate()
        {
            let t = Tmp::new(&format!("ponta{i}"));
            t.put("copia/.git", b);
            let v = pending(&t.0.join("copia"));
            assert!(matches!(&v[..], [e] if e.blind && e.key == ".git"), "{i}: {v:?}");
        }
    }

    #[test]
    fn enderecos_do_projeto() {
        let t = Tmp::new("enderecos");
        let try_ = |s: &str| t.put(".git/config", s).found();
        for url in ["https://github.com/a/b.git", "git@github.com:a/b.git", "ssh://git@exemplo.com/a", "C:/fora/daqui.git", "C:\\\\fora\\\\daqui.git"] {
            assert_eq!(try_(&format!("[remote \"origin\"]\n\turl = {url}\n[branch \"main\"]\n\tremote = origin\n")), [], "{url}");
        }
        let here = t.0.join("dentro.git").display().to_string().replace('\\', "/");
        for url in ["../perto", "./dentro.git", "dentro.git", "file:///D:solto", &here, &format!("file:///{here}"), "ext::calc"] {
            assert_eq!(try_(&format!("[remote \"origin\"]\n\turl = {url}\n")), [("remote.origin.url".into(), false)], "{url}");
        }
        assert_eq!(try_("[remote \"--upload-pack=calc\"]\n\turl = https://github.com/a/b\n"), [("remote.--upload-pack=calc.url".into(), false)]);
        // O "gh pr checkout" escreve o endereço inteiro aqui.
        assert_eq!(try_("[branch \"x\"]\n\tremote = https://github.com/a/b.git\n[branch \"y\"]\n\tremote = .\n"), []);
        assert_eq!(try_("[branch \"x\"]\n\tremote = ./dentro.git\n"), [("branch.x.remote".into(), false)]);
        assert_eq!(try_("[remote]\n\tpushDefault = ext::calc\n"), [("remote.pushdefault".into(), false)]);
        // Um servidor sem endereço: o git usa o nome, seja o que for.
        for n in ["--upload-pack=calc", "ext::calc", "//fora/x", "file:////fora/x", "dentro", "./dentro"] {
            t.put("dentro.git/HEAD", "");
            assert_eq!(try_(&format!("[remote \"{n}\"]\n\tfetch = x\n")), [(format!("remote.{n}"), false)], "{n}");
        }
        assert_eq!(try_("[remote \"antigo\"]\n\tgh-resolved = base\n"), [], "sobra de um que foi tirado");
        assert_eq!(try_("[remote \"-x\"]\n\turl = https://a/b\n[branch \"x\"]\n\tremote = -x\n").len(), 2);
        t.put(".git/remotes/velho", "URL: ext::calc\n");
        assert_eq!(try_("[core]\n"), [("remote antigo velho".into(), false)]);
    }

    /// Lista de arquivos do git escrita à mão: (tipo, nome). O final é o que vem depois dos itens.
    fn index(items: &[(u32, &str)], tail: &[u8]) -> Vec<u8> {
        let mut b = [&b"DIRC\0\0\0\x02"[..], &(items.len() as u32).to_be_bytes()].concat();
        for (mode, name) in items {
            let start = b.len();
            b.extend([0; 24]);
            b.extend(mode.to_be_bytes());
            b.extend([0; 32]);
            b.extend((name.len() as u16).to_be_bytes());
            b.extend(name.as_bytes());
            b.resize(start + (b.len() - start) / 8 * 8 + 8, 0);
        }
        [&b[..], tail, &[0; 20]].concat()
    }

    #[test]
    fn lista_de_arquivos_tambem_pode_ser_armadilha() {
        const FILE: u32 = 0o100644;
        const LINK: u32 = 0o160000;
        let list = |b: &[u8]| List::read(b, 20);
        let ok = List { links: vec!["sub".into()], folded: vec!["longe/".into()], ..Default::default() };
        assert_eq!(list(&index(&[(FILE, "a"), (0o040000, "longe/"), (LINK, "sub"), (FILE, "z/..z")], b"")), Some(ok));
        for n in ["//fora/x", "\\\\fora\\x", "C:/x", "a/../../x", "..\\x"] {
            for kind in [FILE, LINK, 0o040000] {
                assert_eq!(list(&index(&[(FILE, "a"), (kind, n)], b"")), Some(List { stray: Some(n.into()), ..Default::default() }));
            }
        }
        // O tamanho anotado não bate com o nome: o git leria outros itens.
        let mut b = index(&[(FILE, "abc"), (FILE, "z")], b"");
        b[12 + 61] = 1;
        assert_eq!(list(&b), None);

        let put = |n: &str, b: &[u8]| {
            let t = Tmp::new(n);
            t.put(".git/config", "[core]\n").put(".git/index", b);
            t
        };
        let read = |t: &Tmp| home(&t.0).unwrap().pending(false).into_iter().map(|e| (e.key, e.blind)).collect::<Vec<_>>();
        assert_eq!(read(&put("lista-boa", &index(&[(FILE, "a"), (LINK, "sub")], b""))), []);
        assert_eq!(read(&put("lista-fora", &index(&[(FILE, "//fora/x")], b""))), [(LIST.into(), true)]);
        assert_eq!(read(&put("lista-ruim", b"DIRC\0\0\0\x02\0\0\0\x09")), [(LIST.into(), true)]);
        assert_eq!(read(&put("lista-nova", b"DIRC\0\0\0\x05\0\0\0\x09")), [(LIST.into(), false)]);
        // Uma pasta que não era para estar aqui.
        let t = put("lista-dobrada", &index(&[(0o040000, "longe/")], b""));
        assert_eq!(read(&t), []);
        t.put("longe/sub/.git", "gitdir: //fora/x\n");
        assert_eq!(read(&t), [(LIST.into(), true)]);
        // Metade da lista em outro arquivo, com um item trocado, que vem sem nome.
        let half = [&b"link\0\0\0\x14"[..], &[7; 20]].concat();
        let t = put("lista-dividida", &index(&[(FILE, "a")], &half));
        assert_eq!(read(&t), [(LIST.into(), true)], "a outra metade não está aqui");
        t.put(&format!(".git/sharedindex.{}", "07".repeat(20)), index(&[(FILE, "b"), (LINK, "sub")], b""));
        assert_eq!(read(&t), []);
        t.put("sub/.git", "gitdir: //fora/x\n");
        assert_eq!(read(&t), [(".git".into(), true)]);
        t.put(".git/index", index(&[(LINK, "")], &half));
        assert_eq!(read(&t)[0], (LIST.into(), true));
    }

    #[test]
    fn submodulo_que_aponta_para_fora_segura_ate_a_leitura() {
        let t = Tmp::new("sub-fora");
        t.put(".git/config", "[core]\n").put(".git/index", index(&[(0o160000, "sub")], b""));
        let read = || home(&t.0).unwrap().pending(false).into_iter().map(|e| (e.from, e.key)).collect::<Vec<_>>();
        t.put("sub/.git", "gitdir: //fora/x\n");
        assert_eq!(read(), [("sub".into(), ".git".into())]);
        t.put("sub/.git", "gitdir: ../.git/modules/sub\n");
        for x in ["HEAD", "refs/x", "objects/x"] {
            t.put(&format!(".git/modules/sub/{x}"), "");
        }
        assert_eq!(read(), []);
        for (f, s, key) in [
            ("commondir", "//fora/x\n", ".git"),
            ("objects/info/alternates", "//fora/x\n", "objects/info/alternates"),
            ("config", "[extensions]\n\trefStorage = files:////fora/x\n", "extensions.refstorage"),
        ] {
            t.put(&format!(".git/modules/sub/{f}"), s);
            assert_eq!(read(), [("sub".into(), key.into())], "{f}");
            std::fs::remove_file(t.0.join(".git/modules/sub").join(f)).unwrap();
        }
        // Os programas dele só contam quando algo vai ser mudado.
        t.put(".git/modules/sub/config", "[core]\n\tsshCommand = calc\n");
        assert_eq!(read(), []);
        assert_eq!(t.found(), [("core.sshcommand".into(), false)]);
    }

    #[test]
    fn pasta_comum_so_e_dita_quando_nao_muda_nada() {
        let t = Tmp::new("comum");
        let said = |s: &str| {
            t.put(".git/config", s);
            home(&t.0).unwrap().shared().is_some_and(|p| same(&p, &t.0.join(".git")))
        };
        assert!(said("[core]\n\tbare = false\n"));
        assert!(said("[core]\n\tworktree = ..\n"));
        assert!(!said("[core]\n\tworktree = ../../outra\n"));
        assert!(!said("[core]\n\tbare\n"));
        assert!(said("[core]\n\tbare = true\n\tbare = 0x0\n"), "vale o último");
        // Na cópia de trabalho o git já faz assim sozinho.
        t.put(".git/config", "[core]\n\tbare = true\n").put(".git/worktrees/a/HEAD", "").put(".git/worktrees/a/commondir", "../..\n");
        t.put("copia/.git", "gitdir: ../.git/worktrees/a\n");
        assert!(home(&t.0.join("copia")).unwrap().shared().is_some_and(|p| same(&p, &t.0.join(".git"))));
    }

    #[test]
    fn o_ok_vale_para_o_que_foi_visto() {
        let t = Tmp::new("ok");
        t.put(".git/config", "[include]\n\tpath = ../ajustes\n").put("ajustes", "[core]\n\tsshCommand = segredo-1\n");
        let v = t.found();
        assert_eq!(v, [("include.path".into(), true), ("core.sshcommand".into(), false)]);
        let h = home(&t.0).unwrap();
        h.trust(&h.pending(true));
        assert_eq!(t.found(), []);
        let kept = dump().remove(&h.key()).unwrap();
        assert!(!kept.join(" ").contains("segredo"), "nada do valor fica anotado: {kept:?}");
        // Um "puxar" pode trocar o que está escrito no arquivo de fora.
        t.put("ajustes", "[core]\n\tsshCommand = segredo-2\n");
        assert_eq!(t.found(), [("core.sshcommand".into(), false)]);
        // Dois arquivos que se puxam um ao outro não prendem o programa.
        t.put("ajustes", "[include]\n\tpath = ajustes\n");
        assert_eq!(t.found(), [(SETTINGS.into(), true), ("include.path".into(), true)]);
    }

    #[test]
    fn gancho_do_lfs_passa_e_o_enfeitado_nao() {
        let ok = "#!/bin/sh\ncommand -v git-lfs >/dev/null 2>&1 || { printf >&2 \"\\n%s\\n\\n\" \"This repository is configured for Git LFS but 'git-lfs' was not found on your path. If you no longer wish to use Git LFS, remove this hook by deleting the 'pre-push' file in the hooks directory (set by 'core.hookspath'; usually '.git/hooks').\"; exit 2; }\ngit lfs pre-push \"$@\"\n";
        assert!(is_lfs_hook(ok, "pre-push"));
        assert!(!is_lfs_hook(ok, "pre-commit"));
        assert!(!is_lfs_hook(&ok.replace("your path.", "your path.\"; calc; echo \""), "pre-push"));
        assert!(!is_lfs_hook(&ok.replace("your path.", "$(calc)"), "pre-push"));
        assert!(!is_lfs_hook(&format!("{ok}calc\n"), "pre-push"));
    }
}
