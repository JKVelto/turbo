//! Conversa com o Windows: área de transferência, lixeira, escolher pasta, abrir no navegador, imagens.

use crate::gfx::Picture;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, Result, w};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// Liga os serviços do Windows nesta linha de execução enquanto a variável existir.
pub struct Com(bool);
impl Com {
    pub fn new() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok())
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Junta a letra com o acento que veio separado: "a" e til viram "ã".
pub fn join_accent(c: char, mark: char) -> Option<char> {
    use windows::Win32::Globalization::{NormalizationC, NormalizeString};
    let src: Vec<u16> = [c, mark].iter().collect::<String>().encode_utf16().collect();
    let mut out = [0u16; 8];
    let n = unsafe { NormalizeString(NormalizationC, &src, Some(&mut out)) };
    let s = String::from_utf16(out.get(..usize::try_from(n).ok()?)?).ok()?;
    let mut it = s.chars();
    it.next().filter(|_| it.next().is_none())
}

/// Quem abriu o Turbo pode ter desligado o Ctrl+C, e os programas do terminal herdariam isso.
pub fn allow_ctrl_c() {
    let _ = unsafe { windows::Win32::System::Console::SetConsoleCtrlHandler(None, false) };
}

/// Processo filho sem janela preta piscando.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut c = Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

// ---- só rodar o programa verdadeiro ----
//
// Pelo nome curto, o Windows procura primeiro ao lado do Turbo e na pasta em que ele foi aberto. Um "git.exe" ou um
// "powershell.exe" deixado numa pasta recebida rodaria no lugar do verdadeiro. Por isso, sempre o caminho inteiro.

/// Bibliotecas do Windows só da pasta do Windows, nunca as que estiverem ao lado do programa ou na pasta atual.
pub fn only_system_dlls() {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories, SetDllDirectoryW};
    unsafe {
        let _ = SetDllDirectoryW(w!(""));
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
}

/// Programa que vem com o Windows.
pub fn system(exe: &str) -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let mut b = [0u16; 512];
        let n = unsafe { windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut b)) } as usize;
        if n == 0 || n > b.len() { PathBuf::from(r"C:\Windows\System32") } else { PathBuf::from(OsString::from_wide(&b[..n])) }
    })
    .join(exe)
}

/// Procura na lista de pastas do Windows (PATH). Pasta que depende de onde se está não vale.
pub fn in_path(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join(exe)).find(|p| p.is_file())
}

/// Programa instalado por fora: na lista do Windows ou no lugar de costume. Assim, o que acabou de ser instalado já vale.
pub fn installed(exe: &str, usual: &str) -> Option<PathBuf> {
    in_path(exe).or_else(|| {
        ["ProgramFiles", "LOCALAPPDATA"]
            .iter()
            .filter_map(std::env::var_os)
            .flat_map(|b| [PathBuf::from(&b).join(usual), PathBuf::from(&b).join("Programs").join(usual)])
            .find(|p| p.is_file())
    })
}

pub fn gh() -> Option<PathBuf> {
    installed("gh.exe", r"GitHub CLI\gh.exe")
}

#[derive(Clone)]
struct Git {
    exe: PathBuf,
    /// Lista de pastas para os programas que o próprio git chama (ssh, login).
    path: Option<OsString>,
}

/// O git instalado. O que fica na lista do Windows é um atalho que abre outro processo; indo direto ao verdadeiro,
/// cada consulta sai um terço mais rápida.
fn find_git() -> Option<Git> {
    let exe = installed("git.exe", r"Git\cmd\git.exe")?;
    let root = exe.parent().and_then(Path::parent);
    let real: Vec<PathBuf> = root
        .into_iter()
        .flat_map(|r| ["ucrt64", "clangarm64", "mingw64", "mingw32"].map(|k| r.join(k)))
        .filter(|d| d.join(r"bin\git.exe").is_file() && d.join(r"libexec\git-core").is_dir())
        .collect();
    let ([d], Some(root)) = (&real[..], root) else { return Some(Git { exe, path: None }) };
    let old = std::env::var_os("PATH").unwrap_or_default();
    let list = [d.join("bin"), root.join(r"usr\bin")].into_iter().chain(std::env::split_paths(&old).filter(|p| p.is_absolute()));
    match std::env::join_paths(list) {
        Ok(p) => Some(Git { exe: d.join(r"bin\git.exe"), path: Some(p) }),
        Err(_) => Some(Git { exe, path: None }),
    }
}

