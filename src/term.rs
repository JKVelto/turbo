//! Terminal de verdade: conversa com o Windows pelo ConPTY e entende tudo o que os programas de
//! linha de comando mandam (cores, tela cheia, mouse) usando o motor do Alacritty.

use crate::geom::{Color, Rect, alpha_of, mix, over};
use crate::gfx::is_box_char;
use crate::sys::{self, wide};
use crate::text::unseen;
use crate::theme::Theme;
use crate::ui::{Cursor, Input, Key, LEFT, MIDDLE, Mods, RIGHT, Scroll, Ui, vk};
use crate::win::wake;
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll as Move};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term as Grid, TermMode};
use alacritty_terminal::vte::ansi::{Color as Tint, CursorShape, NamedColor, Processor, Rgb};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Console::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::*;
use windows::core::{PCWSTR, PWSTR};

const HISTORY: usize = 5000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub name: String,
    pub cmd: String,
}

/// Os terminais instalados neste computador. O primeiro é o padrão.
pub fn shells() -> Vec<Shell> {
    let mut v = Vec::new();
    let mut add = |name: &str, exe: PathBuf, args: &str| v.push(Shell { name: name.into(), cmd: format!("\"{}\"{args}", exe.display()) });
    add("PowerShell", sys::system(r"WindowsPowerShell\v1.0\powershell.exe"), " -NoLogo");
    if let Some(p) = sys::installed("pwsh.exe", r"PowerShell\7\pwsh.exe") {
        add("PowerShell 7", p, " -NoLogo");
    }
    add("Prompt de Comando", sys::system("cmd.exe"), "");
    // O git pode ser achado em Git\cmd ou em Git\mingw64\bin.
    let git_bash =
        sys::installed("git.exe", r"Git\cmd\git.exe").and_then(|g| g.ancestors().skip(1).take(3).map(|d| d.join(r"bin\bash.exe")).find(|p| p.is_file()));
    if let Some(p) = git_bash {
        add("Git Bash", p, " --login -i");
    }
    if let Some(p) = Some(sys::system("wsl.exe")).filter(|p| p.is_file()).or_else(|| sys::in_path("wsl.exe")) {
        add("Linux (WSL)", p, "");
    }
    v
}

/// O que vai ser colado, sem as teclas de controle que podem vir escondidas no meio do texto copiado: com elas, um site
/// conseguiria sair da colagem e mandar o terminal rodar o que quisesse.
fn clean_paste(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\n', "\r").chars().filter(|c| !c.is_control() || matches!(c, '\r' | '\t')).collect()
}

/// Quem está recebendo sabe reconhecer uma colagem? No Prompt e no PowerShell parados, não: ali cada linha roda assim que
/// entra. E um arquivo malicioso, só de ser mostrado na tela, consegue deixar ligado o aviso de que sabem.
fn knows_paste(mode: TermMode, shell: &str, running: bool) -> bool {
    let low = shell.to_lowercase();
    let bare = !running && ["cmd.exe", "powershell.exe", "pwsh.exe"].iter().any(|s| low.contains(s));
    mode.contains(TermMode::BRACKETED_PASTE) && !bare
}

/// Caminho pronto para ser um argumento só, sem o terminal interpretar nada do nome.
fn quoted(p: &str, shell: &str) -> String {
    if shell.contains("bash.exe") || shell.contains("wsl.exe") {
        return format!("'{}'", p.replace('\'', r"'\''"));
    }
    if p.chars().all(|c| c.is_alphanumeric() || r"\/:._-+~".contains(c)) {
        return p.to_owned();
    }
    if shell.contains("cmd.exe") {
        return format!("\"{p}\"");
    }
    // Para o PowerShell, as aspas curvas também abrem e fecham um texto. Dobradas, contam como letra.
    let mut out = String::from("'");
    for c in p.chars() {
        out.push(c);
        if "'‘’‚‛".contains(c) {
            out.push(c);
        }
    }
    out + "'"
}

// ---- ligação com o Windows ----

struct Pty {
    con: HPCON,
    process: HANDLE,
    pid: u32,
}

fn os(e: windows::core::Error) -> String {
    e.message()
}

/// Variáveis de ambiente atuais do usuário, lidas agora: programa instalado há pouco já aparece.
fn environment() -> Vec<u16> {
    use windows::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
    use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    let mut vars: Vec<(String, String)> = Vec::new();
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token).is_ok() {
            let mut block = std::ptr::null_mut();
            if CreateEnvironmentBlock(&mut block, Some(token), false).is_ok() {
                let mut p = block.cast::<u16>().cast_const();
                while *p != 0 {
                    let mut n = 0;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                    // "=C:=C:\pasta" começa com igual: procura o separador depois do primeiro caractere.
                    if let Some(i) = s.char_indices().skip(1).find(|c| c.1 == '=').map(|c| c.0) {
                        vars.push((s[..i].to_owned(), s[i + 1..].to_owned()));
                    }
                    p = p.add(n + 1);
                }
                let _ = DestroyEnvironmentBlock(block);
            }
            let _ = CloseHandle(token);
        }
    }
    if vars.is_empty() {
        vars = std::env::vars_os().map(|(k, v)| (k.to_string_lossy().into(), v.to_string_lossy().into())).collect();
    }
    for (k, v) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "Turbo"), ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))] {
        vars.retain(|x| !x.0.eq_ignore_ascii_case(k));
        vars.push((k.into(), v.into()));
    }
    vars.sort_by_key(|v| v.0.to_uppercase());
    let mut out = Vec::new();
    for (k, v) in vars {
        out.extend(format!("{k}={v}").encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

/// Quantos terminais ainda têm o programa deles aberto.
static ALIVE: AtomicU32 = AtomicU32::new(0);

/// O PowerShell que vem no Windows grava o histórico de comandos com uma trava que todos os terminais dividem. Se um deles
/// é encerrado bem nessa hora, o próximo que pega a trava não solta mais (defeito do PSReadLine 2.0), e cada comando nos
/// outros passa a demorar um segundo. Aqui o Turbo pega a trava que ficou largada e solta direito, antes que isso aconteça.
fn free_history() {
    if let Some(d) = std::env::var_os("APPDATA") {
        free_lock(&history_lock(&format!(r"{}\Microsoft\Windows\PowerShell\PSReadLine\ConsoleHost_history.txt", d.display())));
    }
}

/// O nome que o PowerShell dá à trava, a partir do arquivo do histórico.
fn history_lock(file: &str) -> String {
    let sum = file.to_lowercase().encode_utf16().flat_map(u16::to_le_bytes).fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    format!("PSReadLineHistoryFile_{sum}")
}

fn free_lock(name: &str) {
    let n = wide(name);
    unsafe {
        // Sem ninguém usando, ela nem existe.
        let Ok(h) = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE, false, PCWSTR(n.as_ptr())) else { return };
        if matches!(WaitForSingleObject(h, 0), WAIT_OBJECT_0 | WAIT_ABANDONED) {
            let _ = ReleaseMutex(h);
        }
        let _ = CloseHandle(h);
    }
}

/// Prende o terminal ao Turbo: se o Turbo cair ou fechar, o Windows encerra o terminal junto. Sem isto, um que acabou de
/// nascer não recebia o aviso e ficava rodando sem janela. O que for aberto de dentro dele (navegador, editor) não entra
/// nessa conta e continua aberto.
fn tie(process: HANDLE) {
    static JOB: OnceLock<isize> = OnceLock::new();
    unsafe {
        let job = *JOB.get_or_init(|| {
            let Ok(j) = CreateJobObjectW(None, None) else { return 0 };
            let mut i = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
            let ok = SetInformationJobObject(j, JobObjectExtendedLimitInformation, (&raw const i).cast(), size_of_val(&i) as u32);
            if ok.is_ok() { j.0 as isize } else { 0 }
        });
        if job != 0 {
            let _ = AssignProcessToJobObject(HANDLE(job as *mut _), process);
        }
    }
}

/// O Turbo está saindo: dá tempo de os terminais fecharem, para nenhum deixar a trava largada.
pub fn farewell() {
    let end = Instant::now() + Duration::from_secs(1);
    while ALIVE.load(Ordering::Acquire) > 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    free_history();
}

fn open_pty(cmd: &str, cwd: &Path, cols: u16, rows: u16) -> Result<(Pty, File, File), String> {
    free_history();
    unsafe {
        let (mut in_r, mut in_w, mut out_r, mut out_w) = (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
        CreatePipe(&mut in_r, &mut in_w, None, 0).map_err(os)?;
        CreatePipe(&mut out_r, &mut out_w, None, 65536).map_err(os)?;
        let input = File::from_raw_handle(in_w.0);
        let output = File::from_raw_handle(out_r.0);
        let con = CreatePseudoConsole(COORD { X: cols as i16, Y: rows as i16 }, in_r, out_w, 0);
        let _ = CloseHandle(in_r);
        let _ = CloseHandle(out_w);
        let con = con.map_err(os)?;

        let mut size = 0;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
        let mut buf = vec![0u64; size / 8 + 1];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr().cast());
        let run = (|| {
            InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
            UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, Some(con.0 as *const _), size_of::<HPCON>(), None, None)?;
            let mut si = STARTUPINFOEXW::default();
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // Sem entradas e saídas herdadas: o programa filho só enxerga este terminal.
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.lpAttributeList = list;
            let mut line = wide(cmd);
            let dir = wide(cwd);
            let env = environment();
            let mut pi = PROCESS_INFORMATION::default();
            CreateProcessW(
                None,
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                Some(env.as_ptr().cast()),
                PCWSTR(dir.as_ptr()),
                &si.StartupInfo,
                &mut pi,
            )?;
            DeleteProcThreadAttributeList(list);
            let _ = CloseHandle(pi.hThread);
            tie(pi.hProcess);
            Ok(pi)
        })();
        match run {
            Ok(pi) => Ok((Pty { con, process: pi.hProcess, pid: pi.dwProcessId }, input, output)),
            Err(e) => {
                std::thread::spawn(move || {
                    // Fechar pode esperar a saída esvaziar; `output` já foi embora com o erro.
                    ClosePseudoConsole(con);
                });
                Err(os(e))
            }
        }
    }
}

