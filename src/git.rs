//! Git. Usa o `git` instalado no computador, então login, chaves e ajustes são os de sempre.
//! Nada aqui mexe na tela: são funções que rodam em segundo plano e devolvem dados.

use crate::guard::{self, Home};
use crate::sys;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// Falha já explicada para gente comum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fail {
    pub title: String,
    /// Explicação que ajuda a decidir.
    pub detail: String,
    /// O texto do git, para quem quiser ver.
    pub raw: String,
    pub fix: Fix,
}

/// O que o programa pode oferecer para resolver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    None,
    /// Puxar e enviar de novo.
    PullPush,
    /// Instalar o git.
    GetGit,
    /// Confiar na pasta de outro usuário.
    Trust,
    /// Guardar as mudanças, puxar e devolver.
    StashPull,
    /// Entrar no GitHub.
    Login,
    /// Publicar o ramo pela primeira vez.
    Publish,
    /// Abrir o que ficou em conflito.
    Clash,
    /// Dizer se confia nos programas que o projeto quer rodar.
    Rely,
}

impl Fail {
    pub fn new(title: impl Into<String>) -> Self {
        Self { title: title.into(), detail: String::new(), raw: String::new(), fix: Fix::None }
    }
    pub fn detail(mut self, s: impl Into<String>) -> Self {
        self.detail = s.into();
        self
    }
}

pub type Res<T> = Result<T, Fail>;

/// Ajustes que valem para toda chamada. Os que o repositório poderia usar para rodar um programa ao ser só lido vão
/// desligados sempre; o resto passa pelo `guard`.
const ALWAYS: [&str; 16] = [
    "core.quotepath=false",
    "color.ui=false",
    "core.longpaths=true",
    "i18n.logOutputEncoding=UTF-8",
    // As diferenças são lidas aqui: o formato não pode mudar com o gosto de cada computador.
    "diff.noprefix=false",
    "diff.mnemonicPrefix=false",
    "diff.srcPrefix=a/",
    "diff.dstPrefix=b/",
    "core.fsmonitor=false",
    "log.showSignature=false",
    // Uma pasta com cara de repositório pode vir escondida dentro de um projeto clonado. Só vale a que tem ".git".
    "safe.bareRepository=explicit",
    // Repositório dentro de repositório tem ajustes próprios. O Turbo cuida só do que está aberto.
    "submodule.recurse=false",
    "fetch.recurseSubmodules=false",
    "push.recurseSubmodules=no",
    "diff.submodule=short",
    // Com várias linhas de trabalho o git lê a lista de arquivos por um atalho escrito nela mesma, que poderia mostrar
    // a ele itens que o `guard` não vê.
    "index.threads=1",
];

fn base(root: &Path) -> Res<(Command, Option<Home>)> {
    let mut c = sys::git().ok_or_else(missing)?;
    c.current_dir(root)
        .args(ALWAYS.iter().flat_map(|s| ["-c", s]))
        .env("LC_ALL", "C.UTF-8")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Se o Turbo foi aberto de dentro de um gancho do git, estas variáveis apontariam para outro repositório.
    for v in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
        "GIT_COMMON_DIR",
        "GIT_NAMESPACE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        c.env_remove(v);
    }
    let home = guard::home(root);
    // O git usa o mesmo repositório que foi conferido aqui, e não um que esteja mais acima.
    if let Some(up) = home.as_ref().and_then(|h| h.top.parent()) {
        c.env("GIT_CEILING_DIRECTORIES", up);
    }
    Ok((c, home))
}

fn missing() -> Fail {
    let mut f = Fail::new("O Git não está instalado neste computador").detail("É ele que conversa com o GitHub. Instale e tente de novo.");
    f.fix = Fix::GetGit;
    f
}

fn no_run(e: &std::io::Error) -> Fail {
    Fail::new("Não consegui rodar o git").detail(e.to_string())
}

/// Leitura: nunca trava o repositório para outros programas que estejam usando, e nunca roda nada que venha dele.
fn reader(root: &Path) -> Res<Command> {
    let (mut c, home) = base(root)?;
    c.env("GIT_OPTIONAL_LOCKS", "0");
    let ask = home.as_ref().map(|h| h.pending(false)).unwrap_or_default();
    if ask.iter().any(|e| e.blind) {
        return Err(rely("Este projeto precisa do seu ok antes de abrir", "Os ajustes de git dele apontam para fora desta pasta."));
    }
    guard::muffle(&ask, &mut c);
    share(&mut c, home.as_ref());
    Ok(c)
}

/// Diz ao git qual é a pasta comum deste repositório, que ele usa também para os soltos que achar no caminho. Só onde
/// nenhum programa do projeto roda junto: ele levaria isso para outras pastas.
fn share(c: &mut Command, home: Option<&Home>) {
    if let Some(d) = home.and_then(Home::shared) {
        c.env("GIT_COMMON_DIR", d.to_string_lossy().replace('\\', "/"));
    }
}

fn rely(title: &str, detail: &str) -> Fail {
    Fail { fix: Fix::Rely, ..Fail::new(title).detail(detail) }
}

fn read(root: &Path, args: &[&str]) -> Res<Vec<u8>> {
    done(reader(root)?.args(args).output().map_err(|e| no_run(&e))?)
}

/// Diferenças entre commits. Os nomes que estão lá dentro podem ser qualquer coisa, e para cada pasta citada o git abriria
/// o ".gitattributes" dela no disco. Uma chamada "\\servidor\x" levaria a outro computador. Assim ele lê esses
/// arquivos do próprio commit.
fn read_commit(root: &Path, id: &str, args: &[&str]) -> Res<Vec<u8>> {
    done(reader(root)?.env("GIT_ATTR_SOURCE", id).args(args).output().map_err(|e| no_run(&e))?)
}

/// Alteração ou conversa com a internet: só depois do ok, se o projeto traz programas próprios.
fn writer(root: &Path) -> Res<(Command, Option<Home>)> {
    let (c, home) = base(root)?;
    if home.as_ref().is_some_and(|h| !h.pending(true).is_empty()) {
        return Err(rely("Este projeto quer rodar programas próprios", "Abra o projeto para ver quais são e dizer se confia."));
    }
    Ok((c, home))
}

/// Os ajustes escritos no próprio repositório, contados pelo git, com os arquivos que eles puxam.
pub fn own_settings(top: &Path) -> Option<Vec<(String, String)>> {
    let o = base(top).ok()?.0.args(["config", "--list", "--show-scope", "-z"]).output().ok()?;
    if !o.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&o.stdout);
    let mut it = text.split('\0');
    let mut out = Vec::new();
    while let Some((scope, kv)) = it.next().zip(it.next()) {
        if scope == "local" || scope == "worktree" {
            let (k, v) = kv.split_once('\n').unwrap_or((kv, "true"));
            out.push((k.to_owned(), v.to_owned()));
        }
    }
    Some(out)
}

fn read_text(root: &Path, args: &[&str]) -> Res<String> {
    Ok(String::from_utf8_lossy(&read(root, args)?).into_owned())
}

/// Alteração curta (não fala com a internet).
fn write(root: &Path, args: &[&str], input: Option<&[u8]>) -> Res<String> {
    run(writer(root)?.0, args, input)
}