/// Comando do git, ou nada se ele não está instalado.
pub fn git() -> Option<Command> {
    static GIT: Mutex<Option<Git>> = Mutex::new(None);
    let mut g = GIT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Só guarda quando acha: instalar o git com o Turbo aberto tem que bastar.
    if g.as_ref().is_none_or(|g| !g.exe.is_file()) {
        *g = find_git();
    }
    let g = g.clone()?;
    let mut c = command(g.exe);
    if let Some(p) = g.path {
        c.env("PATH", p);
    }
    Some(c)
}

/// Espera um processo terminar.
pub fn wait_exit(pid: u32, ms: u32) {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, ms);
            let _ = CloseHandle(h);
        }
    }
}

/// SHA-256 feito pelo próprio Windows.
pub fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut out = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) }.is_ok().then_some(out)
}

pub fn hex(b: &[u8]) -> String {
    use std::fmt::Write;
    b.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Abrir este arquivo pelo Windows roda alguma coisa? Vale para programa e para script: um .js, por exemplo, não abre
/// num editor, ele roda.
pub fn runs(p: &Path) -> bool {
    // Para o Windows, "x.exe." e "x.exe " são o mesmo "x.exe".
    let name = p.file_name().map(|n| n.to_string_lossy().trim_end_matches(['.', ' ']).to_lowercase()).unwrap_or_default();
    let Some((_, e)) = name.rsplit_once('.') else { return false };
    let more = [
        "py",
        "pyw",
        "pyz",
        "rb",
        "pl",
        "php",
        "jar",
        "sh",
        "bash",
        "ahk",
        "au3",
        "ps1",
        "psm1",
        "appx",
        "msix",
        "appinstaller",
        "xll",
        "iso",
        "img",
        "vhd",
        "vhdx",
        "library-ms",
        "search-ms",
        "settingcontent-ms",
    ];
    let dot = wide(format!(".{e}"));
    more.contains(&e) || unsafe { AssocIsDangerous(PCWSTR(dot.as_ptr())) }.as_bool()
}

/// Rodando um roteiro, nada passa para quem está no computador: o que se copia fica só no programa, e o que abriria uma
/// janela apenas é dito na saída.
static APART: OnceLock<Mutex<String>> = OnceLock::new();
pub fn stay_apart() {
    let _ = APART.set(Mutex::default());
}
fn apart(what: &str, target: &OsStr) -> bool {
    let yes = APART.get().is_some();
    if yes {
        println!("{what}: {}", target.to_string_lossy());
    }
    yes
}

pub fn clipboard_get() -> Option<String> {
    const CF_UNICODETEXT: u32 = 13;
    if let Some(m) = APART.get() {
        return m.lock().ok().map(|s| s.clone()).filter(|s| !s.is_empty());
    }
    unsafe {
        open_clipboard()?;
        let out = (|| {
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g).cast::<u16>();
            if p.is_null() {
                return None;
            }
            let max = GlobalSize(g) / 2;
            let mut n = 0;
            while n < max && *p.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(g);
            Some(s)
        })();
        let _ = CloseClipboard();
        out
    }
}

/// Imagem copiada (um print, por exemplo): grava em PNG na pasta temporária e devolve o caminho.
pub fn clipboard_picture() -> Option<PathBuf> {
    use windows::Win32::Graphics::Gdi::{HBITMAP, HPALETTE};
    const CF_BITMAP: u32 = 2;
    if APART.get().is_some() {
        return None;
    }
    let _com = Com::new();
    unsafe {
        open_clipboard()?;
        let out = (|| {
            let h = GetClipboardData(CF_BITMAP).ok()?;
            let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let b = f.CreateBitmapFromHBITMAP(HBITMAP(h.0), HPALETTE::default(), WICBitmapIgnoreAlpha).ok()?;
            let (mut w, mut hh) = (0, 0);
            b.GetSize(&mut w, &mut hh).ok()?;
            let mut bytes = vec![0u8; (w * hh * 4) as usize];
            b.CopyPixels(std::ptr::null(), w * 4, &mut bytes).ok()?;
            Some((w as i32, hh as i32, bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect::<Vec<_>>()))
        })();
        let _ = CloseClipboard();
        let (w, h, px) = out?;
        let dir = pasted_dir();
        std::fs::create_dir_all(&dir).ok()?;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
        let to = dir.join(format!("colado-{stamp}.png"));
        save_png(&to, w, h, &px).ok()?;
        Some(to)
    }
}

fn pasted_dir() -> PathBuf {
    std::env::temp_dir().join("Turbo")
}