unsafe impl Send for Pty {}

// ---- o que é dividido entre a tela e as tarefas de fundo ----

#[derive(Clone)]
struct Ear(Arc<Mutex<Vec<Event>>>);
impl EventListener for Ear {
    fn send_event(&self, e: Event) {
        if let Ok(mut v) = self.0.lock() {
            v.push(e);
        }
    }
}

struct Core {
    grid: Grid<Ear>,
    parser: Processor,
}

#[derive(Default)]
struct News {
    title: Option<String>,
    copy: Option<String>,
    bell: bool,
}

struct Shared {
    core: Mutex<Core>,
    news: Mutex<News>,
    /// Colunas e linhas atuais.
    size: AtomicU32,
    /// Cores de fundo e de letra, para o programa que pergunta se a tela é clara ou escura.
    ground: AtomicU32,
    ink: AtomicU32,
    /// Conta cada vez que saiu algo.
    beat: AtomicU32,
    closed: AtomicBool,
    /// Código de saída mais um; zero: ainda rodando.
    exit: Mutex<Option<u32>>,
}

#[derive(Clone, Copy)]
struct Size {
    cols: usize,
    rows: usize,
}
impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct Term {
    pub id: u64,
    pub shell: Shell,
    pub cwd: PathBuf,
    /// Nome dado pelo usuário.
    pub label: Option<String>,
    title: String,
    /// Tocou o sino e ainda não foi visto.
    pub bell: bool,
    /// Programa rodando dentro (o último visto).
    pub child: Option<String>,
    pub pid: u32,
    pub last_output: Instant,
    beat: u32,
    unseen: bool,
    /// Alguém já escreveu nele. Antes disso, o que aparece é só o terminal ligando.
    used: Cell<bool>,
    shared: Arc<Shared>,
    tx: Sender<Vec<u8>>,
    /// O programa do terminal, para encerrar se ele não sair por bem.
    process: Option<OwnedHandle>,
    con: HPCON,
    cols: usize,
    rows: usize,
    sized_at: Instant,
    selecting: bool,
    /// Último lugar avisado ao programa que pediu os movimentos do mouse.
    reported: Option<(usize, usize)>,
    wheel: f32,
    legible: HashMap<(Color, Color), Color>,
    sc: Scroll,
    /// Colagem de várias linhas esperando o ok.
    held: RefCell<Option<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub text: String,
    /// Endereço de internet; se não, é um arquivo.
    pub web: bool,
    /// O endereço está por trás de outro texto.
    hidden: bool,
    from: Point,
    to: Point,
}

/// O que aconteceu com o mouse e que o programa precisa resolver fora daqui.
pub enum Asked {
    Nothing,
    Focus,
    Menu,
    Open(Link),
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Term {
    pub fn new(id: u64, shell: &Shell, cwd: &Path, cols: usize, rows: usize, t: &Theme) -> Result<Self, String> {
        let (cols, rows) = (cols.clamp(10, 1000), rows.clamp(2, 500));
        let (pty, mut input, mut output) = open_pty(&shell.cmd, cwd, cols as u16, rows as u16)?;
        let events = Arc::new(Mutex::new(Vec::new()));
        let cfg = Config { scrolling_history: HISTORY, ..Default::default() };
        let core = Core { grid: Grid::new(cfg, &Size { cols, rows }, Ear(events.clone())), parser: Processor::new() };
        let shared = Arc::new(Shared {
            core: Mutex::new(core),
            news: Mutex::default(),
            size: AtomicU32::new((cols as u32) << 16 | rows as u32),
            ground: AtomicU32::new(t.paper),
            ink: AtomicU32::new(t.term_fg),
            beat: AtomicU32::new(0),
            closed: AtomicBool::new(false),
            exit: Mutex::new(None),
        });
        let (tx, rx) = channel::<Vec<u8>>();
        let spawn =
            |name: &str, f: Box<dyn FnOnce() + Send>| std::thread::Builder::new().name(name.into()).stack_size(256 << 10).spawn(f).map_err(|e| e.to_string());
        spawn(
            "terminal: escrita",
            Box::new(move || {
                while let Ok(b) = rx.recv() {
                    if input.write_all(&b).is_err() {
                        break;
                    }
                }
            }),
        )?;
        let (sh, back) = (shared.clone(), tx.clone());
        spawn(
            "terminal: leitura",
            Box::new(move || {
                let mut buf = vec![0u8; 65536].into_boxed_slice();
                while let Ok(n) = output.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    {
                        let mut c = lock(&sh.core);
                        let Core { grid, parser } = &mut *c;
                        parser.advance(grid, &buf[..n]);
                        // Limpar uma tela já vazia empurra uma linha em branco para cima, e aí apareceria
                        // uma barra de rolagem sem nada para rolar.
                        let g = grid.grid_mut();
                        if g.history_size() == 1 && g[Line(-1)].is_clear() {
                            g.clear_history();
                            // Junto com essa linha vieram mil de reserva. Terminal parado não precisa de 4 MB.
                            g.truncate();
                        }
                    }
                    let evs = std::mem::take(&mut *lock(&events));
                    for e in evs {
                        answer(e, &sh, &back);
                    }
                    sh.beat.fetch_add(1, Ordering::Release);
                    wake();
                }
            }),
        )?;
        let process = unsafe { OwnedHandle::from_raw_handle(pty.process.0) };
        let twin = process.try_clone().ok();
        let (sh, con) = (shared.clone(), pty.con.0);
        ALIVE.fetch_add(1, Ordering::AcqRel);
        spawn(
            "terminal: fim",
            Box::new(move || unsafe {
                let p = HANDLE(process.as_raw_handle());
                if WaitForSingleObject(p, INFINITE) == WAIT_OBJECT_0 {
                    let mut code = 0;
                    let _ = GetExitCodeProcess(p, &mut code);
                    *lock(&sh.exit) = Some(code);
                }
                drop(process);
                free_history();
                ALIVE.fetch_sub(1, Ordering::AcqRel);
                if !sh.closed.swap(true, Ordering::AcqRel) {
                    ClosePseudoConsole(HPCON(con));
                }
                wake();
            }),
        )?;
        let now = Instant::now();
        Ok(Self {
            id,
            shell: shell.clone(),
            cwd: cwd.to_owned(),
            label: None,
            title: String::new(),
            bell: false,
            child: None,
            pid: pty.pid,
            last_output: now,
            beat: 0,
            unseen: false,
            used: Cell::new(false),
            shared,
            tx,
            process: twin,
            con: pty.con,
            cols,
            rows,
            sized_at: now,
            selecting: false,
            reported: None,
            wheel: 0.0,
            legible: HashMap::new(),
            sc: Scroll::default(),
            held: RefCell::new(None),
        })
    }

    pub fn write(&self, b: impl Into<Vec<u8>>) {
        self.used.set(true);
        let _ = self.tx.send(b.into());
    }

    pub fn exited(&self) -> Option<u32> {
        *lock(&self.shared.exit)
    }