fn run(mut c: Command, args: &[&str], input: Option<&[u8]>) -> Res<String> {
    c.args(args);
    if input.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut p = c.spawn().map_err(|e| no_run(&e))?;
    if let (Some(data), Some(mut i)) = (input, p.stdin.take()) {
        let _ = i.write_all(data);
    }
    let o = p.wait_with_output().map_err(|e| no_run(&e))?;
    done(o).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Ajuste do computador inteiro, que não é de projeto nenhum.
fn write_global(args: &[&str]) -> Res<()> {
    let mut a = vec!["config", "--global"];
    a.extend(args);
    done(base(&std::env::temp_dir())?.0.args(a).output().map_err(|e| no_run(&e))?).map(|_| ())
}

fn done(o: Output) -> Res<Vec<u8>> {
    if o.status.success() {
        return Ok(o.stdout);
    }
    let mut msg = String::from_utf8_lossy(&o.stderr).trim().to_owned();
    if msg.is_empty() {
        msg = String::from_utf8_lossy(&o.stdout).trim().to_owned();
    }
    Err(explain(&msg))
}

const NO_REPO: &str = "Esta pasta não é um repositório git";
pub const NO_NAME: &str = "O git ainda não sabe o seu nome e e-mail";

/// Traduz o que o git reclamou.
pub fn explain(msg: &str) -> Fail {
    let low = msg.to_lowercase();
    let has = |s: &str| low.contains(s);
    let (title, fix) = if has("could not resolve host")
        || has("unable to access") && has("could not connect")
        || has("network is unreachable")
        || has("connection timed out")
    {
        ("Sem internet, ou o GitHub não respondeu", Fix::None)
    } else if has("authentication failed")
        || has("could not read username")
        || has("could not read password")
        || has("terminal prompts disabled")
        || has("invalid username or token")
        || has("permission denied (publickey")
        || has("host key verification failed")
    {
        ("O GitHub não aceitou o login", Fix::Login)
    } else if has("repository not found") || has("the requested url returned error: 403") || has("permission to") && has("denied to") {
        ("Sua conta não tem acesso a esse repositório, ou ele não existe mais", Fix::Login)
    } else if has("[rejected]") || has("non-fast-forward") || has("fetch first") {
        ("Tem novidade no GitHub que você ainda não puxou", Fix::PullPush)
    } else if has("not possible to fast-forward") || has("divergent branches") {
        ("Tem commit seu e commit novo no GitHub ao mesmo tempo, então é preciso juntar", Fix::None)
    } else if has("gh001") || has("file size limit") {
        ("Tem arquivo grande demais nos commits: o GitHub só aceita até 100 MB", Fix::None)
    } else if has("gh007") || has("private email address") {
        ("O GitHub barrou o envio para não mostrar o seu e-mail particular", Fix::None)
    } else if has("push cannot contain secrets") || has("secret scanning") {
        ("O GitHub barrou o envio: tem senha ou chave escrita em algum commit", Fix::None)
    } else if has("protected branch") || has("gh006") || has("gh013") {
        ("Esse ramo é protegido: o envio precisa passar por um pull request", Fix::None)
    } else if has("would be overwritten by merge")
        || has("would be overwritten by checkout")
        || has("please commit your changes or stash them")
        || has("you have unstaged changes")
        || has("your index contains uncommitted changes")
        || has("untracked working tree files would be overwritten")
    {
        ("Você tem mudanças que esta ação apagaria", Fix::StashPull)
    } else if has("needs merge")
        || has("not concluded your merge")
        || has("unmerged files")
        || has("unmerged paths")
        || has("middle of a merge")
        || has("resolve your current index first")
        || has("already have an outstanding")
        || has("merge_head exists")
    {
        ("Termine primeiro a junção que está no meio", Fix::Clash)
    } else if has("conflict") && (has("automatic merge failed") || has("could not apply") || has("merge conflict")) {
        ("Deu conflito: o mesmo trecho mudou nos dois lados", Fix::Clash)
    } else if has("no upstream branch") || has("no tracking information") || has("has no upstream") {
        ("Este ramo ainda não existe no GitHub", Fix::Publish)
    } else if has("couldn't find remote ref") || has("no such ref was fetched") {
        ("Este ramo foi apagado no GitHub", Fix::None)
    } else if has("index.lock") || has("another git process") || has("cannot lock ref") {
        ("Outro programa está usando o git nesta pasta agora. Tente de novo em instantes", Fix::None)
    } else if has("filename too long") {
        ("Um dos arquivos tem o caminho comprido demais para o Windows", Fix::None)
    } else if has("unable to unlink")
        || has("unable to create file")
        || has("failed to delete")
        || has("permission denied")
        || has("being used by another process")
    {
        ("Um arquivo está preso por outro programa. Feche quem está usando e tente de novo", Fix::None)
    } else if has("please tell me who you are") || has("empty ident name") || has("unable to auto-detect email") {
        (NO_NAME, Fix::None)
    } else if has("is already checked out at") || has("is already used by worktree") {
        ("Esse ramo já está aberto em outra pasta", Fix::None)
    } else if has("already exists") && has("branch") {
        ("Já existe um ramo com esse nome", Fix::None)
    } else if has("is not a valid branch name") || has("not a valid ref") {
        ("Esse nome não serve para um ramo", Fix::None)
    } else if has("contains modified or untracked files") {
        ("Essa pasta tem mudanças que não foram guardadas", Fix::None)
    } else if has("nothing to commit") || has("nothing added to commit") {
        ("Não há nada para guardar", Fix::None)
    } else if has("detected dubious ownership") {
        ("Esta pasta foi criada por outro usuário do Windows, e o git não mexe nela sem o seu ok", Fix::Trust)
    } else if has("must be run in a work tree") || has("cannot use bare repository") {
        ("Esta pasta guarda só o histórico do git, sem os arquivos do projeto", Fix::None)
    } else if has("unrelated histories") {
        ("Os dois lados não têm nenhum commit em comum, então o git não junta sozinho", Fix::None)
    } else if has("not a git repository") {
        (NO_REPO, Fix::None)
    } else if has("no configured push destination") || has("does not appear to be a git repository") || has("no such remote") {
        ("Este projeto ainda não tem endereço no GitHub", Fix::Publish)
    } else if has("already exists and is not an empty directory") {
        ("Já existe uma pasta com esse nome, e ela não está vazia", Fix::None)
    } else if has("rpc failed") || has("early eof") || has("hung up unexpectedly") || has("connection was reset") || has("connection reset") || has("timed out")
    {
        ("A conexão caiu no meio. Tente de novo", Fix::None)
    } else if has("hook") && (has("failed") || has("declined")) {
        return Fail::new("Uma verificação do projeto barrou").detail(msg);
    } else {
        // Caso que ainda não sei traduzir: melhor mostrar o que o git disse do que esconder.
        return Fail::new("O git recusou").detail(msg);
    };
    Fail { title: title.into(), detail: String::new(), raw: msg.to_owned(), fix }
}

// ---- onde estamos ----

#[derive(Clone, Debug, Default)]
pub struct Place {
    pub top: PathBuf,
    pub dir: PathBuf,
    pub common: PathBuf,
}

/// Descobre o repositório de uma pasta. `Ok(None)` se ela ainda não usa o git.
pub fn locate(folder: &Path) -> Res<Option<Place>> {
    let s = match read_text(folder, &["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir", "--git-common-dir", "--show-cdup"]) {
        Ok(s) => s,
        Err(e) => {
            let said = if e.raw.is_empty() { e.detail.clone() } else { e.raw.clone() };
            // O arquivo .git aponta para um projeto que saiu do lugar.
            if said.contains("gitfile") || e.title == NO_REPO && folder.join(".git").is_file() {
                let mut f = Fail::new("Esta cópia perdeu a ligação com o projeto dela")
                    .detail("A pasta do projeto principal foi movida ou apagada. Os arquivos daqui continuam no lugar.");
                f.raw = said;
                return Err(f);
            }
            return if e.title == NO_REPO { Ok(None) } else { Err(e) };
        }
    };
    let mut l = s.lines().map(|l| PathBuf::from(l.replace('/', "\\")));
    let Some(((top, dir), common)) = l.next().zip(l.next()).zip(l.next()) else { return Ok(None) };
    // O git devolve o endereço verdadeiro. Se a pessoa entrou por um atalho de pasta, vale o caminho dela:
    // com dois endereços para o mesmo arquivo, as marcas do git não achariam o que está aberto.
    let ups = l.next().map_or(0, |up| up.components().count());
    let mine = folder.ancestors().nth(ups).filter(|m| ups == 0 || sys::real(m).is_some_and(|m| sys::real(&top).is_some_and(|t| crate::space::same(&m, &t))));
    let top = mine.map_or(top, Path::to_owned);
    Ok(Some(Place { top, dir, common }))
}

/// Diz ao git que a pasta é de confiança, com o caminho exato que ele mesmo pediu.
pub fn trust(folder: &Path) -> Res<()> {
    let Err(e) = read_text(folder, &["rev-parse", "--show-toplevel"]) else { return Ok(()) };
    let Some(p) = e.raw.split("--add safe.directory ").nth(1).and_then(|s| s.lines().next()) else { return Err(e) };
    write_global(&["--add", "safe.directory", p.trim().trim_matches('\'')])
}

// ---- situação ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Conflict,
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staged {
    No,
    Part,
    Yes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub from: Option<String>,
    pub kind: Kind,
    pub staged: Staged,
    pub add: u32,
    pub del: u32,
    pub binary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Midway {
    Merge,
    Rebase,
    Pick,
    Revert,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// `None` quando está solto, fora de um ramo.
    pub branch: Option<String>,
    pub oid: String,
    pub upstream: Option<String>,
    /// O ramo existia no GitHub e foi apagado lá.
    pub gone: bool,
    pub ahead: u32,
    pub behind: u32,
    pub stashes: u32,
    pub files: Vec<Change>,
    pub midway: Option<Midway>,
    /// Ainda sem nenhum commit.
    pub empty: bool,
}

impl Status {
    pub fn totals(&self) -> (u32, u32) {
        self.files.iter().fold((0, 0), |t, f| (t.0 + f.add, t.1 + f.del))
    }
    pub fn staged(&self) -> usize {
        self.files.iter().filter(|f| f.staged != Staged::No).count()
    }
    pub fn conflicts(&self) -> usize {
        self.files.iter().filter(|f| f.kind == Kind::Conflict).count()
    }
    /// Algum nome leva para fora do projeto? Só quem quer enganar cria um assim.
    fn strays(&self) -> bool {
        self.files.iter().any(|f| guard::strays(f.path.as_bytes()))
    }
}

/// De um submódulo interessa se ele aponta para outro commit. O que mudou lá dentro não entra no commit daqui, e olhar
/// faria o git rodar com os ajustes dele.
const LEAVE_SUBS: &str = "--ignore-submodules=dirty";

pub fn status(p: &Place) -> Res<Status> {
    let mut args = vec!["status", "--porcelain=v2", "--branch", "--show-stash", "--untracked-files=all", LEAVE_SUBS, "-z", "--no-renames"];
    let mut raw = read(&p.top, &args)?;
    let mut st = parse_status(&raw);
    // Para saber se um arquivo só trocou de nome, o git abre as pastas citadas no último commit. Fica para quando algo
    // sumiu e algo nasceu, e nenhum dos nomes leva para fora daqui.
    if moved(&raw) && !st.strays() {
        args.pop();
        raw = read(&p.top, &args)?;
        st = parse_status(&raw);
    }
    let has = |n: &str| p.dir.join(n).exists();
    st.midway = if has("rebase-merge") || has("rebase-apply") {
        Some(Midway::Rebase)
    } else if has("MERGE_HEAD") {
        Some(Midway::Merge)
    } else if has("CHERRY_PICK_HEAD") {
        Some(Midway::Pick)
    } else if has("REVERT_HEAD") {
        Some(Midway::Revert)
    } else {
        None
    };
    if !st.files.is_empty() {
        let base = if st.empty { "--cached" } else { "HEAD" };
        if let Ok(n) = read_work(p, &st, &["diff", "--numstat", "--no-renames", "--no-ext-diff", "--no-textconv", LEAVE_SUBS, "-z", base]) {
            apply_numstat(&mut st, &n);
        }
        count_new_files(&p.top, &mut st);
    }
    Ok(st)
}

/// Alguma linha diz que um arquivo sumiu, e outra que um nasceu?
fn moved(raw: &[u8]) -> bool {
    let has = |c: u8| raw.split(|b| *b == 0).any(|l| l.strip_prefix(b"1 ").is_some_and(|l| l.iter().take(2).any(|x| *x == c)));
    has(b'D') && has(b'A')
}

/// Diferenças desta pasta para o último commit.
fn read_work(p: &Place, st: &Status, args: &[&str]) -> Res<Vec<u8>> {
    if st.strays() { read_commit(&p.top, "HEAD", args) } else { read(&p.top, args) }
}

/// Situação curta, para a lista de projetos: ramo, atraso e quantas mudanças.
pub fn status_brief(folder: &Path) -> Res<Status> {
    let raw = read(folder, &["status", "--porcelain=v2", "--branch", "--untracked-files=normal", LEAVE_SUBS, "-z", "--no-renames"])?;
    Ok(parse_with(&raw, |d| !holds_repo(&folder.join(d), 3)))
}

/// Tem outro repositório dentro desta pasta nova?
fn holds_repo(d: &Path, deep: u8) -> bool {
    d.join(".git").exists()
        || deep > 0
            && std::fs::read_dir(d)
                .is_ok_and(|r| r.filter_map(Result::ok).take(200).any(|e| e.file_type().is_ok_and(|t| t.is_dir()) && holds_repo(&e.path(), deep - 1)))
}

pub fn parse_status(raw: &[u8]) -> Status {
    // Pasta inteira na lista completa é outro repositório lá dentro (cópias de trabalho): não é mudança deste.
    parse_with(raw, |_| false)
}

/// `dirs`: uma pasta nova inteira conta como mudança?
fn parse_with(raw: &[u8], dirs: impl Fn(&str) -> bool) -> Status {
    let text = String::from_utf8_lossy(raw);
    let mut st = Status::default();
    let mut has_ab = false;
    let mut it = text.split('\0');
    while let Some(l) = it.next() {
        if let Some(h) = l.strip_prefix("# ") {
            let (k, v) = h.split_once(' ').unwrap_or((h, ""));
            match k {
                "branch.oid" => {
                    st.empty = v == "(initial)";
                    if !st.empty {
                        st.oid = v.to_owned();
                    }
                }
                "branch.head" => st.branch = (v != "(detached)").then(|| v.to_owned()),
                "branch.upstream" => st.upstream = Some(v.to_owned()),
                "branch.ab" => {
                    has_ab = true;
                    for n in v.split(' ') {
                        let num = n.get(1..).and_then(|n| n.parse().ok()).unwrap_or(0);
                        if n.starts_with('+') { st.ahead = num } else { st.behind = num }
                    }
                }
                "stash" => st.stashes = v.parse().unwrap_or(0),
                _ => {}
            }
            continue;
        }
        let (tag, rest) = l.split_once(' ').unwrap_or((l, ""));
        let mut push = |path: &str, from: Option<String>, x: u8, y: u8, kind: Kind| {
            let staged = match (x, y) {
                (b'.', _) => Staged::No,
                (_, b'.') => Staged::Yes,
                _ => Staged::Part,
            };
            st.files.push(Change { path: path.to_owned(), from, kind, staged, add: 0, del: 0, binary: false });
        };
        match tag {
            "1" => {
                let f: Vec<&str> = rest.splitn(8, ' ').collect();
                if let [xy, _, _, _, _, _, _, path] = f[..] {
                    let (x, y) = (xy.as_bytes()[0], xy.as_bytes()[1]);
                    push(path, None, x, y, kind_of(x, y));
                }
            }
            "2" => {
                let f: Vec<&str> = rest.splitn(9, ' ').collect();
                let from = it.next().map(str::to_owned);
                if let [xy, _, _, _, _, _, _, _, path] = f[..] {
                    let (x, y) = (xy.as_bytes()[0], xy.as_bytes()[1]);
                    push(path, from, x, y, Kind::Renamed);
                }
            }
            "u" => {
                if let Some(path) = rest.splitn(10, ' ').nth(9) {
                    push(path, None, b'.', b'U', Kind::Conflict);
                }
            }
            "?" if !rest.ends_with('/') || dirs(rest) => push(rest, None, b'.', b'?', Kind::Untracked),
            _ => {}
        }
    }
    st.gone = st.upstream.is_some() && !has_ab && !st.empty;
    st.files.sort_by_key(|a| a.path.to_lowercase());
    st
}

fn kind_of(x: u8, y: u8) -> Kind {
    if x == b'D' || y == b'D' {
        Kind::Deleted
    } else if x == b'A' {
        Kind::Added
    } else if x == b'R' || x == b'C' {
        Kind::Renamed
    } else {
        Kind::Modified
    }
}

fn apply_numstat(st: &mut Status, raw: &[u8]) {
    let text = String::from_utf8_lossy(raw);
    let mut map: HashMap<&str, (u32, u32, bool)> = HashMap::new();
    for l in text.split('\0') {
        let mut p = l.splitn(3, '\t');
        if let (Some(a), Some(d), Some(path)) = (p.next(), p.next(), p.next()) {
            map.insert(path, (a.parse().unwrap_or(0), d.parse().unwrap_or(0), a == "-"));
        }
    }
    for f in &mut st.files {
        if let Some(&(a, d, b)) = map.get(f.path.as_str()) {
            (f.add, f.del, f.binary) = (a, d, b);
        }
    }
}

fn count_new_files(top: &Path, st: &mut Status) {
    for f in st.files.iter_mut().filter(|f| f.kind == Kind::Untracked).take(300) {
        let p = top.join(&f.path);
        if std::fs::metadata(&p).is_ok_and(|m| m.len() < 2 << 20)
            && let Ok(b) = std::fs::read(&p)
        {
            f.binary = b.iter().take(8000).any(|c| *c == 0);
            if !f.binary {
                f.add = b.iter().filter(|c| **c == b'\n').count() as u32 + u32::from(b.last().is_some_and(|c| *c != b'\n'));
            }
        }
    }
}

// ---- diferenças ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Same,
    Add,
    Del,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub side: Side,
    pub old: u32,
    pub new: u32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old: u32,
    pub new: u32,
    pub title: String,
    pub lines: Vec<Line>,
    /// Sem quebra de linha no fim: (lado antigo, lado novo).
    pub no_eol: (bool, bool),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub from: Option<String>,
    pub mark: char,
    pub binary: bool,
    pub add: u32,
    pub del: u32,
    pub hunks: Vec<Hunk>,
    /// Grande demais para mostrar inteiro.
    pub cut: bool,
}

const MAX_LINES_PER_FILE: usize = 6000;

pub fn parse_diff(raw: &[u8]) -> Vec<FileDiff> {
    let text = String::from_utf8_lossy(raw);
    let mut out: Vec<FileDiff> = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let (mut left_old, mut left_new) = (0u32, 0u32);
    let mut count = 0usize;
    for l in text.split('\n') {
        if (left_old > 0 || left_new > 0)
            && let Some(f) = out.last_mut()
        {
            // Dentro de um trecho: a contagem do cabeçalho manda, mesmo que a linha pareça outra coisa.
            let (side, body) = match l.as_bytes().first() {
                Some(b'+') => (Side::Add, &l[1..]),
                Some(b'-') => (Side::Del, &l[1..]),
                Some(b' ') => (Side::Same, &l[1..]),
                Some(b'\\') => {
                    mark_no_eol(f);
                    continue;
                }
                _ => (Side::Same, l),
            };
            let line = Line {
                side,
                old: if side == Side::Add { 0 } else { old },
                new: if side == Side::Del { 0 } else { new },
                text: body.strip_suffix('\r').unwrap_or(body).to_owned(),
            };
            if side != Side::Add {
                old += 1;
                left_old = left_old.saturating_sub(1);
            }
            if side != Side::Del {
                new += 1;
                left_new = left_new.saturating_sub(1);
            }
            match side {
                Side::Add => f.add += 1,
                Side::Del => f.del += 1,
                Side::Same => {}
            }
            count += 1;
            if count > MAX_LINES_PER_FILE {
                f.cut = true;
            } else if let Some(h) = f.hunks.last_mut() {
                h.lines.push(line);
            }
            continue;
        }
        if let Some(rest) = l.strip_prefix("diff --git ") {
            // O caminho certo vem nas linhas seguintes; este serve para arquivo binário ou vazio.
            let path = split_git_paths(rest);
            out.push(FileDiff { path, mark: 'M', ..Default::default() });
            count = 0;
            continue;
        }
        let Some(f) = out.last_mut() else { continue };
        if let Some(h) = l.strip_prefix("@@ -") {
            let (nums, title) = h.split_once(" @@").unwrap_or((h, ""));
            let (a, b) = nums.split_once(" +").unwrap_or((nums, ""));
            let pair = |s: &str| {
                let (n, c) = s.split_once(',').unwrap_or((s, "1"));
                (n.parse::<u32>().unwrap_or(0), c.parse::<u32>().unwrap_or(0))
            };
            ((old, left_old), (new, left_new)) = (pair(a), pair(b));
            f.hunks.push(Hunk { old, new, title: title.trim().to_owned(), lines: Vec::new(), no_eol: (false, false) });
        } else if let Some(p) = l.strip_prefix("+++ ") {
            if let Some(p) = clean_path(p) {
                f.path = p;
            }
        } else if let Some(p) = l.strip_prefix("--- ") {
            if let Some(p) = clean_path(p) {
                f.path = p;
            }
        } else if l.starts_with("new file mode") {
            f.mark = 'A';
        } else if l.starts_with("deleted file mode") {
            f.mark = 'D';
        } else if let Some(p) = l.strip_prefix("rename from ") {
            f.from = Some(p.to_owned());
            f.mark = 'R';
        } else if let Some(p) = l.strip_prefix("rename to ") {
            f.path = p.to_owned();
        } else if l.starts_with("Binary files") || l.starts_with("GIT binary patch") {
            f.binary = true;
        } else if l.starts_with('\\') {
            mark_no_eol(f);
        }
    }
    out
}

fn mark_no_eol(f: &mut FileDiff) {
    if let Some(h) = f.hunks.last_mut()
        && let Some(l) = h.lines.last()
    {
        match l.side {
            Side::Del => h.no_eol.0 = true,
            Side::Add => h.no_eol.1 = true,
            Side::Same => h.no_eol = (true, true),
        }
    }
}

fn clean_path(p: &str) -> Option<String> {
    let p = p.trim_end_matches(['\t', '\r']);
    if p == "/dev/null" {
        return None;
    }
    let p = p.strip_prefix('"').and_then(|p| p.strip_suffix('"')).unwrap_or(p);
    Some(p.split_once('/').map_or(p, |x| x.1).to_owned())
}

/// "a/x y b/x y" -> "x y"
fn split_git_paths(s: &str) -> String {
    let n = s.len();
    if n >= 5 && n % 2 == 1 && s.is_char_boundary(n / 2) {
        let (a, b) = (&s[..n / 2], &s[n / 2 + 1..]);
        if a.get(2..) == b.get(2..) {
            return b.get(2..).unwrap_or(b).to_owned();
        }
    }
    s.rsplit_once(" b/").map_or(s, |x| x.1).to_owned()
}

const DIFF: [&str; 7] = ["diff", "--no-color", "--no-ext-diff", "--no-textconv", LEAVE_SUBS, "-M", "-U3"];

fn new_file_diff(top: &Path, path: &str) -> FileDiff {
    let mut f = FileDiff { path: path.to_owned(), mark: 'A', ..Default::default() };
    let full = top.join(path);
    if std::fs::metadata(&full).map_or(0, |m| m.len()) > 4 << 20 {
        f.cut = true;
        return f;
    }
    let bytes = std::fs::read(&full).unwrap_or_default();
    if bytes.iter().take(8000).any(|b| *b == 0) {
        f.binary = true;
        return f;
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<Line> =
        text.lines().take(MAX_LINES_PER_FILE).enumerate().map(|(i, l)| Line { side: Side::Add, old: 0, new: i as u32 + 1, text: l.to_owned() }).collect();
    f.cut = lines.len() == MAX_LINES_PER_FILE;
    f.add = lines.len() as u32;
    if !lines.is_empty() {
        let no_eol = (false, !text.ends_with('\n'));
        f.hunks.push(Hunk { old: 0, new: 1, title: String::new(), lines, no_eol });
    }
    f
}

/// Tudo o que mudou desde o último commit; `only` limita a um arquivo.
pub fn diff_work(p: &Place, st: &Status, only: Option<&str>) -> Res<Vec<FileDiff>> {
    let mut args = DIFF.to_vec();
    args.push(if st.empty { "--cached" } else { "HEAD" });
    args.push("--");
    let from = only.and_then(|o| st.files.iter().find(|f| f.path == o)).and_then(|f| f.from.clone());
    if let Some(o) = only {
        args.push(o);
        if let Some(f) = &from {
            args.push(f);
        }
    }
    let mut out = parse_diff(&read_work(p, st, &args)?);
    for f in st.files.iter().filter(|f| f.kind == Kind::Untracked) {
        if only.is_none_or(|o| o == f.path) {
            out.push(new_file_diff(&p.top, &f.path));
        }
    }
    out.sort_by_key(|a| a.path.to_lowercase());
    Ok(out)
}

/// O que já está separado para o próximo commit, em um arquivo.
#[cfg(test)]
pub fn diff_staged(p: &Place, only: &str) -> Res<Vec<FileDiff>> {
    let mut args = DIFF.to_vec();
    args.extend(["--cached", "--", only]);
    Ok(parse_diff(&read(&p.top, &args)?))
}

/// Tudo o que já está separado para o próximo commit.
pub fn diff_cached(p: &Place, st: &Status) -> Res<Vec<FileDiff>> {
    let mut args = DIFF.to_vec();
    args.push("--cached");
    Ok(parse_diff(&read_work(p, st, &args)?))
}

/// O arquivo como estava no último commit.
pub fn head_text(p: &Place, path: &str) -> Option<String> {
    let b = read(&p.top, &["show", &format!("HEAD:{path}")]).ok()?;
    (!b.contains(&0)).then(|| String::from_utf8_lossy(&b).into_owned())
}

/// Um trecho só, no formato que o git aplica.
pub fn hunk_patch(f: &FileDiff, h: &Hunk) -> String {
    let (mut o, mut n) = (0, 0);
    let mut body = String::new();
    let last_old = h.lines.iter().rposition(|l| l.side != Side::Add);
    let last_new = h.lines.iter().rposition(|l| l.side != Side::Del);
    for (i, l) in h.lines.iter().enumerate() {
        body.push(match l.side {
            Side::Same => {
                o += 1;
                n += 1;
                ' '
            }
            Side::Add => {
                n += 1;
                '+'
            }
            Side::Del => {
                o += 1;
                '-'
            }
        });
        body.push_str(&l.text);
        body.push('\n');
        if h.no_eol.0 && Some(i) == last_old && l.side != Side::Add || h.no_eol.1 && Some(i) == last_new && l.side == Side::Add {
            body.push_str("\\ No newline at end of file\n");
        }
    }
    let from = f.from.as_deref().unwrap_or(&f.path);
    format!("--- a/{from}\n+++ b/{}\n@@ -{},{o} +{},{n} @@\n{body}", f.path, h.old, h.new)
}

pub fn apply_hunk(p: &Place, patch: &str, index: bool, reverse: bool) -> Res<()> {
    let mut args = vec!["apply", "--recount", "--ignore-whitespace", "--whitespace=nowarn"];
    if index {
        args.push("--cached");
    }
    if reverse {
        args.push("--reverse");
    }
    args.push("-");
    write(&p.top, &args, Some(patch.as_bytes())).map(|_| ())
}

// ---- separar, guardar, desfazer ----

pub fn stage(p: &Place, paths: &[String]) -> Res<()> {
    batch(p, &["add", "-A"], paths)
}

/// Separa tudo, menos os repositórios que estiverem aqui dentro (cópias de trabalho, clones). A lista de mudanças não os
/// mostra, e no commit eles virariam uma pasta que ninguém mais conseguiria abrir.
pub fn stage_everything(p: &Place) -> Res<()> {
    let raw = read(&p.top, &["status", "--porcelain=v2", "--untracked-files=all", "--no-renames", LEAVE_SUBS, "-z"])?;
    let mut what = b".".to_vec();
    for l in raw.split(|b| *b == 0) {
        if let Some(d) = l.strip_prefix(b"? ").filter(|d| d.ends_with(b"/")) {
            what.extend_from_slice(b"\0:(exclude,literal)");
            what.extend_from_slice(d);
        }
    }
    write(&p.top, &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(&what)).map(|_| ())
}

/// Como chamar os dois lados de um conflito: o que o git põe em cima ("ours") e o que põe embaixo ("theirs").
pub fn sides(m: Option<Midway>) -> [&'static str; 2] {
    match m {
        // Num rebase o git chama de "ours" o lado do GitHub.
        Some(Midway::Rebase) => ["o que veio", "o meu"],
        Some(_) => ["o meu", "o que veio"],
        // Sem junção em andamento, o conflito veio de devolver mudanças guardadas.
        None => ["o da pasta", "o guardado"],
    }
}

/// Resolve um conflito ficando com um dos lados inteiros.
pub fn take_side(p: &Place, path: &str, ours: bool) -> Res<()> {
    let side = if ours { "--ours" } else { "--theirs" };
    let one = [path.to_owned()];
    if write(&p.top, &["--literal-pathspecs", "checkout", side, "--", path], None).is_err() {
        // Desse lado o arquivo foi apagado.
        return batch(p, &["rm", "-q", "-f"], &one);
    }
    stage(p, &one)
}

/// Põe o caminho no .gitignore, para o git parar de mostrar.
pub fn ignore(p: &Place, path: &str) -> Res<()> {
    let f = p.top.join(".gitignore");
    let bad = |e: std::io::Error| Fail::new("Não consegui gravar o .gitignore").detail(e.to_string());
    // Só começa do zero se o arquivo não existe mesmo. O que não der para ler não pode ser trocado por uma linha só.
    let mut b = match std::fs::read(&f) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(bad(e)),
    };
    if b.contains(&0) || b.starts_with(&[0xff, 0xfe]) || b.starts_with(&[0xfe, 0xff]) {
        return Err(Fail::new("O .gitignore deste projeto está num formato que nem o git lê").detail("Abra o arquivo, salve como UTF-8 e tente de novo."));
    }
    let line = format!("/{path}");
    if String::from_utf8_lossy(&b).lines().any(|l| l.trim() == line) {
        return Ok(());
    }
    if b.last().is_some_and(|c| *c != b'\n') {
        b.push(b'\n');
    }
    b.extend_from_slice(line.as_bytes());
    b.push(b'\n');
    sys::write_atomic(&f, &b).map_err(bad)
}

pub fn unstage(p: &Place, paths: &[String], empty_repo: bool) -> Res<()> {
    if empty_repo {
        return batch(p, &["rm", "--cached", "-r", "-q", "--ignore-unmatch"], paths);
    }
    batch(p, &["reset", "-q", "HEAD"], paths)
}

/// Passa os caminhos pela entrada, para não estourar o limite da linha de comando.
fn batch(p: &Place, args: &[&str], paths: &[String]) -> Res<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut a: Vec<&str> = vec!["--literal-pathspecs"];
    a.extend(args);
    a.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    write(&p.top, &a, Some(paths.join("\0").as_bytes())).map(|_| ())
}