/// Prints colados há mais de uma semana já cumpriram o papel: não ficam para sempre no disco.
pub fn sweep_pasted() {
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7 * 86_400);
    for e in std::fs::read_dir(pasted_dir()).into_iter().flatten().filter_map(std::result::Result::ok) {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with("colado-") && n.ends_with(".png") && e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < old) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn clipboard_set(s: &str) {
    const CF_UNICODETEXT: u32 = 13;
    if let Some(m) = APART.get() {
        if let Ok(mut m) = m.lock() {
            s.clone_into(&mut m);
        }
        return;
    }
    // O Windows espera quebra de linha com \r\n; sem isso o Bloco de Notas antigo junta tudo.
    let s = s.replace("\r\n", "\n").replace('\n', "\r\n");
    let data = wide(&s);
    unsafe {
        if open_clipboard().is_none() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) {
            let p = GlobalLock(g).cast::<u16>();
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                let _ = GlobalUnlock(g);
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(g.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Outro programa pode estar com ela aberta por um instante: tenta algumas vezes.
unsafe fn open_clipboard() -> Option<()> {
    for _ in 0..10 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return Some(());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    None
}

/// Abre endereço no navegador, ou arquivo no programa padrão.
pub fn open_external(target: impl AsRef<OsStr>) {
    if apart("abriria", target.as_ref()) {
        return;
    }
    let t = wide(target);
    unsafe {
        ShellExecuteW(None, w!("open"), PCWSTR(t.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

/// Caixa de aviso do próprio Windows, para quando nem a janela abriu.
pub fn alert(s: &str) {
    if apart("avisaria", s.as_ref()) {
        return;
    }
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let t = wide(s);
    unsafe {
        MessageBoxW(None, PCWSTR(t.as_ptr()), w!("Turbo"), MB_OK | MB_ICONERROR);
    }
}

/// Endereço verdadeiro, sem atalhos de pasta pelo caminho.
pub fn real(p: &Path) -> Option<PathBuf> {
    let s = std::fs::canonicalize(p).ok()?;
    let s = s.to_string_lossy();
    Some(match s.strip_prefix(r"\\?\UNC\") {
        Some(r) => PathBuf::from(format!(r"\\{r}")),
        None => PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s)),
    })
}

/// Abre uma pasta no Explorador. A barra no fim impede que "pasta.exe", ao lado, rode no lugar de "pasta".
pub fn open_folder(p: &Path) {
    let s = p.display().to_string();
    open_external(format!("{}\\", s.trim_end_matches(['\\', '/'])));
}

/// Mostra o arquivo no Explorador, já escolhido.
pub fn reveal(path: &Path) {
    if apart("mostraria", path.as_ref()) {
        return;
    }
    let exe = system("").parent().map_or_else(|| PathBuf::from(r"C:\Windows"), Path::to_owned).join("explorer.exe");
    let _ = command(exe).raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

/// Manda para a Lixeira. Nada é apagado de vez.
pub fn recycle(paths: &[PathBuf]) -> Result<()> {
    let _com = Com::new();
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        // Se o Windows for apagar de vez (arquivo grande demais para a Lixeira, por exemplo), ele avisa antes.
        op.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_NOERRORUI | FOF_SILENT)?;
        for p in paths {
            let n = wide(p);
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(n.as_ptr()), None)?;
            op.DeleteItem(&item, None)?;
        }
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Err(windows::core::Error::new(E_ABORT, "o Windows cancelou"));
        }
        Ok(())
    }
}

/// Janela do Windows para escolher uma pasta.
pub fn pick_folder(owner: Option<HWND>, title: &str, start: Option<&Path>) -> Option<PathBuf> {
    if apart("perguntaria", title.as_ref()) {
        return None;
    }
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        let t = wide(title);
        let _ = d.SetTitle(PCWSTR(t.as_ptr()));
        if let Some(s) = start {
            let n = wide(s);
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(n.as_ptr()), None) {
                let _ = d.SetFolder(&item);
            }
        }
        d.Show(owner).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = std::ffi::OsString::from_wide(p.as_wide());
        CoTaskMemFree(Some(p.0.cast()));
        Some(PathBuf::from(s))
    }
}