    /// Tem saída nova que ninguém viu?
    pub fn fresh(&self) -> bool {
        self.unseen
    }
    /// Está escrevendo na tela neste momento.
    pub fn working(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_output) < Duration::from_millis(1600) && self.beat > 0
    }

    /// Recolhe título, sino e cópias pedidas pelos programas. Devolve se tocou o sino agora.
    /// `here`: a pessoa está com este terminal à frente. Só assim um programa pode trocar o que ela tem copiado.
    pub fn collect(&mut self, visible: bool, here: bool) -> bool {
        let n = std::mem::take(&mut *lock(&self.shared.news));
        if let Some(t) = n.title {
            self.title = t;
        }
        if let Some(c) = n.copy.filter(|_| here) {
            sys::clipboard_set(&c);
        }
        let beat = self.shared.beat.load(Ordering::Acquire);
        if beat != self.beat {
            self.beat = beat;
            self.last_output = Instant::now();
            self.unseen = self.used.get();
        }
        if visible {
            self.unseen = false;
            self.bell = false;
        } else if n.bell {
            self.bell = true;
        }
        n.bell
    }

    pub fn name(&self) -> String {
        if let Some(l) = &self.label {
            return l.clone();
        }
        let t = self.title.trim();
        let low = t.to_lowercase();
        if t.is_empty() || low.ends_with(".exe") || low.contains("\\system32\\") || low.contains("powershell") {
            return self.child.clone().unwrap_or_else(|| self.shell.name.clone());
        }
        // O Git Bash põe "MINGW64:/d/pasta" na frente do que interessa.
        t.strip_prefix("MINGW64:").map_or(t, |p| p.rsplit('/').next().unwrap_or(p)).to_owned()
    }

    pub fn paste(&self, s: &str) {
        let s = clean_paste(s);
        let mode = *lock(&self.shared.core).grid.mode();
        if knows_paste(mode, &self.shell.cmd, self.child.is_some()) {
            // O programa sabe que é uma colagem e não roda nada antes do Enter.
            self.unscroll();
            self.write(format!("\x1b[200~{s}\x1b[201~"));
            return;
        }
        // Aqui cada quebra de linha vale como um Enter. Uma linha só fica à espera da pessoa.
        let one = s.trim_end_matches('\r');
        if one.contains('\r') && !mode.contains(TermMode::ALT_SCREEN) {
            *self.held.borrow_mut() = Some(s);
            return;
        }
        self.unscroll();
        self.write(one);
    }

    /// Colagem de várias linhas que precisa do ok, se houver.
    pub fn held(&self) -> Option<String> {
        self.held.borrow_mut().take()
    }
    /// A pessoa viu as linhas e quer colar.
    pub fn paste_lines(&self, s: String) {
        self.unscroll();
        // O programa que recebe pode ter acabado de abrir quando ela colou.
        let mode = *lock(&self.shared.core).grid.mode();
        self.write(if knows_paste(mode, &self.shell.cmd, self.child.is_some()) { format!("\x1b[200~{s}\x1b[201~") } else { s });
    }

    pub fn copy(&self) -> bool {
        let mut c = lock(&self.shared.core);
        let Some(s) = c.grid.selection_to_string().filter(|s| !s.is_empty()) else { return false };
        c.grid.selection = None;
        drop(c);
        sys::clipboard_set(s.trim_end_matches('\n'));
        true
    }
    pub fn has_selection(&self) -> bool {
        lock(&self.shared.core).grid.selection.as_ref().is_some_and(|s| !s.is_empty())
    }
    pub fn select_all(&self) {
        let mut c = lock(&self.shared.core);
        let (top, bottom, last) = (c.grid.topmost_line(), c.grid.bottommost_line(), c.grid.last_column());
        let mut s = Selection::new(SelectionType::Simple, Point::new(top, Column(0)), Side::Left);
        s.update(Point::new(bottom, last), Side::Right);
        c.grid.selection = Some(s);
    }

    /// Limpa a tela e o que ficou para trás.
    pub fn clear(&self) {
        lock(&self.shared.core).grid.grid_mut().clear_history();
        self.write(vec![0x0c]);
    }

    fn unscroll(&self) {
        lock(&self.shared.core).grid.scroll_display(Move::Bottom);
    }

    /// Texto que está na tela (para os testes e para achar palavras).
    pub fn screen(&self) -> String {
        let c = lock(&self.shared.core);
        let off = c.grid.grid().display_offset() as i32;
        let last = c.grid.last_column();
        let s = c.grid.bounds_to_string(Point::new(Line(-off), Column(0)), Point::new(Line(self.rows as i32 - 1 - off), last));
        s.trim_end().to_owned()
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        if (cols, rows) == (self.cols, self.rows) || self.shared.closed.load(Ordering::Acquire) {
            return;
        }
        (self.cols, self.rows) = (cols, rows);
        self.sized_at = Instant::now();
        self.shared.size.store((cols as u32) << 16 | rows as u32, Ordering::Release);
        refit(&mut lock(&self.shared.core).grid, Size { cols, rows });
        unsafe {
            let _ = ResizePseudoConsole(self.con, COORD { X: cols as i16, Y: rows as i16 });
        }
    }

    // ---- teclado ----

    /// Consome as teclas do terminal. O que é atalho do programa já foi tirado antes.
    pub fn keys(&mut self, inp: &mut Input) {
        if let Some(k) = inp.key.take() {
            if k.m.only_ctrl() && k.vk == u16::from(b'C') && self.copy() {
                return;
            }
            let (c, s) = (k.m.ctrl, k.m.shift);
            match k.vk {
                _ if c && s && k.vk == u16::from(b'C') => {
                    self.copy();
                    return;
                }
                _ if c && !k.m.alt && k.vk == u16::from(b'V') => return self.paste_clipboard(),
                vk::INSERT if s && !c => return self.paste_clipboard(),
                vk::INSERT if c && !s => {
                    self.copy();
                    return;
                }
                vk::PGUP | vk::PGDN | vk::HOME | vk::END if s && !self.full_screen() => {
                    lock(&self.shared.core).grid.scroll_display(match k.vk {
                        vk::PGUP => Move::PageUp,
                        vk::PGDN => Move::PageDown,
                        vk::HOME => Move::Top,
                        _ => Move::Bottom,
                    });
                    return;
                }
                _ => {}
            }
            let mode = *lock(&self.shared.core).grid.mode();
            if let Some(b) = encode(k, mode) {
                self.typed();
                self.write(b);
            }
        }
        if !inp.text.is_empty() {
            let s = std::mem::take(&mut inp.text);
            self.typed();
            self.write(s);
        }
    }

    fn typed(&self) {
        let mut c = lock(&self.shared.core);
        c.grid.selection = None;
        c.grid.scroll_display(Move::Bottom);
    }

    fn full_screen(&self) -> bool {
        lock(&self.shared.core).grid.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn paste_clipboard(&self) {
        if let Some(s) = sys::clipboard_get() {
            self.paste(&s);
        } else if let Some(p) = sys::clipboard_picture() {
            // Print copiado: vira arquivo e o caminho vai para o terminal, que é o que os agentes sabem abrir.
            self.paste_paths(&[p]);
        }
    }
    /// Caminhos de arquivos, com aspas quando têm espaço.
    pub fn paste_paths(&self, v: &[PathBuf]) {
        let s: Vec<String> = v.iter().map(|p| quoted(&p.display().to_string(), &self.shell.cmd.to_lowercase())).collect();
        self.paste(&s.join(" "));
    }

    // ---- desenho e mouse ----

    /// Medidas de uma letra: largura, altura da linha e linha de apoio.
    pub fn metrics(ui: &Ui, size: f32) -> (i32, i32, i32) {
        let px = size * ui.k;
        let (asc, desc, col) = ui.g.fonts.mono_metrics(px);
        let lh = (px * 4.0 / 3.0).round() as i32;
        let base = ((lh as f32 - asc - desc) / 2.0 + asc).round() as i32;
        (col.round().max(1.0) as i32, lh, base)
    }

    /// Quantas colunas e linhas cabem.
    pub fn fits(ui: &Ui, r: Rect, size: f32) -> (usize, usize) {
        let (cw, lh, _) = Self::metrics(ui, size);
        let area = Self::inner(ui, r);
        (((area.w / cw).max(10)) as usize, ((area.h / lh).max(2)) as usize)
    }
    fn inner(ui: &Ui, r: Rect) -> Rect {
        let p = ui.s(8);
        Rect::new(r.x + p, r.y + ui.s(5), r.w - p - ui.s(12), r.h - ui.s(8))
    }

    pub fn draw(&mut self, ui: &mut Ui, r: Rect, focused: bool, size: f32) -> Asked {
        let (cw, lh, base) = Self::metrics(ui, size);
        let (cols, rows) = Self::fits(ui, r, size);
        if (cols, rows) != (self.cols, self.rows) {
            // Arrastando a divisória: no máximo umas dez mudanças por segundo.
            let due = self.sized_at + Duration::from_millis(90);
            if ui.now >= due || !ui.inp.down[LEFT] {
                self.resize(cols, rows);
            } else {
                ui.wake_at(due);
            }
        }
        let (paper, ink) = (ui.t.paper, ui.t.term_fg);
        if self.shared.ground.swap(paper, Ordering::Relaxed) != paper {
            self.legible.clear();
        }
        self.shared.ink.store(ink, Ordering::Relaxed);
        ui.g.rect(r, paper);
        let area = Self::inner(ui, r);
        ui.g.push_clip(r);
        let asked = self.mouse(ui, r, area, cw, lh);
        let link = if ui.inp.mods.ctrl && ui.over(r) { self.link_under(ui, area, cw, lh) } else { None };
        if let Some(l) = &link {
            ui.cursor = Cursor::Hand;
            if l.hidden {
                // O texto na tela pode dizer uma coisa e o endereço ser outro: mostra para onde vai de verdade.
                ui.tip(Rect::new(ui.inp.mx, ui.inp.my, 1, 1), &l.text, "");
            }
        } else if ui.over(r) {
            ui.cursor = Cursor::Text;
        }
        let px = size * ui.k;
        let shared = self.shared.clone();
        let core = lock(&shared.core);
        let content = core.grid.renderable_content();
        let off = content.display_offset as i32;
        let sel = content.selection;
        let t = ui.t.clone();
        let sel_bg = if focused { t.selection } else { crate::geom::with_alpha(t.selection, alpha_of(t.selection) * 2 / 3) };
        let mut run = Run::default();
        for cell in content.display_iter {
            let row = cell.point.line.0 + off;
            let col = cell.point.column.0 as i32;
            if row < 0 || row >= self.rows as i32 {
                continue;
            }
            let (x, y) = (area.x + col * cw, area.y + row * lh);
            let f = cell.flags;
            if f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let wide_cell = f.contains(Flags::WIDE_CHAR);
            let w = if wide_cell { cw * 2 } else { cw };
            let mut fg = tint(cell.fg, &t, content.colors, f.contains(Flags::DIM));
            let mut bg = ground(cell.bg, &t, content.colors);
            if f.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if bg != paper {
                ui.g.rect(Rect::new(x, y, w, lh), bg);
            }
            let picked = sel.as_ref().is_some_and(|s| s.contains(cell.point));
            if picked {
                ui.g.rect(Rect::new(x, y, w, lh), sel_bg);
            }
            // Mesma cor pedida para a letra e o fundo é jeito de esconder; mesma cor por causa do tema é defeito.
            if f.contains(Flags::HIDDEN) || cell.fg == cell.bg {
                fg = bg;
            } else {
                fg = self.readable(fg, bg);
            }
            let linked = link.as_ref().is_some_and(|l| cell.point >= l.from && cell.point <= l.to);
            if linked {
                fg = t.accent;
            }
            let lines = f.intersects(Flags::ALL_UNDERLINES) || linked || cell.hyperlink().is_some();
            if lines {
                let uc = cell.underline_color().map_or(fg, |c| tint(c, &t, content.colors, false));
                ui.g.rect(Rect::new(x, y + base + ui.s(2), w, ui.s(1).max(1)), uc);
            }
            if f.contains(Flags::STRIKEOUT) {
                ui.g.rect(Rect::new(x, y + lh / 2, w, ui.s(1).max(1)), fg);
            }
            let ch = cell.c;
            let look = Look { fg, bold: f.contains(Flags::BOLD), italic: f.contains(Flags::ITALIC) };
            // Acento separado da letra e o sinal de "quero o desenho colorido" vêm grudados na coluna.
            let glued = cell.zerowidth().unwrap_or_default();
            if (ch.is_ascii_graphic() || ch == ' ') && glued.is_empty() {
                if run.row != row || run.look != look || run.end != col {
                    run.flush(ui, area, cw, lh, base, px);
                    run = Run { row, col, end: col, look, s: run.s };
                }
                run.s.push(ch);
                run.end = col + 1;
            } else if ch != '\0' && !ch.is_control() {
                run.flush(ui, area, cw, lh, base, px);
                if is_box_char(ch) {
                    ui.g.box_char(Rect::new(x, y, cw, lh), ch, fg);
                } else {
                    let mut b = [0u8; 4];
                    let one: &str = ch.encode_utf8(&mut b);
                    if glued.is_empty() {
                        ui.g.mono(x, y + base, cw, px, one, fg, look.bold, look.italic);
                    } else {
                        let all: String = one.chars().chain(glued.iter().copied().filter(|c| !unseen(*c))).collect();
                        ui.g.mono(x, y + base, cw, px, &all, fg, look.bold, look.italic);
                    }
                }
            }
        }
        run.flush(ui, area, cw, lh, base, px);

        // Cursor.
        let cur = content.cursor;
        let row = cur.point.line.0 + off;
        if cur.shape != CursorShape::Hidden && row >= 0 && row < self.rows as i32 && self.exited().is_none() {
            let cell = &core.grid.grid()[cur.point];
            let w = if cell.flags.contains(Flags::WIDE_CHAR) { cw * 2 } else { cw };
            let c = Rect::new(area.x + cur.point.column.0 as i32 * cw, area.y + row * lh, w, lh);
            let color = t.accent;
            let blinking = core.grid.cursor_style().blinking;
            if focused && ui.focused_window {
                ui.caret = Some(c);
                if !blinking || ui.blink() {
                    match cur.shape {
                        CursorShape::Beam => ui.g.rect(Rect { w: ui.s(2).max(1), ..c }, color),
                        CursorShape::Underline => ui.g.rect(Rect::new(c.x, c.bottom() - ui.s(2), c.w, ui.s(2)), color),
                        _ => {
                            ui.g.rect(c, color);
                            if cell.c != ' ' {
                                let mut b = [0u8; 4];
                                let bold = cell.flags.contains(Flags::BOLD);
                                ui.g.mono(c.x, c.y + base, cw, px, cell.c.encode_utf8(&mut b), paper, bold, false);
                            }
                        }
                    }
                }
            } else {
                ui.g.round_border(c, 0, 0, crate::geom::with_alpha(color, 170), ui.s(1).max(1));
            }
        }
        let history = core.grid.grid().history_size();
        drop(core);
        self.bar(ui, r, lh, history, off as usize);
        ui.g.pop_clip();
        asked
    }

    fn bar(&mut self, ui: &mut Ui, r: Rect, lh: i32, history: usize, off: usize) {
        if history == 0 {
            return;
        }
        let content = (history + self.rows) as i32 * lh;
        let view = Rect { h: self.rows as i32 * lh, ..r };
        let at = (history - off.min(history)) as f32 * lh as f32;
        self.sc.jump(at);
        let mut sc = std::mem::take(&mut self.sc);
        ui.scrollbar(self.id << 20 | 7, &mut sc, view, content);
        if (sc.pos - at).abs() > 0.5 {
            let want = history as i32 - (sc.pos / lh as f32).round() as i32;
            lock(&self.shared.core).grid.scroll_display(Move::Delta(want - off as i32));
        }
        self.sc = sc;
    }

    /// Garante que a letra apareça sobre o fundo, mesmo quando o programa escolheu a cor para o tema errado.
    fn readable(&mut self, fg: Color, bg: Color) -> Color {
        if self.legible.len() > 4096 {
            self.legible.clear();
        }
        *self.legible.entry((fg, bg)).or_insert_with(|| {
            if contrast(fg, bg) >= 2.6 {
                return fg;
            }
            let to = if light(bg) > 0.4 { 0xff00_0000 } else { 0xffff_ffff };
            (1..=10).map(|i| mix(fg, to, i * 25)).find(|c| contrast(*c, bg) >= 3.4).unwrap_or(to)
        })
    }

    fn cell_at(&self, ui: &Ui, area: Rect, cw: i32, lh: i32) -> (usize, usize, Side) {
        let dx = (ui.inp.mx - area.x).max(0);
        let col = (dx / cw).min(self.cols as i32 - 1) as usize;
        let row = ((ui.inp.my - area.y).max(0) / lh).min(self.rows as i32 - 1) as usize;
        let side = if dx % cw * 2 >= cw || dx / cw >= self.cols as i32 { Side::Right } else { Side::Left };
        (col, row, side)
    }

    fn mouse(&mut self, ui: &mut Ui, r: Rect, area: Rect, cw: i32, lh: i32) -> Asked {
        let over = ui.over(Rect { w: r.w - ui.s(12), ..r });
        let (col, row, side) = self.cell_at(ui, area, cw, lh);
        let mods = ui.inp.mods;
        let shared = self.shared.clone();
        let mut core = lock(&shared.core);
        let mode = *core.grid.mode();
        let off = core.grid.grid().display_offset() as i32;
        let p = Point::new(Line(row as i32 - off), Column(col));
        let report = mode.intersects(TermMode::MOUSE_MODE) && !mods.shift;

        if over && ui.inp.wheel != 0.0 && !mods.ctrl {
            self.wheel += ui.inp.wheel * 3.0;
            ui.inp.wheel = 0.0;
            let n = self.wheel.trunc() as i32;
            self.wheel -= n as f32;
            if n != 0 {
                if report {
                    let b = if n > 0 { 64 } else { 65 };
                    let one = mouse_code(mode, b, mods, col, row, true);
                    drop(core);
                    self.write(one.repeat(n.unsigned_abs().div_ceil(3) as usize));
                    return Asked::Nothing;
                }
                if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
                    drop(core);
                    let s: &[u8] = if n > 0 { b"\x1bOA" } else { b"\x1bOB" };
                    self.write(s.repeat(n.unsigned_abs() as usize));
                    return Asked::Nothing;
                }
                core.grid.scroll_display(Move::Delta(n));
            }
        }

        if report {
            let mut out = Vec::new();
            for (b, code) in [(LEFT, 0), (MIDDLE, 1), (RIGHT, 2)] {
                if ui.inp.pressed[b] && over {
                    out.extend(mouse_code(mode, code, mods, col, row, true));
                }
                if ui.inp.released[b] && r.contains(ui.inp.press_at[b].0, ui.inp.press_at[b].1) {
                    out.extend(mouse_code(mode, code, mods, col, row, false));
                }
            }
            let held = [LEFT, MIDDLE, RIGHT].into_iter().position(|b| ui.inp.down[b]);
            let moving = mode.contains(TermMode::MOUSE_MOTION) || mode.contains(TermMode::MOUSE_DRAG) && held.is_some();
            if moving && over && self.reported != Some((col, row)) {
                self.reported = Some((col, row));
                out.extend(mouse_code(mode, 32 + held.map_or(3, |h| [0, 1, 2][h]), mods, col, row, true));
            }
            drop(core);
            if !out.is_empty() {
                self.write(out);
            }
            let click = ui.inp.pressed.iter().any(|p| *p) && over;
            return if click { Asked::Focus } else { Asked::Nothing };
        }

        if ui.inp.pressed[LEFT] && over {
            if mods.ctrl {
                drop(core);
                if let Some(l) = self.link_under(ui, area, cw, lh) {
                    return Asked::Open(l);
                }
                return Asked::Focus;
            }
            let ty = match ui.inp.clicks {
                2 => SelectionType::Semantic,
                3.. => SelectionType::Lines,
                _ if mods.alt => SelectionType::Block,
                _ => SelectionType::Simple,
            };
            if mods.shift && core.grid.selection.is_some() {
                if let Some(s) = &mut core.grid.selection {
                    s.update(p, side);
                }
            } else {
                core.grid.selection = Some(Selection::new(ty, p, side));
            }
            self.selecting = true;
            ui.drag = self.id << 20 | 9;
            return Asked::Focus;
        }
        if self.selecting {
            if ui.inp.down[LEFT] {
                if let Some(s) = &mut core.grid.selection {
                    s.update(p, side);
                }
                // Passou da borda: vai rolando.
                let d = if ui.inp.my < area.y { 1 } else { -i32::from(ui.inp.my > area.bottom()) };
                if d != 0 {
                    core.grid.scroll_display(Move::Delta(d));
                    ui.wake_at(ui.now + Duration::from_millis(30));
                }
            } else {
                self.selecting = false;
                if core.grid.selection.as_ref().is_some_and(Selection::is_empty) {
                    core.grid.selection = None;
                }
            }
        }
        if ui.inp.pressed[RIGHT] && over {
            return Asked::Menu;
        }
        Asked::Nothing
    }

    fn link_under(&self, ui: &Ui, area: Rect, cw: i32, lh: i32) -> Option<Link> {
        if !area.contains(ui.inp.mx, ui.inp.my) {
            return None;
        }
        let (col, row, _) = self.cell_at(ui, area, cw, lh);
        let c = lock(&self.shared.core);
        let g = c.grid.grid();
        let p = Point::new(Line(row as i32 - g.display_offset() as i32), Column(col));
        if let Some(h) = g[p].hyperlink() {
            return Some(Link { text: h.uri().to_owned(), web: true, hidden: true, from: p, to: p });
        }
        // Junta as linhas que o terminal quebrou por falta de espaço.
        let last = c.grid.last_column();
        let wraps = |l: Line| g[l][last].flags.contains(Flags::WRAPLINE);
        let (mut a, mut b) = (p.line, p.line);
        while a > c.grid.topmost_line() && p.line - a < Line(8) && wraps(a - 1) {
            a -= 1;
        }
        while b < c.grid.bottommost_line() && b - p.line < Line(8) && wraps(b) {
            b += 1;
        }
        let mut chars: Vec<(char, Point)> = Vec::new();
        for l in a.0..=b.0 {
            for i in 0..=last.0 {
                let q = Point::new(Line(l), Column(i));
                if !g[q].flags.contains(Flags::WIDE_CHAR_SPACER) {
                    chars.push((g[q].c, q));
                }
            }
        }
        let at = chars.iter().position(|c| c.1 == p)?;
        let (from, to, text, web) = find_link(&chars.iter().map(|c| c.0).collect::<Vec<_>>(), at)?;
        Some(Link { text, web, hidden: false, from: chars[from].1, to: chars[to].1 })
    }
}