/// Desfaz mudanças. A versão atual vai antes para a Lixeira, então dá para voltar atrás.
pub fn discard(p: &Place, st: &Status, paths: &[String]) -> Res<()> {
    let picked: Vec<&Change> = st.files.iter().filter(|f| paths.contains(&f.path)).collect();
    if picked.iter().any(|f| guard::strays(f.path.as_bytes())) {
        return Err(Fail::new("Um desses nomes leva para fora do projeto, então não mexi em nada"));
    }
    let keep = std::env::temp_dir().join(format!("turbo-descartados-{}", now()));
    let mut bin: Vec<PathBuf> = Vec::new();
    let mut gone: Vec<PathBuf> = Vec::new();
    let mut tracked: Vec<String> = Vec::new();
    // Em pen drive e pasta da rede não há Lixeira: vai uma cópia para a do computador.
    let has_bin = sys::has_bin(&p.top);
    for f in &picked {
        let full = p.top.join(&f.path);
        if f.kind == Kind::Untracked && has_bin {
            bin.push(full);
            continue;
        }
        if full.is_file() {
            let to = keep.join(&f.path);
            if let Some(d) = to.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            std::fs::copy(&full, &to)
                .map_err(|e| Fail::new(format!("Não consegui guardar uma cópia de {} antes de desfazer; nada foi mexido", f.path)).detail(e.to_string()))?;
        }
        if f.kind == Kind::Untracked {
            gone.push(full);
            continue;
        }
        tracked.push(f.path.clone());
        tracked.extend(f.from.clone());
    }
    if keep.exists() {
        bin.push(keep);
    }
    if !tracked.is_empty() {
        if st.empty {
            unstage(p, &tracked, true)?;
        } else {
            // O que nasceu depois do último commit não tem versão antiga: sai do índice e fica no disco até a Lixeira.
            let born: Vec<String> = picked.iter().filter(|f| f.kind == Kind::Added).map(|f| f.path.clone()).collect();
            unstage(p, &tracked, false)?;
            let back: Vec<String> =
                tracked.iter().filter(|t| !born.contains(t) && !picked.iter().any(|f| f.kind == Kind::Renamed && f.path == **t)).cloned().collect();
            batch(p, &["checkout", "-q", "HEAD"], &back)?;
            for f in picked.iter().filter(|f| matches!(f.kind, Kind::Added | Kind::Renamed)) {
                let _ = std::fs::remove_file(p.top.join(&f.path));
            }
        }
    }
    if !bin.is_empty() {
        sys::recycle(&bin).map_err(|e| Fail::new("Não consegui mandar para a Lixeira").detail(e.message()))?;
    }
    for f in gone {
        std::fs::remove_file(&f).map_err(|e| Fail::new(format!("Não consegui apagar {}", f.display())).detail(e.to_string()))?;
    }
    Ok(())
}