/// Lê uma imagem e já entrega no tamanho de tela pedido.
pub fn load_picture(path: &Path, max_w: u32, max_h: u32, id: u64) -> Result<(Picture, (u32, u32))> {
    let _com = Com::new();
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let n = wide(path);
        let dec = f.CreateDecoderFromFilename(PCWSTR(n.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        // Um arquivo pequeno pode dizer que é uma imagem imensa, só para travar quem abre.
        if u64::from(w) * u64::from(h) > 250_000_000 {
            return Err(windows::core::Error::new(E_ABORT, "imagem grande demais"));
        }
        let k = (f64::from(max_w) / f64::from(w)).min(f64::from(max_h) / f64::from(h)).min(1.0);
        let (tw, th) = (((f64::from(w) * k) as u32).max(1), ((f64::from(h) * k) as u32).max(1));
        let sc = f.CreateBitmapScaler()?;
        sc.Initialize(&frame, tw, th, WICBitmapInterpolationModeFant)?;
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(&sc, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut bytes = vec![0u8; (tw * th * 4) as usize];
        conv.CopyPixels(std::ptr::null(), tw * 4, &mut bytes)?;
        let px = bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        Ok((Picture { id, w: tw as i32, h: th as i32, px }, (w, h)))
    }
}

/// Grava os pixels em PNG (fotos dos testes).
pub fn save_png(path: &Path, w: i32, h: i32, px: &[u32]) -> Result<()> {
    let _com = Com::new();
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let st = f.CreateStream()?;
        let n = wide(path);
        st.InitializeFromFilename(PCWSTR(n.as_ptr()), GENERIC_WRITE.0)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&st, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(windows::core::Error::empty)?;
        frame.Initialize(None)?;
        frame.SetSize(w as u32, h as u32)?;
        let mut fmt = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut fmt)?;
        let mut bytes = Vec::with_capacity((w * h * 3) as usize);
        for p in px {
            let b = p.to_le_bytes();
            bytes.extend_from_slice(&b[..3]);
        }
        frame.WritePixels(h as u32, w as u32 * 3, &bytes)?;
        frame.Commit()?;
        enc.Commit()?;
        Ok(())
    }
}

/// Memória do programa agora, em MB: (privada, na RAM).
pub fn memory_mb() -> (f64, f64) {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
    unsafe {
        let _ = GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32);
    }
    (c.PrivateUsage as f64 / 1048576.0, c.WorkingSetSize as f64 / 1048576.0)
}

/// Ninguém está com esta pasta aberta? (Terminal ou servidor rodando dentro dela, por exemplo.)
pub fn is_free(dir: &Path) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    let w = wide(dir);
    unsafe {
        match CreateFileW(
            PCWSTR(w.as_ptr()),
            DELETE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        ) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// O que for apagado aqui vai para a Lixeira?
pub fn has_bin(p: &Path) -> bool {
    p.ancestors().last().is_some_and(is_fixed)
}

/// Disco de verdade, que não é pen drive, CD nem pasta da rede?
pub fn is_fixed(root: &Path) -> bool {
    let r = wide(root);
    unsafe { windows::Win32::Storage::FileSystem::GetDriveTypeW(PCWSTR(r.as_ptr())) == 3 }
}

// ---- "Abrir com o Turbo" no botão direito do Explorador ----

/// (chave, como o Explorador diz qual pasta foi clicada)
const MENU_KEYS: [(&str, &str); 2] = [(r"Software\Classes\Directory\shell\Turbo", "%1"), (r"Software\Classes\Directory\Background\shell\Turbo", "%V")];

fn exe() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()
}

pub fn explorer_menu() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let k = wide(format!("{}\\command", MENU_KEYS[0].0));
    let mut b = [0u16; 1024];
    let mut n = size_of_val(&b) as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), None, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr().cast()), Some(&mut n)) };
    let s = String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1).min(b.len())]);
    r.is_ok() && s.to_lowercase().contains(&exe().to_lowercase())
}

pub fn set_explorer_menu(on: bool) -> Result<()> {
    if apart("botão direito do Explorador", if on { "ligaria" } else { "desligaria" }.as_ref()) {
        return Ok(());
    }
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteTreeW, RegSetKeyValueW};
    let put = |key: &str, name: &str, v: &str| {
        let (k, n, d) = (wide(key), wide(name), wide(v));
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), REG_SZ.0, Some(d.as_ptr().cast()), d.len() as u32 * 2).ok() }
    };
    for (key, arg) in MENU_KEYS {
        if on {
            put(key, "", "Abrir com o Turbo")?;
            put(key, "Icon", &exe())?;
            put(&format!("{key}\\command"), "", &format!("\"{}\" \"{arg}\"", exe()))?;
        } else {
            let k = wide(key);
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()));
            }
        }
    }
    Ok(())
}