/// Muda o tamanho do mesmo jeito que o Windows.
///
/// A cada mudança ele escreve a tela inteira de novo, a partir da primeira linha, e não sabe do que já rolou
/// para cima. O motor do Alacritty se guia pela última linha: sem este acerto, esticar a janela apagava um
/// pedaço do histórico e encolher repetia linhas.
fn refit(g: &mut Grid<Ear>, to: Size) {
    // Programa de tela cheia por cima: o texto do terminal está guardado atrás e também precisa do acerto.
    let front = g.mode().contains(TermMode::ALT_SCREEN).then(|| g.grid().clone());
    if front.is_some() {
        g.swap_alt();
    }
    let wraps = |g: &Grid<Ear>, l: Line| g.grid()[l][g.last_column()].flags.contains(Flags::WRAPLINE);
    let (had, last) = (g.screen_lines(), g.last_column());
    let sel = g.selection.take().filter(|_| to.cols == last.0 + 1);
    if g.topmost_line() < Line(0) {
        g.grid_mut()[Line(-1)][last].flags.remove(Flags::WRAPLINE);
    }
    let (need, cursor) = measure(g, to.cols);
    let out = need.saturating_sub(to.rows).min(cursor) as i32;
    let above = (0..g.grid().cursor.point.line.0).filter(|l| !wraps(g, Line(*l))).count();
    g.resize(to);

    // Onde foi parar a primeira linha da tela.
    let top = g.topmost_line();
    let start = |g: &Grid<Ear>, mut l: Line| {
        while l > top && wraps(g, l - 1) {
            l -= 1;
        }
        l
    };
    let mut at = start(g, g.grid().cursor.point.line);
    for _ in 0..above {
        if at > top {
            at = start(g, at - 1);
        }
    }
    let up = at.0 + out;
    let grid = g.grid_mut();
    let template = std::mem::take(&mut grid.cursor.template);
    if up > 0 {
        grid.scroll_up(&(Line(0)..Line(to.rows as i32)), up as usize);
        for c in [&mut grid.cursor, &mut grid.saved_cursor] {
            c.point.line = (c.point.line - up).max(Line(0));
        }
    } else if up < 0 {
        // Crescer traz linhas do histórico para cima; encolher depois tira as vazias de baixo.
        grid.resize(true, to.rows + up.unsigned_abs() as usize, to.cols);
        grid.resize(true, to.rows, to.cols);
    }
    grid.cursor.template = template;

    if let Some(mut f) = front {
        f.resize(false, to.rows, to.cols);
        g.swap_alt();
        *g.grid_mut() = f;
    } else {
        g.selection = sel.and_then(|s| s.rotate(g, &(Line(0)..Line(had.max(to.rows) as i32)), out));
    }
}