pub fn commit(p: &Place, msg: &str, all: bool, amend: bool) -> Res<()> {
    if all {
        stage_everything(p)?;
    }
    let mut a = vec!["commit", "-q", "--cleanup=strip"];
    if amend {
        a.push("--amend");
    }
    if amend && msg.trim().is_empty() {
        a.push("--no-edit");
        return write(&p.top, &a, None).map(|_| ());
    }
    a.extend(["-F", "-"]);
    let go = || write(&p.top, &a, Some(msg.as_bytes())).map(|_| ());
    if holds_autostash(p) { with_autostash(p, "Commit feito", go) } else { go() }
}

/// O git separou mudanças sozinho no começo desta junção?
fn holds_autostash(p: &Place) -> bool {
    ["MERGE_AUTOSTASH", "rebase-merge/autostash", "rebase-apply/autostash"].iter().any(|f| p.dir.join(f).exists())
}

/// O git separa as mudanças da pasta antes de puxar e devolve no fim. Quando elas batem com o que chegou, ele as deixa
/// em Guardados e termina como se tudo tivesse dado certo. A frase dele muda de versão para versão; o guardado novo, não.
fn with_autostash<T>(p: &Place, done: &str, work: impl FnOnce() -> Res<T>) -> Res<T> {
    let last = || read_text(&p.top, &["rev-parse", "-q", "--verify", "refs/stash"]).ok();
    let before = last();
    let out = work()?;
    let after = last();
    if after.is_some() && after != before {
        return Err(Fail {
            title: format!("{done}, mas as suas mudanças bateram com as que chegaram"),
            detail: "Os arquivos em conflito estão no alto da lista. O que você tinha mudado também ficou inteiro em Guardados.".into(),
            raw: String::new(),
            fix: Fix::Clash,
        });
    }
    Ok(out)
}

/// Desfaz o último commit, mantendo as mudanças separadas.
pub fn uncommit(p: &Place) -> Res<String> {
    let msg = last_message(p)?;
    write(&p.top, &["reset", "-q", "--soft", "HEAD~1"], None)?;
    Ok(msg)
}

pub fn last_message(p: &Place) -> Res<String> {
    read_text(&p.top, &["log", "-1", "--format=%B"]).map(|s| s.trim_end().to_owned())
}

pub fn finish_midway(p: &Place, m: Midway, abort: bool) -> Res<()> {
    let cmd = match m {
        Midway::Merge => "merge",
        Midway::Rebase => "rebase",
        Midway::Pick => "cherry-pick",
        Midway::Revert => "revert",
    };
    let go = || write(&p.top, &[cmd, if abort { "--abort" } else { "--continue" }], None).map(|_| ());
    if holds_autostash(p) { with_autostash(p, if abort { "Cancelado" } else { "Concluído" }, go) } else { go() }
}

pub fn set_identity(name: &str, email: &str) -> Res<()> {
    write_global(&["user.name", name])?;
    write_global(&["user.email", email])
}

// ---- histórico ----

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub when: i64,
    pub refs: Vec<String>,
    pub subject: String,
}

impl Commit {
    pub fn short(&self) -> &str {
        self.id.get(..7).unwrap_or(&self.id)
    }
}

/// Código de commit: só números e letras de "a" a "f". Qualquer outra coisa o git poderia ler como uma opção.
fn is_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn check_id(s: &str) -> Res<()> {
    if is_id(s) { Ok(()) } else { Err(Fail::new("Commit não encontrado")) }
}

/// Os campos vêm separados pelo caractere zero, o único que o texto de um commit não consegue ter. Com qualquer outro,
/// um título bem montado passaria por uma linha inteira do histórico.
const LOG: &str = "--format=%H%x00%P%x00%an%x00%at%x00%D%x00%s%x00";

pub fn log(p: &Place, range: &str, skip: usize, n: usize) -> Res<Vec<Commit>> {
    let (s, c) = (format!("--skip={skip}"), format!("-n{n}"));
    let t = read_text(&p.top, &["log", "--topo-order", LOG, &s, &c, range, "--"])?;
    Ok(parse_log(&t))
}

fn parse_log(t: &str) -> Vec<Commit> {
    let all: Vec<&str> = t.split('\0').collect();
    all.as_chunks::<6>()
        .0
        .iter()
        .filter_map(|&[id, parents, author, when, refs, subject]| {
            let id = id.trim_start_matches('\n');
            is_id(id).then(|| Commit {
                id: id.to_owned(),
                parents: parents.split_whitespace().filter(|p| is_id(p)).map(str::to_owned).collect(),
                author: author.to_owned(),
                when: when.parse().unwrap_or(0),
                refs: refs.split(", ").filter(|s| !s.is_empty()).map(str::to_owned).collect(),
                subject: subject.to_owned(),
            })
        })
        .collect()
}

/// Hora e título do último commit de uma pasta.
pub fn last(folder: &Path) -> Option<(i64, String)> {
    let t = read_text(folder, &["log", "-1", "--format=%at%x00%s"]).ok()?;
    let (when, s) = t.trim_end().split_once('\0')?;
    Some((when.parse().ok()?, s.to_owned()))
}

/// Desfaz um commit antigo com um commit novo.
pub fn revert(p: &Place, id: &str) -> Res<()> {
    check_id(id)?;
    write(&p.top, &["revert", "--no-edit", id], None).map(|_| ())
}

pub struct CommitFull {
    pub commit: Commit,
    pub body: String,
    pub files: Vec<FileDiff>,
}

pub fn show(p: &Place, id: &str) -> Res<CommitFull> {
    check_id(id)?;
    let head = read_text(&p.top, &["log", "-1", &format!("{LOG}%b"), id])?;
    let commit = parse_log(&head).into_iter().next().ok_or_else(|| Fail::new("Commit não encontrado"))?;
    let body = head.splitn(7, '\0').nth(6).unwrap_or("").trim().to_owned();
    let d = read_commit(&p.top, id, &["show", "--format=", "--no-color", "--no-ext-diff", "--no-textconv", "-M", "-U3", "-m", "--first-parent", id])?;
    Ok(CommitFull { commit, body, files: parse_diff(&d) })
}

/// O que tem dentro de um guardado, com os arquivos novos.
pub fn show_stash(p: &Place, id: &str) -> Res<CommitFull> {
    let mut c = show(p, id)?;
    let d = read_commit(&p.top, id, &["stash", "show", "-p", "--include-untracked", "--no-color", "--no-ext-diff", "--no-textconv", "-M", "-U3", id])?;
    c.files = parse_diff(&d);
    Ok(c)
}

/// Um pedaço de linha do desenho do histórico: de qual coluna sai e em qual chega.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rail {
    pub from: u8,
    pub to: u8,
    pub color: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub col: u8,
    pub color: u8,
    /// Linhas que entram pela parte de cima e saem pela de baixo desta linha da lista.
    pub up: Vec<Rail>,
    pub down: Vec<Rail>,
}

/// Distribui os commits em colunas, como os trilhos de um pátio de trem.
pub fn lay_out(commits: &[Commit]) -> Vec<Row> {
    const MAX: usize = 7;
    let mut lanes: Vec<Option<(String, u8)>> = Vec::new();
    let mut next_color = 0u8;
    let mut out = Vec::with_capacity(commits.len());
    for c in commits {
        let col = lanes.iter().position(|l| l.as_ref().is_some_and(|l| l.0 == c.id)).unwrap_or_else(|| {
            let color = next_color;
            next_color = (next_color + 1) % 8;
            let free = lanes.iter().position(Option::is_none).unwrap_or_else(|| {
                lanes.push(None);
                lanes.len() - 1
            });
            lanes[free] = Some((String::new(), color));
            free
        });
        let color = lanes[col].as_ref().map_or(0, |l| l.1);
        let clip = |i: usize| i.min(MAX - 1) as u8;
        let mut row = Row { col: clip(col), color, ..Default::default() };
        for (i, l) in lanes.iter().enumerate() {
            if let Some((id, lc)) = l {
                if *id == c.id {
                    row.up.push(Rail { from: clip(i), to: clip(col), color: *lc });
                } else if !id.is_empty() {
                    row.up.push(Rail { from: clip(i), to: clip(i), color: *lc });
                    row.down.push(Rail { from: clip(i), to: clip(i), color: *lc });
                }
            }
        }
        for l in &mut lanes {
            if l.as_ref().is_some_and(|l| l.0 == c.id) {
                *l = None;
            }
        }
        lanes[col] = None;
        for (n, p) in c.parents.iter().enumerate() {
            // O primeiro pai segue sempre no mesmo trilho; os outros se ligam ao trilho que já espera por eles.
            if n > 0
                && let Some(i) = lanes.iter().position(|l| l.as_ref().is_some_and(|l| l.0 == *p))
            {
                let lc = lanes[i].as_ref().map_or(0, |l| l.1);
                row.down.push(Rail { from: clip(col), to: clip(i), color: lc });
                continue;
            }
            let (i, lc) = if n == 0 {
                (col, color)
            } else {
                let lc = next_color;
                next_color = (next_color + 1) % 8;
                let i = lanes.iter().position(Option::is_none).unwrap_or_else(|| {
                    lanes.push(None);
                    lanes.len() - 1
                });
                (i, lc)
            };
            lanes[i] = Some((p.clone(), lc));
            row.down.push(Rail { from: clip(col), to: clip(i), color: lc });
        }
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        out.push(row);
    }
    out
}

// ---- ramos, cópias de trabalho, guardados ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
    pub current: bool,
    pub author: String,
    pub when: i64,
    pub subject: String,
    /// Aberto em outra pasta.
    pub at: Option<PathBuf>,
}