/// Pasta de ajustes do programa.
pub fn data_dir() -> PathBuf {
    // Os testes nunca encostam nos ajustes de quem usa este computador.
    if cfg!(test) {
        return std::env::temp_dir().join(format!("turbo-teste-{}", std::process::id()));
    }
    if let Some(d) = std::env::var_os("TURBO_DADOS") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("APPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    base.join("Turbo")
}

/// Grava sem risco de deixar o arquivo pela metade: escreve ao lado e troca.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path.file_name().and_then(OsStr::to_str).unwrap_or("arquivo");
    let tmp = dir.join(format!(".{name}.turbo-{}", std::process::id()));
    let r = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        replace_file(&tmp, path)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Troca o arquivo mantendo permissões e data de criação do original.
fn replace_file(tmp: &Path, path: &Path) -> std::io::Result<()> {
    use windows::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};
    if path.exists() {
        let (a, b) = (wide(path), wide(tmp));
        let ok = unsafe { ReplaceFileW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), None, REPLACEFILE_IGNORE_MERGE_ERRORS, None, None) };
        if ok.is_ok() {
            return Ok(());
        }
    }
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acento_separado_se_junta() {
        assert_eq!(join_accent('a', '\u{303}'), Some('ã'));
        assert_eq!(join_accent('C', '\u{327}'), Some('Ç'));
        assert_eq!(join_accent('x', '\u{303}'), None, "essa letra pronta não existe");
    }

    /// Copia e cola de verdade, numa estação de janelas à parte: o que a pessoa tinha copiado fica como estava.
    #[test]
    #[ignore = "muda a estação de janelas do processo inteiro; rode sozinho"]
    fn copiar_e_colar_no_windows() {
        use windows::Win32::Graphics::Gdi::CreateBitmap;
        #[link(name = "user32")]
        unsafe extern "system" {
            fn CreateWindowStationW(name: *const u16, flags: u32, access: u32, sa: *const std::ffi::c_void) -> *mut std::ffi::c_void;
            fn SetProcessWindowStation(h: *mut std::ffi::c_void) -> i32;
        }
        unsafe {
            let st = CreateWindowStationW(std::ptr::null(), 0, 0x37F, std::ptr::null());
            assert!(!st.is_null(), "{:?}", windows::core::Error::from_thread());
            assert_ne!(SetProcessWindowStation(st), 0);
        }
        assert_eq!(clipboard_get(), None, "a área à parte começa vazia");
        assert!(clipboard_picture().is_none());
        clipboard_set("promoção: 50% de frete\nsegunda linha 😀");
        assert_eq!(clipboard_get().as_deref(), Some("promoção: 50% de frete\r\nsegunda linha 😀"));
        assert!(clipboard_picture().is_none(), "texto não é imagem");

        let px = [0xFFFF_6A2Bu32; 12 * 7];
        unsafe {
            open_clipboard().unwrap();
            EmptyClipboard().unwrap();
            let b = CreateBitmap(12, 7, 1, 32, Some(px.as_ptr().cast()));
            SetClipboardData(2, Some(HANDLE(b.0))).unwrap();
            CloseClipboard().unwrap();
        }
        assert_eq!(clipboard_get(), None, "imagem não é texto");
        let p = clipboard_picture().expect("a imagem copiada vira arquivo");
        let (pic, size) = load_picture(&p, 100, 100, 1).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(size, (12, 7));
        assert_eq!(pic.px[0] & 0xFF_FFFF, 0xFF_6A2B, "as cores continuam no lugar");
    }

    #[test]
    fn programa_do_windows_pelo_caminho_inteiro() {
        for p in [system("cmd.exe"), system("curl.exe"), system("taskkill.exe"), system(r"WindowsPowerShell\v1.0\powershell.exe")] {
            assert!(p.is_absolute() && p.is_file(), "{}", p.display());
        }
        assert!(in_path("cmd.exe").is_some_and(|p| p.is_absolute()));
        assert!(in_path("não-existe.exe").is_none());
    }

    #[test]
    fn resumo_do_arquivo() {
        // Valores publicados na norma do SHA-256.
        assert_eq!(hex(&sha256(b"").unwrap()), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc").unwrap()), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn o_que_roda_ao_abrir() {
        for n in ["a.exe", "a.BAT", "a.js", "a.vbs", "a.ps1", "a.lnk", "a.msi", "a.py", "a.reg", "a.hta", "x.txt.scr", "a.exe.", "a.bat . "] {
            assert!(runs(Path::new(n)), "{n}");
        }
        for n in ["a.txt", "a.png", "a.pdf", "a.md", "a.json", "LEIAME", "foto.exe.png"] {
            assert!(!runs(Path::new(n)), "{n}");
        }
    }

    #[test]
    fn gravar_troca_o_arquivo_inteiro() {
        // Pasta só deste teste: os outros gravam ajustes na de `data_dir` ao mesmo tempo.
        let d = std::env::temp_dir().join(format!("turbo-gravar-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("nota com espaço e ção.txt");
        write_atomic(&f, b"um").unwrap();
        write_atomic(&f, "dois é três".as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "dois é três");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "não sobra arquivo temporário");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