/// Quantas linhas o texto da tela ocupa com outra largura, e em qual delas o cursor fica.
fn measure(g: &Grid<Ear>, cols: usize) -> (usize, usize) {
    let (grid, last) = (g.grid(), g.last_column());
    let cur = grid.cursor.point;
    let filled = |l: Line| (0..=last.0).rev().find(|c| !matches!(grid[l][Column(*c)].c, ' ' | '\t' | '\0')).map_or(0, |c| c + 1);
    let used = (0..g.screen_lines() as i32).rev().find(|l| filled(Line(*l)) > 0).unwrap_or(0).max(cur.line.0);
    let (mut x, mut y, mut cursor) = (0, 0, 0);
    for l in (0..=used).map(Line) {
        let wraps = l.0 < used && grid[l][last].flags.contains(Flags::WRAPLINE);
        let mut n = if wraps { last.0 + 1 } else { filled(l) };
        if l == cur.line {
            n = n.max(cur.column.0 + 1);
        }
        for c in (0..n).map(Column) {
            let f = grid[l][c].flags;
            if !f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                let w = if f.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
                if x + w > cols {
                    (x, y) = (0, y + 1);
                }
                x += w;
            }
            if l == cur.line && c <= cur.column {
                cursor = y;
            }
        }
        if !wraps {
            (x, y) = (0, y + 1);
        }
    }
    (y, cursor)
}