pub fn branches(p: &Place) -> Res<Vec<Branch>> {
    let t = read_text(
        &p.top,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%00%(HEAD)%00%(authorname)%00%(committerdate:unix)%00%(worktreepath)%00%(symref)%00%(contents:subject)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let mut out: Vec<Branch> = Vec::new();
    for l in t.lines() {
        let f: Vec<&str> = l.splitn(7, '\0').collect();
        let [name, head, author, when, at, symref, subject] = f[..] else { continue };
        if !symref.is_empty() {
            continue;
        }
        let (name, remote) = match name.strip_prefix("refs/heads/") {
            Some(n) => (n, false),
            None => (name.strip_prefix("refs/remotes/").unwrap_or(name), true),
        };
        // O git não deixa criar um ramo que comece com traço. Se veio um, é para ser confundido com uma opção.
        if name.starts_with('-') {
            continue;
        }
        let current = head == "*";
        out.push(Branch {
            name: name.to_owned(),
            remote,
            current,
            author: author.to_owned(),
            when: when.parse().unwrap_or(0),
            subject: subject.to_owned(),
            at: (!current && !at.is_empty()).then(|| PathBuf::from(at.replace('/', "\\"))),
        });
    }
    // O atual primeiro; depois os do computador e os do GitHub que ainda não têm par aqui.
    let local: std::collections::HashSet<String> = out.iter().filter(|b| !b.remote).map(|b| b.name.clone()).collect();
    out.retain(|b| !b.remote || b.name.split_once('/').is_none_or(|(_, n)| !local.contains(n)));
    out.sort_by_key(|b| (!b.current, b.remote));
    Ok(out)
}

pub fn switch(p: &Place, b: &Branch) -> Res<()> {
    if b.remote {
        return write(&p.top, &["switch", "-q", "--track", &b.name], None).map(|_| ());
    }
    write(&p.top, &["switch", "-q", &b.name], None).map(|_| ())
}

pub fn create_branch_at(p: &Place, name: &str, id: &str) -> Res<()> {
    check_id(id)?;
    write(&p.top, &["switch", "-q", "-c", name, id], None).map(|_| ())
}
pub fn create_branch(p: &Place, name: &str) -> Res<()> {
    write(&p.top, &["switch", "-q", "-c", name], None).map(|_| ())
}

/// O git se recusa se o ramo tiver trabalho que ninguém mais tem, e aqui não se força.
pub fn delete_branch(p: &Place, name: &str) -> Res<()> {
    write(&p.top, &["branch", "-d", name], None).map(|_| ())
}

pub fn rename_branch(p: &Place, name: &str) -> Res<()> {
    write(&p.top, &["branch", "-m", name], None).map(|_| ())
}

/// Junta outro ramo no atual. `false`: já estava tudo aqui.
pub fn merge(p: &Place, name: &str) -> Res<bool> {
    write(&p.top, &["merge", "--no-edit", name], None).map(|s| !s.contains("Already up to date"))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub main: bool,
    pub locked: bool,
    /// A pasta sumiu do disco.
    pub missing: bool,
}

pub fn worktrees(p: &Place) -> Res<Vec<Worktree>> {
    let t = read_text(&p.top, &["worktree", "list", "--porcelain", "-z"])?;
    Ok(parse_worktrees(&t))
}

fn parse_worktrees(t: &str) -> Vec<Worktree> {
    let mut out: Vec<Worktree> = Vec::new();
    for l in t.split('\0') {
        if let Some(path) = l.strip_prefix("worktree ") {
            let path = PathBuf::from(path.replace('/', "\\"));
            out.push(Worktree { missing: false, main: out.is_empty(), path, ..Default::default() });
        } else if let Some(w) = out.last_mut() {
            if let Some(b) = l.strip_prefix("branch refs/heads/") {
                w.branch = Some(b.to_owned());
            } else if l.starts_with("locked") {
                w.locked = true;
            } else if l.starts_with("prunable") {
                w.missing = true;
            }
        }
    }
    out
}

pub fn add_worktree(p: &Place, dir: &Path, branch: &str, new: bool) -> Res<()> {
    let d = dir.to_string_lossy();
    let mut a = vec!["worktree", "add", "-q"];
    if new {
        a.extend(["-b", branch, &d]);
    } else {
        a.extend([&*d, branch]);
    }
    write(&p.top, &a, None).map(|_| ())
}

/// Tira a cópia de trabalho. O git se recusa se houver algo sem guardar, e aqui não se força.
pub fn remove_worktree(p: &Place, dir: &Path) -> Res<()> {
    write(&p.common, &["worktree", "remove", &dir.to_string_lossy()], None).map(|_| ())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    /// Código do commit. O número na lista muda quando entra outro; este não.
    pub id: String,
    pub when: i64,
    /// Ramo em que foi guardado.
    pub branch: String,
    /// Nome que a pessoa deu; vazio se não deu nenhum.
    pub text: String,
}

pub fn stashes(p: &Place) -> Res<Vec<Stash>> {
    let t = read_text(&p.top, &["stash", "list", "--format=%H%x00%ct%x00%gs"])?;
    Ok(t.lines().filter_map(read_stash).collect())
}

fn read_stash(l: &str) -> Option<Stash> {
    let mut f = l.splitn(3, '\0');
    let (id, when, s) = (f.next().filter(|i| is_id(i))?, f.next()?.parse().ok()?, f.next()?);
    // "On main: nome dado" ou "WIP on main: 1a2b3c4 título do commit".
    let (branch, text) = if let Some(r) = s.strip_prefix("On ") {
        r.split_once(": ").unwrap_or((r, ""))
    } else if let Some(r) = s.strip_prefix("WIP on ") {
        (r.split_once(": ").map_or(r, |x| x.0), "")
    } else {
        ("", s)
    };
    Some(Stash { id: id.to_owned(), when, branch: branch.to_owned(), text: text.to_owned() })
}

fn stash_place(p: &Place, id: &str) -> Res<String> {
    let i = stashes(p)?.iter().position(|s| s.id == id).ok_or_else(|| Fail::new("Essas mudanças guardadas não existem mais"))?;
    Ok(format!("stash@{{{i}}}"))
}

/// Guarda tudo, inclusive os arquivos novos. Devolve o código do que foi guardado.
pub fn stash_push(p: &Place, msg: &str) -> Res<String> {
    let top = || read_text(&p.top, &["rev-parse", "-q", "--verify", "refs/stash"]).map(|s| s.trim().to_owned()).unwrap_or_default();
    let was = top();
    let mut a = vec!["stash", "push", "-q", "--include-untracked"];
    if !msg.trim().is_empty() {
        a.extend(["-m", msg]);
    }
    let (mut c, home) = writer(&p.top)?;
    share(&mut c, home.as_ref());
    run(c, &a, None)?;
    let now = top();
    if now == was { Err(Fail::new("Não há mudanças para guardar")) } else { Ok(now) }
}
pub fn stash_pop(p: &Place, id: &str) -> Res<()> {
    let n = stash_place(p, id)?;
    write(&p.top, &["stash", "pop", "-q", &n], None).map(|_| ())
}
pub fn stash_drop(p: &Place, id: &str) -> Res<()> {
    let n = stash_place(p, id)?;
    write(&p.top, &["stash", "drop", "-q", &n], None).map(|_| ())
}

pub fn init(folder: &Path) -> Res<()> {
    write(folder, &["init", "-q", "-b", "main"], None).map(|_| ())
}

/// Lista de arquivos do projeto, sem os ignorados. Para o "ir para arquivo".
pub fn files(top: &Path) -> Res<Vec<String>> {
    let b = read(top, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"])?;
    let t = String::from_utf8_lossy(&b);
    let mut v: Vec<String> = t.split('\0').filter(|s| !s.is_empty() && !s.ends_with('/')).map(str::to_owned).collect();
    v.dedup();
    Ok(v)
}

/// Quais destes caminhos o projeto manda ignorar.
pub fn ignored(top: &Path, paths: &[String]) -> Vec<String> {
    if paths.is_empty() {
        return Vec::new();
    }
    let Ok(mut c) = reader(top) else { return Vec::new() };
    c.args(["check-ignore", "-z", "--stdin"]).stdin(Stdio::piped());
    let Ok(mut p) = c.spawn() else { return Vec::new() };
    let data = paths.join("\0") + "\0";
    let feed = p.stdin.take().map(|mut i| {
        std::thread::spawn(move || {
            let _ = i.write_all(data.as_bytes());
        })
    });
    let Ok(o) = p.wait_with_output() else { return Vec::new() };
    if let Some(f) = feed {
        let _ = f.join();
    }
    String::from_utf8_lossy(&o.stdout).split('\0').filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

// ---- internet ----

/// Andamento de uma operação demorada, compartilhado com a tela.
#[derive(Default)]
pub struct Progress {
    pub pid: AtomicU32,
    /// Porcentagem mais um; zero é "ainda não sei".
    pub pct: AtomicU32,
    pub phase: Mutex<String>,
    pub stop: std::sync::atomic::AtomicBool,
}

impl Progress {
    /// Interrompe de verdade, com os processos que o git abriu.
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
        let pid = self.pid.load(Ordering::Acquire);
        if pid != 0 {
            let _ = sys::command(sys::system("taskkill.exe")).args(["/T", "/F", "/PID", &pid.to_string()]).output();
        }
    }
}

/// Roda algo que fala com a internet. `quiet`: em segundo plano, sem abrir janela de login.
pub fn net(root: &Path, args: &[&str], pr: &Arc<Progress>, quiet: bool) -> Res<String> {
    let (mut c, home) = writer(root)?;
    if quiet {
        c.env("GCM_INTERACTIVE", "never").env("GIT_ASKPASS", "echo");
        // Quem usa uma chave só para este projeto continua usando.
        if !home.is_some_and(|h| h.settings().iter().any(|(k, _)| k == "core.sshcommand")) {
            c.env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes");
        }
    }
    c.args(args);
    talk(c, pr)
}

fn talk(mut c: Command, pr: &Arc<Progress>) -> Res<String> {
    let mut child = c.spawn().map_err(|e| no_run(&e))?;
    pr.pid.store(child.id(), Ordering::Release);
    let mut err = child.stderr.take();
    let mut out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(o) = &mut out {
            let _ = o.read_to_end(&mut s);
        }
        s
    });
    let mut all = String::new();
    if let Some(e) = &mut err {
        let mut line = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = e.read(&mut buf) {
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' || b == b'\r' {
                    let l = String::from_utf8_lossy(&line).into_owned();
                    if !note_progress(&l, pr) && !l.trim().is_empty() {
                        all.push_str(l.trim_end());
                        all.push('\n');
                    }
                    line.clear();
                } else {
                    line.push(b);
                }
            }
            crate::win::wake();
        }
        if !line.is_empty() {
            all.push_str(&String::from_utf8_lossy(&line));
        }
    }
    let st = child.wait().map_err(|e| no_run(&e))?;
    pr.pid.store(0, Ordering::Release);
    let stdout = String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned();
    if pr.stop.load(Ordering::Acquire) {
        return Err(Fail::new("Cancelado"));
    }
    if st.success() {
        Ok(format!("{stdout}\n{all}"))
    } else {
        // Conflito de junção é contado na saída normal.
        Err(explain(format!("{}\n{}", all.trim(), stdout.trim()).trim()))
    }
}

fn note_progress(l: &str, pr: &Progress) -> bool {
    let l = l.trim_start_matches("remote: ");
    let Some((name, rest)) = l.split_once(':') else { return false };
    let Some(pct) = rest.trim_start().split('%').next().and_then(|n| n.trim().parse::<u32>().ok()) else { return false };
    if !rest.contains('%') {
        return false;
    }
    let phase = match name.trim() {
        "Counting objects" | "Enumerating objects" => "Contando",
        "Compressing objects" => "Preparando",
        "Receiving objects" => "Baixando",
        "Resolving deltas" => "Montando",
        "Writing objects" => "Enviando",
        "Updating files" => "Atualizando arquivos",
        _ => return true,
    };
    if let Ok(mut p) = pr.phase.lock() {
        phase.clone_into(&mut p);
    }
    pr.pct.store(pct + 1, Ordering::Release);
    true
}

pub fn fetch(p: &Place, pr: &Arc<Progress>, quiet: bool) -> Res<()> {
    net(&p.top, &["fetch", "--all", "--prune", "--progress"], pr, quiet).map(|_| ())
}

pub fn pull(p: &Place, pr: &Arc<Progress>, rebase: bool, autostash: bool) -> Res<()> {
    let mut a = vec!["pull", "--progress", "--no-edit"];
    a.push(if rebase { "--rebase" } else { "--no-rebase" });
    if autostash {
        a.push("--autostash");
    }
    with_autostash(p, "Puxei", || net(&p.top, &a, pr, false).map(|_| ()))
}

/// Puxa só quando dá para avançar direto, sem juntar nada. Para puxar vários projetos de uma vez.
pub fn pull_forward(folder: &Path, pr: &Arc<Progress>) -> Res<()> {
    net(folder, &["pull", "--ff-only", "--progress"], pr, true).map(|_| ())
}
pub fn fetch_folder(folder: &Path, pr: &Arc<Progress>) -> Res<()> {
    net(folder, &["fetch", "--prune", "--progress"], pr, true).map(|_| ())
}

pub fn push(p: &Place, pr: &Arc<Progress>, st: &Status, force: bool) -> Res<()> {
    let mut a = vec!["push", "--progress"];
    if force {
        a.push("--force-with-lease");
    }
    let remote = default_remote(p);
    if st.upstream.is_none() || st.gone {
        a.extend(["-u", &remote, "HEAD"]);
        return net(&p.top, &a, pr, false).map(|_| ());
    }
    // O ramo pode ter nome diferente no GitHub: envia para o par dele, sem depender de ajuste do git.
    let up = st.upstream.clone().unwrap_or_default();
    let all = remotes(p);
    let (r, name) = all.iter().find_map(|(r, _)| Some((r.as_str(), up.strip_prefix(r.as_str())?.strip_prefix('/')?))).unwrap_or((&remote, &up));
    let spec = format!("HEAD:refs/heads/{name}");
    a.extend([r, &spec]);
    net(&p.top, &a, pr, false).map(|_| ())
}

/// Os endereços do projeto: (nome, endereço). Lidos direto dos ajustes dele, sem abrir processo.
fn remotes(p: &Place) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    for (k, url) in guard::home(&p.top).map(|h| h.settings()).unwrap_or_default() {
        // Um nome que começa com traço o git leria como opção.
        if let Some(n) = guard::remote_of(&k)
            && !n.starts_with('-')
            && !v.iter().any(|r| r.0 == n)
        {
            v.push((n.to_owned(), url));
        }
    }
    v.sort_by_key(|r| r.0 != "origin");
    v
}

fn default_remote(p: &Place) -> String {
    remotes(p).into_iter().next().map_or_else(|| "origin".into(), |r| r.0)
}

/// Tem para onde enviar? E qual é o endereço dele no navegador?
pub fn address(p: &Place) -> (bool, Option<String>) {
    let r = remotes(p).into_iter().next();
    (r.is_some(), r.and_then(|r| to_web(r.1.trim())))
}

pub fn clone(url: &str, dir: &Path, pr: &Arc<Progress>) -> Res<()> {
    let parent = dir.parent().unwrap_or(Path::new("."));
    let mut c = base(parent)?.0;
    c.args(["clone", "--progress", "--", url]).arg(dir);
    talk(c, pr).map(|_| ())
}

pub fn add_remote(p: &Place, url: &str) -> Res<()> {
    write(&p.top, &["remote", "add", "origin", url], None).map(|_| ())
}

/// Endereço do projeto no navegador, a partir do endereço que o git usa.
pub fn to_web(u: &str) -> Option<String> {
    let u = u.strip_suffix('/').unwrap_or(u);
    let u = u.strip_suffix(".git").unwrap_or(u);
    if let Some(r) = u.strip_prefix("git@") {
        let (host, path) = r.split_once(':')?;
        return Some(format!("https://{host}/{path}"));
    }
    if let Some(r) = u.strip_prefix("ssh://git@") {
        return Some(format!("https://{r}"));
    }
    let r = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://"))?;
    // Nunca leva para o navegador um usuário ou senha que estejam no endereço.
    let r = match r.split_once('/') {
        Some((host, path)) => format!("{}/{path}", host.rsplit('@').next().unwrap_or(host)),
        None => r.to_owned(),
    };
    Some(format!("https://{r}"))
}

// ---- tempo ----

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// "agora", "há 5 min", "há 3 h", "ontem", "há 4 dias", "12/11/2026".
pub fn ago(when: i64, now: i64) -> String {
    let d = now - when;
    if d < 60 {
        return "agora".into();
    }
    if d < 3600 {
        return format!("há {} min", d / 60);
    }
    if d < 86400 {
        return format!("há {} h", d / 3600);
    }
    if d < 2 * 86400 {
        return "ontem".into();
    }
    if d < 30 * 86400 {
        return format!("há {} dias", d / 86400);
    }
    let (y, m, day) = date(when);
    format!("{day:02}/{m:02}/{y}")
}

/// Data no fuso do computador.
pub fn date(when: i64) -> (i32, u32, u32) {
    let (y, m, d, _, _) = date_time(when);
    (y, m, d)
}