impl Drop for Term {
    fn drop(&mut self) {
        if !self.shared.closed.swap(true, Ordering::AcqRel) {
            let (con, process) = (self.con.0, self.process.take());
            // Fechar espera os programas de dentro saírem; não pode segurar a tela.
            std::thread::spawn(move || unsafe {
                ClosePseudoConsole(HPCON(con));
                // O Windows dá cinco segundos para eles se despedirem. Quem nem soube do aviso termina aqui.
                if let Some(p) = process
                    && WaitForSingleObject(HANDLE(p.as_raw_handle()), 6000) != WAIT_OBJECT_0
                {
                    let _ = TerminateProcess(HANDLE(p.as_raw_handle()), 1);
                }
            });
        }
    }
}

fn answer(e: Event, sh: &Shared, tx: &Sender<Vec<u8>>) {
    match e {
        Event::PtyWrite(s) => {
            let _ = tx.send(s.into_bytes());
        }
        Event::Title(t) => lock(&sh.news).title = Some(t),
        Event::ResetTitle => lock(&sh.news).title = Some(String::new()),
        Event::ClipboardStore(_, s) => lock(&sh.news).copy = Some(s),
        Event::Bell => lock(&sh.news).bell = true,
        Event::ColorRequest(i, f) => {
            let c = if i == NamedColor::Background as usize { &sh.ground } else { &sh.ink }.load(Ordering::Relaxed);
            let _ = tx.send(f(Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }).into_bytes());
        }
        Event::TextAreaSizeRequest(f) => {
            let s = sh.size.load(Ordering::Relaxed);
            let w = WindowSize { num_cols: (s >> 16) as u16, num_lines: s as u16, cell_width: 9, cell_height: 20 };
            let _ = tx.send(f(w).into_bytes());
        }
        _ => {}
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
struct Look {
    fg: Color,
    bold: bool,
    italic: bool,
}

/// Letras seguidas com a mesma aparência viram um desenho só.
#[derive(Default)]
struct Run {
    row: i32,
    col: i32,
    end: i32,
    look: Look,
    s: String,
}
impl Run {
    fn flush(&mut self, ui: &mut Ui, area: Rect, cw: i32, lh: i32, base: i32, px: f32) {
        if !self.s.is_empty() {
            let (x, y) = (area.x + self.col * cw, area.y + self.row * lh + base);
            ui.g.mono(x, y, cw, px, &self.s, self.look.fg, self.look.bold, self.look.italic);
            self.s.clear();
        }
        self.end = -1;
    }
}

fn tint(c: Tint, t: &Theme, set: &alacritty_terminal::term::color::Colors, dim: bool) -> Color {
    let rgb = |r: Rgb| 0xff00_0000 | u32::from(r.r) << 16 | u32::from(r.g) << 8 | u32::from(r.b);
    let out = match c {
        Tint::Spec(r) => rgb(r),
        Tint::Indexed(i) => set[i as usize].map_or_else(|| indexed(i, t), rgb),
        Tint::Named(n) => {
            let i = n as usize;
            match set[i] {
                Some(r) => rgb(r),
                None if i < 16 => t.ansi[i],
                None => match n {
                    NamedColor::Background => t.paper,
                    NamedColor::BrightForeground => t.term_bright,
                    NamedColor::Cursor => t.accent,
                    NamedColor::DimForeground => mix(t.paper, t.term_fg, 165),
                    _ if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
                        mix(t.paper, t.ansi[i - NamedColor::DimBlack as usize], 165)
                    }
                    _ => t.term_fg,
                },
            }
        }
    };
    if dim { mix(t.paper, out, 165) } else { out }
}

/// Cor de fundo: igual à das letras, menos os brancos, que no tema claro trocam de papel.
fn ground(c: Tint, t: &Theme, set: &alacritty_terminal::term::color::Colors) -> Color {
    let i = match c {
        Tint::Named(n) => n as usize,
        Tint::Indexed(i) => i as usize,
        Tint::Spec(_) => usize::MAX,
    };
    match i {
        7 if set[7].is_none() => t.ansi_white[0],
        15 if set[15].is_none() => t.ansi_white[1],
        _ => tint(c, t, set, false),
    }
}

fn indexed(i: u8, t: &Theme) -> Color {
    match i {
        0..16 => t.ansi[i as usize],
        16..232 => {
            let i = u32::from(i) - 16;
            let v = |n: u32| if n == 0 { 0 } else { 55 + n * 40 };
            0xff00_0000 | v(i / 36) << 16 | v(i / 6 % 6) << 8 | v(i % 6)
        }
        _ => {
            let v = 8 + (u32::from(i) - 232) * 10;
            0xff00_0000 | v << 16 | v << 8 | v
        }
    }
}

fn light(c: Color) -> f32 {
    let f = |v: u32| {
        let v = (v & 0xff) as f32 / 255.0;
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c >> 16) + 0.7152 * f(c >> 8) + 0.0722 * f(c)
}
fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (light(over(0xff00_0000, a)), light(over(0xff00_0000, b)));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Tecla especial -> o que o programa de linha de comando espera receber.
pub fn encode(k: Key, mode: TermMode) -> Option<Vec<u8>> {
    let Mods { ctrl, shift, alt } = k.m;
    let m = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let app = mode.contains(TermMode::APP_CURSOR);
    let letter = |c: char| {
        Some(if m > 1 {
            format!("\x1b[1;{m}{c}")
        } else if app {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        })
    };
    let tilde = |n: u8| Some(if m > 1 { format!("\x1b[{n};{m}~") } else { format!("\x1b[{n}~") });
    let esc = if alt { "\x1b" } else { "" };
    let s = match k.vk {
        // Shift+Enter e Ctrl+Enter quebram a linha sem enviar, nos programas que aceitam.
        vk::ENTER if shift || ctrl || alt => Some("\x1b\r".into()),
        vk::ENTER => Some("\r".into()),
        vk::BACK if ctrl => Some("\x17".into()),
        vk::BACK => Some(format!("{esc}\x7f")),
        vk::TAB if shift => Some("\x1b[Z".into()),
        vk::TAB if !ctrl => Some(format!("{esc}\t")),
        vk::ESC => Some(format!("{esc}\x1b")),
        vk::SPACE if ctrl => Some("\0".into()),
        vk::UP => letter('A'),
        vk::DOWN => letter('B'),
        vk::RIGHT => letter('C'),
        vk::LEFT => letter('D'),
        vk::HOME => letter('H'),
        vk::END => letter('F'),
        vk::INSERT => tilde(2),
        vk::DELETE => tilde(3),
        vk::PGUP => tilde(5),
        vk::PGDN => tilde(6),
        0x70..=0x73 => {
            let c = (b'P' + (k.vk - 0x70) as u8) as char;
            Some(if m > 1 { format!("\x1b[1;{m}{c}") } else { format!("\x1bO{c}") })
        }
        0x74..=0x7b => tilde([15, 17, 18, 19, 20, 21, 23, 24][(k.vk - 0x74) as usize]),
        0x41..=0x5a if ctrl => Some(format!("{esc}{}", (k.vk as u8 - 0x40) as char)),
        0x41..=0x5a if alt => {
            let c = k.vk as u8 as char;
            Some(format!("\x1b{}", if shift { c } else { c.to_ascii_lowercase() }))
        }
        0x30..=0x39 if alt && !ctrl => Some(format!("\x1b{}", k.vk as u8 as char)),
        vk::SLASH if ctrl => Some("\x1f".into()),
        0xdb if ctrl => Some("\x1b".into()),
        0xdc if ctrl => Some("\x1c".into()),
        0xdd if ctrl => Some("\x1d".into()),
        _ => None,
    };
    s.map(String::into_bytes)
}

fn mouse_code(mode: TermMode, button: u8, m: Mods, col: usize, row: usize, down: bool) -> Vec<u8> {
    let b = button + 4 * u8::from(m.shift) + 8 * u8::from(m.alt) + 16 * u8::from(m.ctrl);
    if mode.contains(TermMode::SGR_MOUSE) {
        return format!("\x1b[<{b};{};{}{}", col + 1, row + 1, if down { 'M' } else { 'm' }).into_bytes();
    }
    let b = if down { b } else { b | 3 };
    let at = |v: usize| (v + 33).min(255) as u8;
    vec![0x1b, b'[', b'M', 32 + b, at(col), at(row)]
}

/// Procura um endereço ou um arquivo em volta da posição `at`. Devolve começo, fim, texto e se é da internet.
fn find_link(line: &[char], at: usize) -> Option<(usize, usize, String, bool)> {
    let stop = |c: char| c.is_whitespace() || c == '\0' || "\"'`<>|│┃║".contains(c);
    if stop(*line.get(at)?) {
        return None;
    }
    let mut a = at;
    while a > 0 && !stop(line[a - 1]) {
        a -= 1;
    }
    let mut b = at;
    while b + 1 < line.len() && !stop(line[b + 1]) {
        b += 1;
    }
    let word: String = line[a..=b].iter().collect();
    // O endereço pode vir grudado em outra coisa: "(https://...)", "url=https://...".
    if let Some(i) = ["https://", "http://"].iter().filter_map(|p| word.find(p)).min() {
        a += word[..i].chars().count();
        let mut w: Vec<char> = word[i..].chars().collect();
        while let Some(&c) = w.last() {
            let open = match c {
                ')' => '(',
                ']' => '[',
                '}' => '{',
                '.' | ',' | ';' | ':' | '!' | '?' | '*' | '…' => {
                    w.pop();
                    continue;
                }
                _ => break,
            };
            // Parêntese só fica se abriu dentro do próprio endereço.
            if w.iter().filter(|x| **x == c).count() > w.iter().filter(|x| **x == open).count() {
                w.pop();
            } else {
                break;
            }
        }
        let b = a + w.len() - 1;
        return (at >= a && at <= b).then(|| (a, b, w.into_iter().collect(), true));
    }
    while a < b && "([{,;*".contains(line[a]) {
        a += 1;
    }
    while b > a && ")]},;.*:".contains(line[b]) {
        b -= 1;
    }
    if at < a || at > b {
        return None;
    }
    let word: String = line[a..=b].iter().collect();
    let path = word.split(':').next().filter(|p| p.len() > 1).map_or_else(|| word.clone(), str::to_owned);
    let ext = path.rsplit(['/', '\\']).next().and_then(|n| n.rsplit_once('.')).map_or("", |e| e.1);
    let ok = word.contains(['/', '\\']) || (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric());
    (ok && word.chars().any(char::is_alphabetic)).then_some((a, b, word, false))
}

/// "src/app.rs:12:4" -> (caminho, linha, coluna). Entende também "C:\x.rs(12,4)".
pub fn split_place(s: &str) -> (String, Option<usize>, Option<usize>) {
    let s = s.strip_prefix("file:///").unwrap_or(s);
    if let Some((p, r)) = s.rsplit_once('(')
        && let Some(r) = r.strip_suffix(')')
        && r.starts_with(|c: char| c.is_ascii_digit())
    {
        let mut n = r.split(',').map(|n| n.trim().parse().ok());
        return (p.to_owned(), n.next().flatten(), n.next().flatten());
    }
    let mut nums = Vec::new();
    let mut rest = s;
    while let Some((p, n)) = rest.rsplit_once(':') {
        match n.parse::<usize>() {
            Ok(v) if nums.len() < 2 && p.len() > 1 => {
                nums.insert(0, v);
                rest = p;
            }
            _ => break,
        }
    }
    (rest.to_owned(), nums.first().copied(), nums.get(1).copied())
}