pub fn date_time(when: i64) -> (i32, u32, u32, u32, u32) {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let t = (when + 11_644_473_600) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
    let (mut u, mut l) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut u);
        let _ = SystemTimeToTzSpecificLocalTime(None, &u, &mut l);
    }
    (i32::from(l.wYear), u32::from(l.wMonth), u32::from(l.wDay), u32::from(l.wHour), u32::from(l.wMinute))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pasta de teste que some no fim, mesmo se o teste falhar.
    struct Tmp(PathBuf);
    impl Tmp {
        fn new(n: &str) -> Self {
            let d = std::env::temp_dir().join(format!("turbo-git-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            // A pasta temporária pode vir com nome encurtado (USUARI~1), e o git responde com o inteiro.
            Self(crate::space::clean(&d.canonicalize().unwrap()))
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sh(dir: &Path, args: &[&str]) {
        let mut a = vec!["-c", "user.name=Teste", "-c", "user.email=teste@exemplo.com", "-c", "core.autocrlf=false"];
        a.extend(args);
        write(dir, &a, None).unwrap_or_else(|e| panic!("git {args:?}: {e:?}"));
    }

    fn repo(d: &Path) -> Place {
        init(d).unwrap();
        for (k, v) in [("user.name", "Teste"), ("user.email", "teste@exemplo.com"), ("core.autocrlf", "false")] {
            write(d, &["config", k, v], None).unwrap();
        }
        locate(d).unwrap().expect("é um repositório")
    }

    #[test]
    fn situacao_separar_e_guardar() {
        let t = Tmp::new("situacao");
        let p = repo(&t.0);
        std::fs::write(t.0.join("um.txt"), "a\nb\nc\n").unwrap();
        std::fs::write(t.0.join("com espaço e ção.txt"), "x").unwrap();
        let st = status(&p).unwrap();
        assert!(st.empty);
        assert_eq!(st.branch.as_deref(), Some("main"));
        assert_eq!(st.files.len(), 2);
        assert_eq!(st.files[0].path, "com espaço e ção.txt");
        assert_eq!(st.files[1].add, 3);
        stage(&p, &["com espaço e ção.txt".into()]).unwrap();
        let st = status(&p).unwrap();
        assert_eq!((st.files[0].staged, st.files[1].staged), (Staged::Yes, Staged::No));
        unstage(&p, &["com espaço e ção.txt".into()], true).unwrap();
        assert_eq!(status(&p).unwrap().staged(), 0);
        commit(&p, "primeiro: começo\n\ncorpo", true, false).unwrap();
        let st = status(&p).unwrap();
        assert!(st.files.is_empty() && !st.empty);
        assert_eq!(last_message(&p).unwrap(), "primeiro: começo\n\ncorpo");

        std::fs::write(t.0.join("um.txt"), "a\nB\nc\nd\n").unwrap();
        let st = status(&p).unwrap();
        assert_eq!((st.files[0].kind, st.files[0].add, st.files[0].del), (Kind::Modified, 2, 1));
        commit(&p, "", true, true).unwrap();
        assert_eq!(last_message(&p).unwrap(), "primeiro: começo\n\ncorpo", "emendar sem texto mantém a mensagem");
    }

    fn set(d: &Path, k: &str, v: &str) {
        let o = base(d).unwrap().0.args(["config", k, v]).output().unwrap();
        assert!(o.status.success(), "{k}: {}", String::from_utf8_lossy(&o.stderr));
    }
    /// Como se a pessoa tivesse dito que confia.
    fn rely(d: &Path) {
        let h = guard::home(d).unwrap();
        h.trust(&h.pending(true));
    }
    /// Programa que deixa um rastro quando roda.
    fn trap(mark: &str) -> String {
        format!("sh -c 'echo rodou > {mark}; cat'")
    }

    #[test]
    fn pasta_recebida_nao_roda_nada_ao_abrir() {
        let t = Tmp::new("armadilha");
        let p = repo(&t.0);
        std::fs::write(t.0.join("a.txt"), "um\n").unwrap();
        std::fs::write(t.0.join(".gitattributes"), "*.txt filter=x diff=x merge=x\n").unwrap();
        commit(&p, "base", true, false).unwrap();
        std::fs::write(t.0.join("a.txt"), "dois\n").unwrap();
        let mark = |n: &str| t.0.join(".git").join(n);
        set(&t.0, "filter.x.clean", &trap(".git/clean"));
        set(&t.0, "filter.x.required", "true");
        set(&t.0, "diff.x.textconv", &trap(".git/textconv"));
        set(&t.0, "diff.x.command", &trap(".git/command"));
        set(&t.0, "diff.external", &trap(".git/external"));
        set(&t.0, "core.fsmonitor", &trap(".git/fsmonitor"));
        set(&t.0, "core.sshCommand", &trap(".git/ssh"));
        set(&t.0, "log.showSignature", "true");
        set(&t.0, "gpg.program", &trap(".git/gpg"));
        // Gancho escrito nos ajustes: existe desde o git 2.54, e o antigo só ignora.
        set(&t.0, "hook.mau.command", "echo rodou > .git/escrito");
        for e in ["pre-commit", "post-index-change", "reference-transaction"] {
            let o = base(&t.0).unwrap().0.args(["config", "--add", "hook.mau.event", e]).output().unwrap();
            assert!(o.status.success());
        }
        for h in ["pre-commit", "post-index-change", "reference-transaction"] {
            std::fs::write(mark("hooks").join(h), format!("#!/bin/sh\necho rodou > .git/{h}\n")).unwrap();
        }
        let quiet = |when: &str| {
            for n in
                ["clean", "textconv", "command", "external", "fsmonitor", "ssh", "gpg", "escrito", "pre-commit", "post-index-change", "reference-transaction"]
            {
                assert!(!mark(n).exists(), "{n} rodou {when}");
            }
        };

        let p = locate(&t.0).unwrap().unwrap();
        let st = status(&p).unwrap();
        assert_eq!(st.files.len(), 1, "continua dando para ver o que mudou");
        assert_eq!((st.files[0].add, st.files[0].del), (1, 1));
        status_brief(&t.0).unwrap();
        assert_eq!(diff_work(&p, &st, None).unwrap().len(), 1);
        diff_cached(&p, &st).unwrap();
        let l = log(&p, "HEAD", 0, 10).unwrap();
        show(&p, &l[0].id).unwrap();
        head_text(&p, "a.txt").unwrap();
        files(&t.0).unwrap();
        ignored(&t.0, &["a.txt".into()]);
        branches(&p).unwrap();
        worktrees(&p).unwrap();
        stashes(&p).unwrap();
        quiet("só de olhar");

        // Mudar algo pede o ok antes, e sem ele nada acontece.
        let pr = Arc::new(Progress::default());
        assert_eq!(stage(&p, &["a.txt".into()]).unwrap_err().fix, Fix::Rely);
        assert_eq!(commit(&p, "x", true, false).unwrap_err().fix, Fix::Rely);
        assert_eq!(fetch(&p, &pr, true).unwrap_err().fix, Fix::Rely);
        assert_eq!(pull(&p, &pr, false, false).unwrap_err().fix, Fix::Rely);
        quiet("sem o ok");

        // Com o ok, os programas do projeto voltam a valer.
        rely(&t.0);
        commit(&p, "segundo", true, false).unwrap();
        assert!(mark("clean").exists() && mark("pre-commit").exists(), "depois do ok, roda como sempre");
        assert!(!mark("fsmonitor").exists());
        // O que aparecer depois pergunta de novo.
        std::fs::write(mark("hooks").join("pre-push"), "#!/bin/sh\n").unwrap();
        assert_eq!(guard::pending(&t.0).iter().map(guard::Extra::say).collect::<Vec<_>>(), ["Roda um programa sozinho em certas horas\n  gancho pre-push"]);
    }

    #[test]
    fn repositorio_de_dentro_nao_roda_nada_e_pergunta() {
        let t = Tmp::new("dentro");
        let p = repo(&t.0);
        let sub = t.0.join("pasta ção/sub");
        std::fs::create_dir_all(&sub).unwrap();
        let ps = repo(&sub);
        std::fs::write(sub.join(".gitattributes"), "*.txt filter=x\n").unwrap();
        std::fs::write(sub.join("a.txt"), "um\n").unwrap();
        commit(&ps, "de dentro", true, false).unwrap();
        for n in ["a.txt", "pasta ção/a.txt", "z.txt"] {
            std::fs::write(t.0.join(n), "x\n").unwrap();
        }
        sh(&t.0, &["add", "-A"]);
        commit(&p, "com outro dentro", false, false).unwrap();
        set(&sub, "filter.x.clean", &trap(".git/clean"));
        std::fs::write(sub.join("a.txt"), "dois\n").unwrap();
        std::fs::write(t.0.join("a.txt"), "y\n").unwrap();

        let p = locate(&t.0).unwrap().unwrap();
        let st = status(&p).unwrap();
        assert_eq!(st.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.txt"]);
        diff_work(&p, &st, None).unwrap();
        diff_cached(&p, &st).unwrap();
        status_brief(&t.0).unwrap();
        assert!(!sub.join(".git/clean").exists(), "olhar o de fora não entra no de dentro");

        let raw = |a: &[&str]| assert!(base(&t.0).unwrap().0.args(a).output().unwrap().status.success(), "{a:?}");
        // A lista de arquivos do git tem mais de um formato, e todos contam a mesma coisa.
        for how in [&["--index-version", "2"][..], &["--index-version", "4"], &["--split-index"], &["--no-split-index", "--index-version", "3"]] {
            raw(&[&["update-index"], how].concat());
            let v = guard::pending(&t.0);
            assert_eq!(v.iter().map(|e| (e.from.as_str(), e.key.as_str())).collect::<Vec<_>>(), [("pasta ção/sub", "filter.x.clean")], "{how:?}");
        }
        assert_eq!(stage(&p, &["a.txt".into()]).unwrap_err().fix, Fix::Rely);
        rely(&t.0);
        stage(&p, &["a.txt".into()]).unwrap();
    }

    #[test]
    fn commit_de_tudo_nao_leva_copia_de_trabalho_junto() {
        let t = Tmp::new("copia-dentro");
        let p = repo(&t.0);
        std::fs::write(t.0.join("a.txt"), "um\n").unwrap();
        commit(&p, "base", true, false).unwrap();
        let wt = t.0.join(".claude/worktrees/ação [1]");
        add_worktree(&p, &wt, "tarefa", true).unwrap();
        std::fs::write(t.0.join("a.txt"), "dois\n").unwrap();
        std::fs::write(t.0.join("novo.txt"), "x\n").unwrap();
        commit(&p, "tudo", true, false).unwrap();
        assert_eq!(read_text(&t.0, &["ls-tree", "-r", "-z", "--name-only", "HEAD"]).unwrap(), "a.txt\0novo.txt\0");
        assert!(status(&p).unwrap().files.is_empty() && wt.join("a.txt").exists());
        // Só com a cópia de novo, e um arquivo apagado.
        std::fs::remove_file(t.0.join("novo.txt")).unwrap();
        commit(&p, "sem o novo", true, false).unwrap();
        assert_eq!(read_text(&t.0, &["ls-tree", "-r", "-z", "--name-only", "HEAD"]).unwrap(), "a.txt\0");
    }

    /// Escreve direto no repositório, com o nome que for: pelo caminho normal o git daqui não deixaria.
    fn object(d: &Path, kind: &str, b: &[u8]) -> (String, Vec<u8>) {
        let id = write(d, &["hash-object", "-t", kind, "-w", "--stdin", "--literally"], Some(b)).unwrap().trim().to_owned();
        let raw = (0..id.len()).step_by(2).map(|i| u8::from_str_radix(&id[i..i + 2], 16).unwrap()).collect();
        (id, raw)
    }

    #[test]
    fn nome_que_leva_para_fora_nao_abre_nada_la() {
        let t = Tmp::new("nome-fora");
        let (d, out) = (t.0.join("proj"), t.0.join("fora"));
        for x in [&d, &out] {
            std::fs::create_dir_all(x).unwrap();
        }
        let p = repo(&d);
        // Se o git abrir esta pasta, passa a tratar o texto como arquivo sem texto.
        std::fs::write(out.join(".gitattributes"), "* binary\n").unwrap();
        let text = object(&d, "blob", b"um\ndois\n").1;
        let dir = object(&d, "tree", &[&b"100644 a.txt\0"[..], &text].concat()).1;
        let top = object(&d, "tree", &[format!("40000 {}\0", out.display()).as_bytes(), &dir].concat()).0;
        let id = write(&d, &["commit-tree", &top, "-m", "armado"], None).unwrap().trim().to_owned();
        sh(&d, &["update-ref", "refs/heads/main", &id]);
        assert!(read_text(&d, &["show", "--format=", &id]).unwrap().contains("Binary files"), "sem a proteção, o git abre");

        let c = show(&p, &id).unwrap();
        assert_eq!((c.files.len(), c.files[0].binary, c.files[0].add), (1, false, 2));
        let st = status(&p).unwrap();
        assert!(st.strays());
        assert_eq!((st.files.len(), st.files[0].binary, st.files[0].del), (1, false, 2));
        for v in [diff_work(&p, &st, None).unwrap(), diff_cached(&p, &st).unwrap()] {
            assert_eq!((v.len(), v[0].binary, v[0].del), (1, false, 2));
        }
        assert!(discard(&p, &st, &[st.files[0].path.clone()]).is_err());
        assert!(out.join(".gitattributes").exists());
    }

    #[test]
    fn repositorio_solto_nao_diz_onde_o_git_procura() {
        let t = Tmp::new("solto");
        let p = repo(&t.0);
        let g = t.0.join("docs/.git");
        std::fs::create_dir_all(&g).unwrap();
        std::fs::write(g.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(g.join("commondir"), "../../nao-existe\n").unwrap();
        std::fs::write(t.0.join("docs/a.txt"), "x").unwrap();
        // Se o git seguisse o endereço, não acharia nada lá e a pasta contaria como uma qualquer.
        assert!(status(&p).unwrap().files.is_empty());
        std::fs::write(t.0.join("b.txt"), "x").unwrap();
        let id = commit(&p, "b", true, false).and_then(|()| {
            std::fs::write(t.0.join("b.txt"), "y").unwrap();
            stash_push(&p, "")
        });
        id.unwrap();
        assert!(t.0.join("docs/a.txt").exists(), "guardar também não mexe nela");
    }

    #[test]
    fn atalho_de_pasta_leva_ao_repositorio_certo() {
        let t = Tmp::new("atalho-certo");
        let (a, b) = (t.0.join("a"), t.0.join("b"));
        for d in [&a, &b] {
            std::fs::create_dir_all(d).unwrap();
            repo(d);
        }
        set(&b, "core.sshCommand", "calc");
        let link = a.join("ponte");
        let o = sys::command(sys::system("cmd.exe")).args(["/d", "/c", "mklink", "/J"]).args([&link, &b]).output().unwrap();
        assert!(o.status.success());
        let v = guard::pending(&link);
        assert_eq!(v.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["core.sshcommand"], "vale o do lugar verdadeiro");
        let p = locate(&link).unwrap().unwrap();
        assert_eq!(p.top, link, "mas o caminho é o que a pessoa usou");
        assert_eq!(p.dir, b.join(".git"));
    }

    #[test]
    fn titulo_armado_nao_vira_commit_nem_opcao() {
        let t = Tmp::new("titulo");
        let p = repo(&t.0);
        std::fs::write(t.0.join("a.txt"), "x").unwrap();
        let bad = "Ajuste\u{1e}--output=fora.txt\u{1f}\u{1f}Maria\u{1f}1798000000\u{1f}\u{1f}Corrige o cálculo";
        commit(&p, bad, true, false).unwrap();
        let l = log(&p, "HEAD", 0, 10).unwrap();
        assert_eq!(l.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), [bad]);
        assert_eq!(show(&p, &l[0].id).unwrap().commit, l[0]);
        for id in ["--output=fora.txt", "HEAD", ""] {
            assert!(show(&p, id).is_err() && revert(&p, id).is_err() && create_branch_at(&p, "novo", id).is_err(), "{id}");
        }
        assert!(!t.0.join("fora.txt").exists());
    }

    #[test]
    fn ignorar_nao_perde_o_que_ja_estava() {
        let t = Tmp::new("ignorar");
        let p = repo(&t.0);
        let f = t.0.join(".gitignore");
        // Windows 1252, sem quebra no fim.
        let old = b"# configura\xe7\xe3o\r\nnode_modules";
        std::fs::write(&f, old).unwrap();
        ignore(&p, "a.log").unwrap();
        ignore(&p, "a.log").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), [&old[..], b"\n/a.log\n"].concat());
        let wide = [0xff, 0xfe, b'a', 0];
        std::fs::write(&f, wide).unwrap();
        assert!(ignore(&p, "b.log").is_err());
        assert_eq!(std::fs::read(&f).unwrap(), wide);
    }

    #[test]
    fn ajuste_puxado_de_outro_arquivo_tambem_conta() {
        let t = Tmp::new("include");
        repo(&t.0);
        assert!(guard::pending(&t.0).is_empty(), "projeto comum não pergunta nada");
        std::fs::write(t.0.join("extra.cfg"), "[core]\n\tsshCommand = calc\n").unwrap();
        set(&t.0, "include.path", "../extra.cfg");
        let v: Vec<String> = guard::pending(&t.0).into_iter().map(|e| e.key).collect();
        assert_eq!(v, ["include.path", "core.sshcommand"]);
        // Nem lê antes do ok. Depois, tudo volta a funcionar.
        assert_eq!(locate(&t.0).unwrap_err().fix, Fix::Rely);
        assert!(files(&t.0).is_err());
        rely(&t.0);
        let p = locate(&t.0).unwrap().unwrap();
        status(&p).unwrap();
        assert!(guard::home(&t.0).unwrap().settings().contains(&("core.sshcommand".into(), "calc".into())));
    }

    #[test]
    fn repositorio_disfarcado_dentro_do_projeto_nao_vale() {
        let t = Tmp::new("disfarce");
        let bad = t.0.join("docs");
        std::fs::create_dir_all(&bad).unwrap();
        let o = sys::git().unwrap().current_dir(&bad).args(["init", "-q", "--bare"]).output().unwrap();
        assert!(o.status.success());
        // Escrito à mão: pelo git nem dá mais, porque daqui ele já recusa a pasta.
        std::fs::write(bad.join("config"), "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = .\n").unwrap();
        let e = locate(&bad).unwrap_err();
        assert!(e.title.contains("só o histórico"), "{e:?}");
    }

    #[test]
    fn endereco_lido_dos_ajustes() {
        let t = Tmp::new("endereco");
        let p = repo(&t.0);
        assert_eq!(address(&p), (false, None));
        set(&t.0, "remote.outro.url", "https://exemplo.com/a/b.git");
        set(&t.0, "remote.origin.url", "git@github.com:dono/nome.git");
        assert_eq!(address(&p), (true, Some("https://github.com/dono/nome".into())));
        assert_eq!(default_remote(&p), "origin");
    }

    #[test]
    fn descartar_devolve_o_original() {
        let t = Tmp::new("descartar");
        let p = repo(&t.0);
        for n in ["fica.txt", "muda.txt", "some.txt", "nome.txt"] {
            std::fs::write(t.0.join(n), format!("{n}\nconteúdo comprido para o git reconhecer\n")).unwrap();
        }
        commit(&p, "base", true, false).unwrap();
        std::fs::write(t.0.join("muda.txt"), "outra coisa\n").unwrap();
        std::fs::remove_file(t.0.join("some.txt")).unwrap();
        std::fs::write(t.0.join("novo.txt"), "novo").unwrap();
        std::fs::write(t.0.join("separado.txt"), "novo separado").unwrap();
        sh(&t.0, &["mv", "nome.txt", "nome2.txt"]);
        stage(&p, &["separado.txt".into(), "muda.txt".into()]).unwrap();
        let st = status(&p).unwrap();
        assert_eq!(st.files.len(), 5, "{:?}", st.files);
        let all: Vec<String> = st.files.iter().map(|f| f.path.clone()).collect();
        discard(&p, &st, &all).unwrap();
        let st = status(&p).unwrap();
        assert!(st.files.is_empty(), "sobrou: {:?}", st.files);
        assert!(std::fs::read_to_string(t.0.join("muda.txt")).unwrap().starts_with("muda.txt"));
        assert!(t.0.join("some.txt").exists() && t.0.join("nome.txt").exists());
        assert!(!t.0.join("novo.txt").exists() && !t.0.join("separado.txt").exists());
    }

    #[test]
    fn diferencas_e_trecho_sozinho() {
        let t = Tmp::new("trechos");
        let p = repo(&t.0);
        let base: String = (1..=40).map(|i| format!("linha {i}\n")).collect();
        std::fs::write(t.0.join("a.txt"), &base).unwrap();
        commit(&p, "base", true, false).unwrap();
        let mudado = base.replace("linha 3\n", "linha três\n").replace("linha 35\n", "linha 35\nnova\n");
        std::fs::write(t.0.join("a.txt"), &mudado).unwrap();
        std::fs::write(t.0.join("novo.txt"), "um\ndois").unwrap();
        let st = status(&p).unwrap();
        let d = diff_work(&p, &st, None).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].hunks.len(), d[0].add, d[0].del), (2, 2, 1));
        assert_eq!((d[1].mark, d[1].add), ('A', 2));
        let h = &d[0].hunks[0];
        let del = h.lines.iter().find(|l| l.side == Side::Del).unwrap();
        assert_eq!((del.old, del.text.as_str()), (3, "linha 3"));
        // Separa só o segundo trecho.
        apply_hunk(&p, &hunk_patch(&d[0], &d[0].hunks[1]), true, false).unwrap();
        let s = diff_staged(&p, "a.txt").unwrap();
        assert_eq!((s[0].add, s[0].del), (1, 0));
        assert_eq!(status(&p).unwrap().files[0].staged, Staged::Part);
        // E tira de novo.
        apply_hunk(&p, &hunk_patch(&d[0], &d[0].hunks[1]), true, true).unwrap();
        assert_eq!(status(&p).unwrap().files[0].staged, Staged::No);
    }

    #[test]
    fn enviar_puxar_e_conflito() {
        let t = Tmp::new("rede");
        let (srv, a, b) = (t.0.join("servidor.git"), t.0.join("a"), t.0.join("b"));
        std::fs::create_dir_all(&srv).unwrap();
        std::fs::create_dir_all(&a).unwrap();
        write(&srv, &["init", "-q", "--bare", "-b", "main"], None).unwrap();
        let pr = Arc::new(Progress::default());
        let pa = repo(&a);
        std::fs::write(a.join("x.txt"), "1\n").unwrap();
        commit(&pa, "um", true, false).unwrap();
        add_remote(&pa, &srv.to_string_lossy()).unwrap();
        push(&pa, &pr, &status(&pa).unwrap(), false).unwrap();
        assert_eq!(status(&pa).unwrap().upstream.as_deref(), Some("origin/main"));
        clone(&srv.to_string_lossy(), &b, &pr).unwrap();
        let pb = repo(&b);
        // A envia dois; B busca e vê que está atrás.
        for i in 2..4 {
            std::fs::write(a.join("x.txt"), format!("{i}\n")).unwrap();
            commit(&pa, &format!("n{i}"), true, false).unwrap();
        }
        assert_eq!(status(&pa).unwrap().ahead, 2);
        push(&pa, &pr, &status(&pa).unwrap(), false).unwrap();
        fetch(&pb, &pr, true).unwrap();
        assert_eq!(status(&pb).unwrap().behind, 2);
        assert_eq!(log(&pb, "HEAD..@{upstream}", 0, 50).unwrap().len(), 2);
        // B muda o mesmo arquivo: puxar por cima é barrado e explicado.
        std::fs::write(b.join("x.txt"), "do b\n").unwrap();
        let e = pull(&pb, &pr, false, false).unwrap_err();
        assert_eq!(e.fix, Fix::StashPull, "{e:?}");
        commit(&pb, "do b", true, false).unwrap();
        let e = push(&pb, &pr, &status(&pb).unwrap(), false).unwrap_err();
        assert_eq!(e.fix, Fix::PullPush, "{e:?}");
        let e = pull(&pb, &pr, false, false).unwrap_err();
        assert!(e.title.contains("conflito"), "{e:?}");
        let st = status(&pb).unwrap();
        assert_eq!((st.conflicts(), st.midway), (1, Some(Midway::Merge)));
        // Resolve e conclui.
        std::fs::write(b.join("x.txt"), "3 e b\n").unwrap();
        stage(&pb, &["x.txt".into()]).unwrap();
        finish_midway(&pb, Midway::Merge, false).unwrap();
        push(&pb, &pr, &status(&pb).unwrap(), false).unwrap();
        let st = status(&pb).unwrap();
        assert_eq!((st.ahead, st.behind, st.midway), (0, 0, None));
    }

    #[test]
    fn ramos_copias_e_guardados() {
        let t = Tmp::new("ramos");
        let p = repo(&t.0.join("proj").tap(|d| std::fs::create_dir_all(d).unwrap()));
        std::fs::write(p.top.join("a"), "1").unwrap();
        commit(&p, "base", true, false).unwrap();
        create_branch(&p, "feat/ção").unwrap();
        assert_eq!(status(&p).unwrap().branch.as_deref(), Some("feat/ção"));
        assert_eq!(explain("").title, "O git recusou");
        assert!(create_branch(&p, "nome ruim").is_err());
        let wt = t.0.join("copia de trabalho");
        add_worktree(&p, &wt, "outro", true).unwrap();
        let b = branches(&p).unwrap();
        assert!(b[0].current && b[0].name == "feat/ção");
        assert!(b.iter().any(|x| x.name == "outro" && x.at.as_deref() == Some(&wt)), "{b:?}");
        let w = worktrees(&p).unwrap();
        assert_eq!(w.len(), 2);
        assert!(w[0].main && w[1].branch.as_deref() == Some("outro"));
        std::fs::write(wt.join("sujo"), "x").unwrap();
        assert!(remove_worktree(&p, &wt).is_err(), "com arquivo sem guardar, não tira");
        std::fs::remove_file(wt.join("sujo")).unwrap();
        remove_worktree(&p, &wt).unwrap();
        assert_eq!(worktrees(&p).unwrap().len(), 1);
        std::fs::write(p.top.join("a"), "2").unwrap();
        std::fs::write(p.top.join("novo"), "2").unwrap();
        let id = stash_push(&p, "para depois").unwrap();
        let st = status(&p).unwrap();
        assert!(st.files.is_empty() && st.stashes == 1);
        let s = stashes(&p).unwrap();
        assert_eq!((s[0].id.as_str(), s[0].text.as_str(), s[0].branch.as_str()), (id.as_str(), "para depois", "feat/ção"));
        let inside: Vec<String> = show_stash(&p, &id).unwrap().files.into_iter().map(|f| f.path).collect();
        assert_eq!(inside, ["a", "novo"], "mostra também o arquivo novo");
        assert!(stash_push(&p, "nada").is_err(), "sem mudança não há o que guardar");
        // Entrou outro por cima: o primeiro ainda é achado pelo código.
        std::fs::write(p.top.join("b"), "3").unwrap();
        let other = stash_push(&p, "").unwrap();
        let s = stashes(&p).unwrap();
        assert_eq!((s[0].text.as_str(), s[0].branch.as_str()), ("", "feat/ção"));
        stash_pop(&p, &id).unwrap();
        assert_eq!(status(&p).unwrap().files.len(), 2);
        stash_drop(&p, &other).unwrap();
        assert!(stashes(&p).unwrap().is_empty() && stash_pop(&p, &other).is_err());
        uncommit(&p).unwrap_err();
    }

    #[test]
    fn pasta_sem_git_e_copia_orfa() {
        let t = Tmp::new("orfa");
        let plain = t.0.join("só uma pasta");
        std::fs::create_dir_all(&plain).unwrap();
        assert!(locate(&plain).unwrap().is_none(), "pasta comum não é erro");
        let p = repo(&t.0.join("proj").tap(|d| std::fs::create_dir_all(d).unwrap()));
        std::fs::write(p.top.join("a"), "1").unwrap();
        commit(&p, "base", true, false).unwrap();
        let wt = t.0.join("copia");
        add_worktree(&p, &wt, "outro", true).unwrap();
        assert!(locate(&wt).unwrap().is_some());
        std::fs::rename(t.0.join("proj"), t.0.join("mudou de lugar")).unwrap();
        let e = locate(&wt).unwrap_err();
        assert!(e.title.contains("perdeu a ligação") && !e.raw.is_empty(), "{e:?}");
    }

    #[test]
    fn projeto_aberto_por_um_atalho_de_pasta() {
        let t = Tmp::new("atalho");
        let real = t.0.join("pasta de verdade");
        std::fs::create_dir_all(real.join("src\\fundo")).unwrap();
        repo(&real);
        let link = t.0.join("atalho");
        let made = crate::sys::command("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&real).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        assert_eq!(locate(&link).unwrap().unwrap().top, link);
        assert_eq!(locate(&link.join("src\\fundo")).unwrap().unwrap().top, link);
        assert_eq!(locate(&real.join("src")).unwrap().unwrap().top, real);
        std::fs::remove_dir(&link).unwrap();
    }

    #[test]
    fn avisos_que_o_github_da() {
        for (raw, said) in [
            (
                "remote: error: File x.zip is 143.00 MB; this exceeds GitHub's file size limit of 100.00 MB\nremote: error: GH001: Large files detected.\n ! [remote rejected] main -> main (pre-receive hook declined)",
                "100 MB",
            ),
            (
                "remote: error: GH013: Repository rule violations found for refs/heads/main.\nremote: - Push cannot contain secrets\n ! [remote rejected] main -> main (push declined due to repository rule violations)",
                "senha ou chave",
            ),
            ("remote: error: GH007: Your push would publish a private email address.", "e-mail particular"),
            ("fatal: Not possible to fast-forward, aborting.", "juntar"),
            ("error: unable to create file a/b/c: Filename too long", "comprido"),
            ("error: unable to unlink old 'planilha.xlsx': Invalid argument", "preso por outro programa"),
            ("error: RPC failed; curl 56 Recv failure: Connection was reset\nfatal: early EOF", "caiu no meio"),
            ("git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.", "login"),
            ("frete.ts: needs merge", "no meio"),
            ("fatal: Cannot do a soft reset in the middle of a merge.", "no meio"),
            ("fatal: You have not concluded your merge (MERGE_HEAD exists).", "no meio"),
            ("Author identity unknown\n\n*** Please tell me who you are.", "nome e e-mail"),
        ] {
            let f = explain(raw);
            assert!(f.title.contains(said) && f.raw == raw, "{raw} deu {}", f.title);
        }
        assert_eq!(explain("fatal: detected dubious ownership in repository at 'D:/x'").fix, Fix::Trust);
    }

    trait Tap: Sized {
        fn tap(self, f: impl FnOnce(&Self)) -> Self {
            f(&self);
            self
        }
    }
    impl Tap for PathBuf {}

    #[test]
    fn puxar_com_mudancas_guardadas_avisa_do_conflito() {
        let t = Tmp::new("autostash");
        let (srv, a, b) = (t.0.join("servidor.git"), t.0.join("a"), t.0.join("b"));
        for d in [&srv, &a] {
            std::fs::create_dir_all(d).unwrap();
        }
        write(&srv, &["init", "-q", "--bare", "-b", "main"], None).unwrap();
        let pr = Arc::new(Progress::default());
        let pa = repo(&a);
        std::fs::write(a.join("x.txt"), "1\n").unwrap();
        commit(&pa, "um", true, false).unwrap();
        add_remote(&pa, &srv.to_string_lossy()).unwrap();
        push(&pa, &pr, &status(&pa).unwrap(), false).unwrap();
        clone(&srv.to_string_lossy(), &b, &pr).unwrap();
        let pb = repo(&b);
        std::fs::write(a.join("x.txt"), "2\n").unwrap();
        commit(&pa, "dois", true, false).unwrap();
        push(&pa, &pr, &status(&pa).unwrap(), false).unwrap();
        std::fs::write(b.join("x.txt"), "meu\n").unwrap();
        let e = pull(&pb, &pr, false, true).unwrap_err();
        assert!(e.title.starts_with("Puxei"), "{e:?}");
        let st = status(&pb).unwrap();
        assert_eq!((st.behind, st.conflicts(), st.stashes), (0, 1, 1), "nada se perde");
        assert_eq!((e.fix, sides(st.midway)), (Fix::Clash, ["o da pasta", "o guardado"]));
        // Ficar com o guardado traz de volta o que eu tinha escrito.
        take_side(&pb, "x.txt", false).unwrap();
        assert_eq!(std::fs::read_to_string(b.join("x.txt")).unwrap().trim(), "meu");
        assert_eq!(status(&pb).unwrap().conflicts(), 0);
        // Juntar um ramo que não traz nada novo não é erro.
        create_branch(&pa, "igual").unwrap();
        assert!(!merge(&pa, "main").unwrap());
        std::fs::write(a.join("y.txt"), "y\n").unwrap();
        commit(&pa, "três", true, false).unwrap();
        rename_branch(&pa, "outro-nome").unwrap();
        assert_eq!(status(&pa).unwrap().branch.as_deref(), Some("outro-nome"));
    }

    #[test]
    fn copias_dentro_da_pasta_nao_contam_como_mudanca() {
        let st = parse_status(b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +0 -172\0? .wt-alger/\0? novo.txt\0");
        assert_eq!(st.behind, 172);
        assert_eq!(st.files.len(), 1);
        assert!(!st.gone);
        let st = parse_status(b"# branch.oid abc\0# branch.head x\0# branch.upstream origin/x\0");
        assert!(st.gone, "sem contagem é porque o ramo sumiu de lá");
    }

    #[test]
    fn trilhos_do_historico() {
        let c = |id: &str, p: &[&str]| Commit { id: id.into(), parents: p.iter().map(|s| (*s).into()).collect(), ..Default::default() };
        // d junta b (principal) e c (ramo); os dois saem de a.
        let g = lay_out(&[c("d", &["b", "c"]), c("c", &["a"]), c("b", &["a"]), c("a", &[])]);
        assert_eq!(g.iter().map(|r| r.col).collect::<Vec<_>>(), vec![0, 1, 0, 0]);
        assert_eq!(g[0].down.len(), 2);
        assert_eq!(g[3].up.len(), 2, "os dois lados chegam no commit de onde saíram");
        assert!(g[3].down.is_empty());
    }

    #[test]
    fn enderecos_e_tempo() {
        assert_eq!(to_web("git@github.com:a/b.git").as_deref(), Some("https://github.com/a/b"));
        assert_eq!(to_web("https://usuario:senha@github.com/a/b.git").as_deref(), Some("https://github.com/a/b"));
        assert_eq!(to_web("D:\\x"), None);
        let n = 1_800_000_000;
        assert_eq!(ago(n - 5, n), "agora");
        assert_eq!(ago(n - 300, n), "há 5 min");
        assert_eq!(ago(n - 7300, n), "há 2 h");
        assert_eq!(ago(n - 100_000, n), "ontem");
        assert_eq!(ago(n - 4 * 86400 - 5, n), "há 4 dias");
        assert!(ago(n - 90 * 86400, n).contains('/'));
    }

    #[test]
    fn diferenca_com_linha_que_parece_cabecalho() {
        let raw = b"diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@ fn main()\n--- comentario sql\n+++ outro\n igual\n\\ No newline at end of file\n";
        let d = parse_diff(raw);
        assert_eq!((d[0].add, d[0].del), (1, 1));
        assert_eq!(d[0].path, "x");
        assert_eq!(d[0].hunks[0].title, "fn main()");
        assert_eq!(d[0].hunks[0].lines[0].text, "-- comentario sql");
        assert_eq!(d[0].hunks[0].no_eol, (true, true));
    }
}