/// Que programa está rodando dentro de cada terminal. Recebe os números dos processos dos terminais.
pub fn running(pids: &[u32]) -> HashMap<u32, String> {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    let mut all: HashMap<u32, Vec<(u32, String)>> = HashMap::new();
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return HashMap::new() };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(h, &mut e).is_ok();
        while ok {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..n]);
            all.entry(e.th32ParentProcessID).or_default().push((e.th32ProcessID, name));
            ok = Process32NextW(h, &mut e).is_ok();
        }
        let _ = CloseHandle(h);
    }
    let mut out = HashMap::new();
    for &pid in pids {
        // Desce até o programa que interessa: "npm" abre um cmd, que abre o node.
        let mut at = pid;
        let mut name = None;
        for _ in 0..6 {
            let Some(kids) = all.get(&at) else { break };
            let Some((id, n)) = kids.iter().rfind(|k| !k.1.eq_ignore_ascii_case("conhost.exe") && k.0 != at) else { break };
            let low = n.to_lowercase();
            let short = low.strip_suffix(".exe").unwrap_or(&low).to_owned();
            if name.is_none() || matches!(name.as_deref(), Some("cmd" | "bash" | "sh" | "winpty-agent")) {
                name = Some(short);
            }
            at = *id;
        }
        if let Some(n) = name {
            out.insert(pid, n);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(v: u16, ctrl: bool, shift: bool, alt: bool) -> Key {
        Key { vk: v, m: Mods { ctrl, shift, alt } }
    }

    /// O número veio do próprio PowerShell, perguntado sobre este mesmo caminho.
    #[test]
    fn colagem_so_vai_direto_para_quem_sabe_o_que_ela_e() {
        let on = TermMode::BRACKETED_PASTE | TermMode::SHOW_CURSOR;
        for s in [r"C:\Windows\System32\cmd.exe", r#""C:\...\PowerShell.exe" -NoLogo"#, "pwsh.exe"] {
            assert!(!knows_paste(on, s, false), "{s} parado");
            assert!(knows_paste(on, s, true), "um programa aberto dentro de {s}");
        }
        assert!(knows_paste(on, r#""C:\Program Files\Git\bin\bash.exe" -li"#, false));
        assert!(!knows_paste(TermMode::SHOW_CURSOR, "bash.exe", true));
    }

    #[test]
    fn nome_da_trava_do_historico() {
        assert_eq!(history_lock(r"C:\Users\CONCEIÇÃO\Hist.txt"), "PSReadLineHistoryFile_166602164");
    }

    /// Um terminal encerrado no meio larga a trava. Quem vem depois precisa achar tudo normal.
    #[test]
    fn solta_a_trava_que_ficou_largada() {
        let name = format!("turbo-teste-trava-{}", std::process::id());
        // Cada volta é um fio novo, como se fosse outro programa. "keep" termina sem soltar.
        let take = |keep: bool| {
            let n = wide(&name);
            std::thread::spawn(move || unsafe {
                let h = CreateMutexW(None, false, PCWSTR(n.as_ptr())).unwrap();
                let r = WaitForSingleObject(h, 0);
                if !keep {
                    let _ = ReleaseMutex(h);
                    let _ = CloseHandle(h);
                }
                r
            })
            .join()
            .unwrap()
        };
        free_lock(&name);
        assert_eq!(take(true), WAIT_OBJECT_0);
        assert_eq!(take(true), WAIT_ABANDONED, "sem ninguém cuidando, o próximo recebe a trava estragada");
        free_lock(&name);
        assert_eq!(take(false), WAIT_OBJECT_0);
    }

    #[test]
    fn teclas_viram_os_codigos_certos() {
        let n = TermMode::empty();
        let e = |k, m| String::from_utf8(encode(k, m).unwrap()).unwrap();
        assert_eq!(e(key(vk::UP, false, false, false), n), "\x1b[A");
        assert_eq!(e(key(vk::UP, false, false, false), TermMode::APP_CURSOR), "\x1bOA");
        assert_eq!(e(key(vk::LEFT, true, false, false), n), "\x1b[1;5D");
        assert_eq!(e(key(vk::ENTER, false, false, false), n), "\r");
        assert_eq!(e(key(vk::ENTER, false, true, false), n), "\x1b\r");
        assert_eq!(e(key(u16::from(b'C'), true, false, false), n), "\x03");
        assert_eq!(e(key(vk::DELETE, false, false, false), n), "\x1b[3~");
        assert_eq!(e(key(0x74, false, false, false), n), "\x1b[15~");
        assert_eq!(e(key(vk::TAB, false, true, false), n), "\x1b[Z");
        assert!(encode(key(u16::from(b'A'), false, false, false), n).is_none(), "letra comum vem como texto");
    }

    #[test]
    fn nome_de_arquivo_nao_escapa_das_aspas() {
        let (ps, cmd, bash) = (r"c:\windows\system32\windowspowershell\v1.0\powershell.exe -nologo", r"c:\windows\system32\cmd.exe", r"c:\git\bin\bash.exe -l");
        for s in [ps, cmd] {
            assert_eq!(quoted(r"D:\pasta\ação-1.txt", s), r"D:\pasta\ação-1.txt", "sem nada especial, sem aspas");
        }
        assert_eq!(quoted(r"D:\a b\$(calc) & c.txt", ps), r"'D:\a b\$(calc) & c.txt'");
        assert_eq!(quoted("D:\\a”;calc;“.txt", ps), "'D:\\a”;calc;“.txt'");
        assert_eq!(quoted("D:\\a’;calc;'b.txt", ps), "'D:\\a’’;calc;''b.txt'");
        assert_eq!(quoted(r"D:\a & calc.txt", cmd), "\"D:\\a & calc.txt\"");
        assert_eq!(quoted(r"D:\a'$(calc)'.txt", bash), r"'D:\a'\''$(calc)'\''.txt'");
    }

    /// Pergunta a cada terminal de verdade o que ele entendeu.
    #[test]
    fn terminais_leem_o_nome_inteiro() {
        let name = "a ’;echo x;‘ ” $(echo y) & 'z' %OS% `t.txt";
        let ps = sys::system(r"WindowsPowerShell\v1.0\powershell.exe");
        // Pela entrada, como quem digita. Os códigos evitam depender da página de letras do console.
        let line = format!("[string]::Join(',', ({} | % {{ $_.ToCharArray() | % {{ [int]$_ }} }}))", quoted(name, "powershell.exe"));
        let wide: Vec<u8> = line.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let o = sys::command(&ps).args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &base64(&wide)]).output().unwrap();
        let want = name.encode_utf16().map(|c| c.to_string()).collect::<Vec<_>>().join(",");
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), want);
    }

    fn base64(b: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in b.chunks(3) {
            let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            for i in 0..4 {
                out.push(if i > c.len() { '=' } else { A[(n >> (18 - 6 * i)) as usize & 63] as char });
            }
        }
        out
    }

    #[test]
    fn acha_enderecos_e_arquivos() {
        let f = |s: &str, at: usize| find_link(&s.chars().collect::<Vec<_>>(), at).map(|l| (l.2, l.3));
        assert_eq!(f("abra (http://localhost:5173/x) agora", 10), Some(("http://localhost:5173/x".into(), true)));
        assert_eq!(f("veja https://a.com/b_(c).", 8), Some(("https://a.com/b_(c)".into(), true)));
        assert_eq!(f("erro em src/app.rs:12:4: tipo", 12), Some(("src/app.rs:12:4".into(), false)));
        assert_eq!(f("uma frase comum", 5), None);
        assert_eq!(split_place("src/app.rs:12:4"), ("src/app.rs".into(), Some(12), Some(4)));
        assert_eq!(split_place(r"C:\a\b.ts(7,3)"), (r"C:\a\b.ts".into(), Some(7), Some(3)));
        assert_eq!(split_place(r"C:\a\b.ts"), (r"C:\a\b.ts".into(), None, None));
    }

    /// Abre um terminal de verdade, escreve nele e lê a resposta.
    #[test]
    fn terminal_de_verdade_responde() {
        let t = Theme::new(true);
        let sh = Shell { name: "cmd".into(), cmd: "cmd.exe /q".into() };
        let mut term = Term::new(1, &sh, &std::env::temp_dir(), 100, 30, &t).expect("abriu");
        term.write("echo tur^bo & echo %TERM_PROGRAM%-%COLORTERM%\r");
        assert!(until(|| term.screen().contains("Turbo-truecolor")), "tela: {}", term.screen());
        assert!(term.screen().contains("turbo"));
        assert_eq!(lock(&term.shared.core).grid.grid().history_size(), 0, "nada para rolar ainda");
        term.resize(60, 20);
        term.write("exit 3\r");
        until(|| term.exited().is_some());
        assert_eq!(term.exited(), Some(3));
    }

    /// O texto inteiro do terminal: o que rolou para cima e o que está na tela.
    fn everything(term: &Term) -> String {
        let c = lock(&term.shared.core);
        let (a, b, l) = (c.grid.topmost_line(), c.grid.bottommost_line(), c.grid.last_column());
        c.grid.bounds_to_string(Point::new(a, Column(0)), Point::new(b, l))
    }

    /// Espera acontecer, por até 15 segundos.
    fn until(ok: impl Fn() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(15);
        while !ok() {
            if Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// Espera o terminal parar de escrever.
    fn settle(term: &Term) {
        let (mut last, mut calm) = (u32::MAX, 0);
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(60));
            let n = term.shared.beat.load(Ordering::Acquire);
            calm = if n == last { calm + 1 } else { 0 };
            if calm == 2 {
                return;
            }
            last = n;
        }
    }

    /// Esticar e encolher a janela não pode sumir com linha nem repetir.
    #[test]
    fn mudar_de_tamanho_nao_perde_nem_repete() {
        let t = Theme::new(true);
        let sh = Shell { name: "cmd".into(), cmd: "cmd.exe /q /v:on /k prompt $g".into() };
        let mut term = Term::new(1, &sh, &std::env::temp_dir(), 100, 30, &t).expect("abriu");
        settle(&term);
        let check = |term: &Term, upto: usize, what: &str| {
            let want: Vec<String> = (1..=upto).map(|i| format!("{i:02}")).collect();
            // Computador ocupado pode parar no meio da escrita: só é defeito se continuar errado.
            let end = Instant::now() + Duration::from_secs(8);
            loop {
                settle(term);
                let s = everything(term);
                let got: Vec<&str> = s.lines().filter(|l| l.starts_with("linha ")).map(|l| &l[6..8]).collect();
                let whole = s.matches("fim").count() == upto + s.matches("fim)").count();
                if got == want && whole {
                    break;
                }
                assert!(Instant::now() < end, "{what}: ficou {got:?}, linhas inteiras: {whole}\n{s}");
            }
        };
        let print = |term: &Term, a: usize, b: usize| {
            let text = "abcdefghij ".repeat(6);
            term.write(format!("for /l %i in ({},1,{}) do @(set n=%i& echo linha !n:~1! {text}fim)\r", 100 + a, 100 + b));
        };
        print(&term, 1, 10);
        check(&term, 10, "poucas linhas");
        for (c, r) in [(60, 30), (100, 30), (50, 30), (50, 12), (100, 30), (130, 45), (100, 30)] {
            term.resize(c, r);
            check(&term, 10, &format!("poucas linhas em {c} x {r}"));
        }
        print(&term, 11, 60);
        check(&term, 60, "muitas linhas");
        for (c, r) in [(100, 20), (100, 30), (60, 30), (100, 30), (120, 40), (50, 12), (100, 30), (33, 30), (100, 60)] {
            term.resize(c, r);
            check(&term, 60, &format!("muitas linhas em {c} x {r}"));
        }
        // Tamanhos quaisquer, sempre os mesmos a cada vez que o teste roda.
        let mut seed = 7u32;
        let mut any = |a: usize, b: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            a + (seed >> 16) as usize % (b - a)
        };
        for _ in 0..12 {
            let (c, r) = (any(30, 150), any(8, 60));
            term.resize(c, r);
            check(&term, 60, &format!("tamanho qualquer {c} x {r}"));
        }

        // Um programa de tela cheia aberto na hora de mudar o tamanho.
        let dir = std::env::temp_dir().join(format!("turbo-tela-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("abre.txt"), "\x1b[?1049h\x1b[2J\x1b[Hprograma de tela cheia").unwrap();
        std::fs::write(dir.join("fecha.txt"), "\x1b[?1049l").unwrap();
        for (c, r) in [(60, 40), (140, 25), (100, 30)] {
            term.write(format!("type {}\r", dir.join("abre.txt").display()));
            let on = |t: &Term| t.full_screen() && t.screen().contains("programa de tela cheia");
            assert!(until(|| on(&term)), "{}", term.screen());
            term.resize(c, r);
            settle(&term);
            assert!(until(|| on(&term)), "em {c} x {r}: {}", term.screen());
            term.write(format!("type {}\r", dir.join("fecha.txt").display()));
            assert!(until(|| !term.full_screen()));
            check(&term, 60, &format!("depois da tela cheia em {c} x {r}"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cores_de_256() {
        let t = Theme::new(true);
        assert_eq!(indexed(196, &t), 0xffff_0000);
        assert_eq!(indexed(255, &t), 0xffee_eeee);
        assert_eq!(indexed(1, &t), t.ansi[1]);
    }
}
