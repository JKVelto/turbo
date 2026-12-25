//! Versão nova do próprio Turbo.
//!
//! Uma vez por dia ele olha a página de versões do projeto no GitHub. Se saiu uma mais nova, baixa, confere o resumo
//! SHA-256 publicado junto, experimenta se ela abre neste computador e só então a deixa no lugar da atual. Quem está
//! aberto continua rodando com tudo dentro; a nova vale na próxima vez que abrir. Nada é enviado: é uma leitura comum da
//! página, sem nenhum dado da pessoa. Dá para desligar nos Ajustes.

use crate::app::App;
use crate::git;
use crate::icon;
use crate::pop::{Toast, Tone};
use crate::sys;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

pub const NOW: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = env!("CARGO_PKG_REPOSITORY");
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Idle,
    /// Procurando ou baixando.
    Busy(&'static str),
    /// No lugar, esperando a próxima abertura.
    Ready(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Release {
    version: String,
    sum: String,
}

/// "1.10.2" -> (1, 10, 2). Versão de teste ("1.2.0-beta") não conta.
fn number(v: &str) -> Option<(u32, u32, u32)> {
    let mut p = v.split('.').map(|n| if n.bytes().all(|b| b.is_ascii_digit()) { n.parse().ok() } else { None });
    let out = (p.next()??, p.next()??, p.next()??);
    p.next().is_none().then_some(out)
}

fn newer(a: &str, b: &str) -> bool {
    number(a).zip(number(b)).is_some_and(|(a, b)| a > b)
}

/// A versão que está no endereço da página dela. Só aceita a cara exata de uma versão deste projeto.
fn version_in(page: &str) -> Option<&str> {
    page.strip_prefix(REPO)?.strip_prefix("/releases/tag/v").filter(|v| number(v).is_some())
}

/// O resumo que está no arquivo publicado ao lado do programa: 64 letras e números, dois espaços e "Turbo.exe".
fn sum_in(text: &str) -> Option<String> {
    let (sum, name) = text.trim_end().split_once("  ")?;
    (name == "Turbo.exe" && sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit())).then(|| sum.to_lowercase())
}

fn file_url(version: &str, name: &str) -> String {
    format!("{REPO}/releases/download/v{version}/{name}")
}

/// O `curl` do Windows, só com conexão protegida e sem os ajustes que houver no computador.
fn curl(more: &[&str], url: &str) -> Result<Vec<u8>, String> {
    let o = sys::command(sys::system("curl.exe"))
        .args(["-q", "--silent", "--fail", "--location", "--proto", "=https", "--proto-redir", "=https", "--tlsv1.2", "--connect-timeout", "20"])
        .args(["--max-redirs", "5", "--user-agent", "Turbo"])
        .args(more)
        .args(["--url", url])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Não consegui falar com a internet: {e}"))?;
    match o.status.code() {
        Some(0) => Ok(o.stdout),
        Some(22) => Err("O GitHub pediu para esperar um pouco antes de tentar de novo".into()),
        Some(5..=7 | 28 | 35 | 52 | 56) => Err("Sem internet, ou o GitHub não respondeu".into()),
        Some(c) => Err(format!("O download não terminou (código {c})")),
        None => Err("O download foi interrompido".into()),
    }
}

fn newest() -> Result<Option<Release>, String> {
    const ODD: &str = "Não reconheci a versão que está no GitHub, então não mexi em nada";
    // O endereço "a mais nova" leva à página dela, e o número está no fim. Perguntar assim não gasta a cota por hora que o
    // GitHub dá a cada ligação de internet: outro programa do computador pode já ter gastado tudo.
    let page = curl(&["--max-time", "30", "--head", "--output", "NUL", "--write-out", "%{url_effective}"], &format!("{REPO}/releases/latest"))?;
    let page = String::from_utf8_lossy(&page);
    let version = version_in(&page).ok_or(ODD)?;
    if !newer(version, NOW) {
        return Ok(None);
    }
    let text = curl(&["--max-time", "30", "--max-filesize", "1000"], &file_url(version, "Turbo.exe.sha256"))?;
    let sum = sum_in(&String::from_utf8_lossy(&text)).ok_or(ODD)?;
    Ok(Some(Release { version: version.to_owned(), sum }))
}

/// Arquivo ao lado do programa: "Turbo.exe" -> "Turbo.novo.exe".
fn beside(exe: &Path, what: &str) -> PathBuf {
    let stem = exe.file_stem().map_or_else(|| "Turbo".into(), |s| s.to_string_lossy());
    exe.with_file_name(format!("{stem}.{what}.exe"))
}

/// Baixa, confere e põe no lugar. Qualquer dúvida no meio do caminho deixa tudo como estava.
fn install(r: &Release) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new = beside(&exe, &format!("novo-{}", std::process::id()));
    // Pasta em que a pessoa não pode gravar (instalado por um administrador, por exemplo).
    if std::fs::write(&new, b"").is_err() {
        return Err("Não posso gravar na pasta onde o Turbo está. Baixe a versão nova pela página".into());
    }
    let out = (|| {
        curl(&["--max-time", "600", "--max-filesize", "200000000", "--output", &new.to_string_lossy()], &file_url(&r.version, "Turbo.exe"))?;
        check(&new, &r.sum)?;
        try_out(&new, &r.version)?;
        swap(&exe, &new)
    })();
    let _ = std::fs::remove_file(&new);
    out
}

/// O arquivo é, byte por byte, o que foi publicado?
fn check(file: &Path, sum: &str) -> Result<(), String> {
    let b = std::fs::read(file).map_err(|e| format!("Não consegui ler a versão baixada: {e}"))?;
    if sys::sha256(&b).map(|h| sys::hex(&h)).as_deref() != Some(sum) {
        return Err("O arquivo baixado não é igual ao publicado, então joguei fora".into());
    }
    Ok(())
}

/// Pede a versão ao programa novo. Se ele não abre aqui, não entra no lugar do que funciona.
fn try_out(file: &Path, version: &str) -> Result<(), String> {
    const NO: &str = "A versão nova não abriu neste computador, então continuei com a atual";
    let mut p = sys::command(file).arg("--versao").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| NO)?;
    let end = Instant::now() + Duration::from_secs(30);
    while p.try_wait().map_err(|_| NO)?.is_none() {
        if Instant::now() > end {
            let _ = p.kill();
            let _ = p.wait();
            return Err(NO.into());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let o = p.wait_with_output().map_err(|_| NO)?;
    if o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == version { Ok(()) } else { Err(NO.into()) }
}

/// Preso enquanto o programa troca de lugar. `true`: o Turbo está fechando e nenhuma troca começa mais.
static SWAP: Mutex<bool> = Mutex::new(false);

/// O Turbo vai fechar: espera a troca que estiver no meio e não deixa começar outra. Sem isto, fechar no instante errado
/// deixaria a pasta sem o programa. Se no fim ele continuar aberto, `false` libera de novo.
pub fn freeze(on: bool) {
    *SWAP.lock().unwrap_or_else(PoisonError::into_inner) = on;
}

/// O Windows não deixa apagar um programa aberto, mas deixa mudar o nome dele.
fn swap(exe: &Path, new: &Path) -> Result<(), String> {
    let closing = SWAP.lock().unwrap_or_else(PoisonError::into_inner);
    if *closing {
        return Err("O Turbo está fechando, então a troca fica para a próxima vez".into());
    }
    let old = beside(exe, &format!("antigo-{}-{}", std::process::id(), git::now()));
    let say = |e: std::io::Error| format!("Não consegui trocar o programa: {e}");
    std::fs::rename(exe, &old).map_err(say)?;
    if let Err(e) = std::fs::rename(new, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(say(e));
    }
    Ok(())
}

/// Joga fora as versões antigas que já não estão abertas.
pub fn sweep() {
    let Ok(exe) = std::env::current_exe() else { return };
    let (Some(dir), Some(stem)) = (exe.parent(), exe.file_stem().map(|s| s.to_string_lossy().into_owned())) else { return };
    for e in std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok) {
        let n = e.file_name().to_string_lossy().into_owned();
        let left = |what: &str| n.strip_prefix(&format!("{stem}.{what}-")).and_then(|r| r.strip_suffix(".exe")).is_some_and(digits);
        if left("antigo") || left("novo") && e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() > 3600)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

/// Programa de quem está desenvolvendo o Turbo não se troca sozinho.
fn homemade() -> bool {
    cfg!(debug_assertions) || std::env::current_exe().is_ok_and(|p| p.components().any(|c| c.as_os_str() == "target"))
}

impl App {
    /// Está na hora de procurar? Devolve quando olhar de novo.
    pub fn update_tick(&mut self, now: Instant) -> Option<Instant> {
        if !self.set.updates || self.headless || homemade() || self.update != State::Idle || std::env::var_os("TURBO_DADOS").is_some() {
            return None;
        }
        // Dá um tempo para o programa abrir e a pessoa começar.
        let first = self.born + Duration::from_secs(20);
        let left = self.mem.looked + DAY - git::now();
        // Relógio que voltou no tempo não pode calar a procura para sempre.
        let left = if left > DAY { 0 } else { left.max(0) };
        let due = first.max(now + Duration::from_secs(left as u64));
        if left > 0 || now < first {
            return Some(due);
        }
        self.look_for_update(false);
        None
    }

    /// `asked`: foi a pessoa que pediu, então ela quer a resposta seja qual for.
    pub fn look_for_update(&mut self, asked: bool) {
        match &self.update {
            State::Busy(_) => return,
            State::Ready(v) => {
                let v = v.clone();
                return self.offer(&v);
            }
            State::Idle => {}
        }
        self.update = State::Busy("Procurando versão nova do Turbo");
        self.mem.looked = git::now();
        self.remember();
        self.jobs.run(newest, move |a, r| {
            a.update = State::Idle;
            match r {
                Ok(Some(r)) => a.fetch_update(r, asked),
                Ok(None) if asked => a.good(format!("Você já está na versão mais nova do Turbo, a {NOW}")),
                Ok(None) => {}
                Err(e) => {
                    // Sem resposta não conta como o dia visto: tenta de novo daqui a uma hora.
                    a.mem.looked = git::now() - DAY + HOUR;
                    a.remember();
                    if asked {
                        a.no_update(e);
                    }
                }
            }
        });
    }

    fn fetch_update(&mut self, r: Release, asked: bool) {
        self.update = State::Busy("Baixando a versão nova do Turbo");
        let v = r.version.clone();
        self.jobs.run(
            move || install(&r),
            move |a, out| match out {
                Ok(()) => {
                    a.update = State::Ready(v.clone());
                    a.offer(&v);
                }
                Err(e) => {
                    a.update = State::Idle;
                    if asked {
                        a.no_update(e);
                    }
                }
            },
        );
    }

    fn no_update(&mut self, e: String) {
        self.toast(Toast::new(Tone::Bad, e).action("Abrir a página", |_| sys::open_external(format!("{REPO}/releases/latest"))));
    }

    fn offer(&mut self, v: &str) {
        self.toast(
            Toast::new(Tone::Good, format!("Turbo {v} pronto"))
                .detail("Entra na próxima vez que você abrir. O que está rodando agora continua.")
                .action("Reabrir agora", Self::ask_reopen),
        );
    }

    /// Primeira vez que esta versão abre: conta que mudou.
    pub fn greet_update(&mut self) {
        let was = std::mem::replace(&mut self.mem.version, NOW.into());
        if was != NOW {
            self.remember();
        }
        // Até a 1.0.1 a versão não ficava anotada. Quem já tinha projetos vem de uma delas.
        let before = was.is_empty() && !self.mem.recent.is_empty();
        if before || newer(NOW, &was) {
            self.toast(
                Toast::new(Tone::Good, format!("Turbo atualizado para a versão {NOW}"))
                    .action("Ver o que mudou", |_| sys::open_external(format!("{REPO}/releases/tag/v{NOW}"))),
            );
        }
    }
}

/// O que mostrar na barra de baixo: ícone, texto e se dá para clicar.
pub fn chip(s: &State) -> Option<(crate::icon::Icon, String, bool)> {
    match s {
        State::Idle => None,
        State::Busy(t) => Some((icon::I_CLOUD_DOWNLOAD, (*t).to_owned(), false)),
        State::Ready(v) => Some((icon::I_REFRESH_CW, format!("Reabrir na versão {v}"), true)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qual_e_mais_nova() {
        assert!(newer("1.1.0", "1.0.9") && newer("1.10.0", "1.9.9") && newer("2.0.0", "1.99.99"));
        assert!(!newer("1.0.0", "1.0.0") && !newer("1.0.0", "1.0.1"));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "1.2.3-beta", "+1.2.3", "1..3"] {
            assert!(number(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn so_aceita_a_versao_deste_projeto() {
        let page = |v: &str| format!("{REPO}/releases/tag/v{v}");
        assert_eq!(version_in(&page("1.2.3")), Some("1.2.3"));
        let elsewhere = [
            "https://exemplo.com/JKVelto/turbo/releases/tag/v1.2.3".to_owned(),
            page("1.2.3").replace("https:", "http:"),
            page("1.2.3").replace("/releases", "-2/releases"),
        ];
        for bad in
            [page("1.2"), page("1.2.3-beta"), page("1.2.3/x"), page("1.2.3?a=b"), page(""), format!("{REPO}/releases"), String::new()].iter().chain(&elsewhere)
        {
            assert_eq!(version_in(bad), None, "{bad}");
        }
        let sum = "aB".repeat(32);
        assert_eq!(sum_in(&format!("{sum}  Turbo.exe\n")), Some("ab".repeat(32)));
        for bad in [
            sum.clone(),
            format!("{sum}  Outro.exe"),
            format!("{sum} Turbo.exe"),
            format!("{}  Turbo.exe", &sum[2..]),
            format!("{}zz  Turbo.exe", &sum[2..]),
            "<html>".into(),
            String::new(),
        ] {
            assert_eq!(sum_in(&bad), None, "{bad}");
        }
    }

    #[test]
    fn confere_e_troca_sem_perder_o_antigo() {
        let d = std::env::temp_dir().join(format!("turbo-versao-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (exe, new) = (d.join("Turbo.exe"), d.join("Turbo.novo-1.exe"));
        std::fs::write(&exe, "velho").unwrap();
        std::fs::write(&new, "abc").unwrap();
        assert!(check(&new, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").is_ok());
        assert!(check(&new, &"00".repeat(32)).is_err());
        assert!(check(&d.join("nada.exe"), "").is_err());
        assert!(try_out(&new, "9.9.9").is_err(), "isto não é um programa");

        freeze(true);
        assert!(swap(&exe, &new).is_err(), "fechando, não começa a troca");
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "velho");
        freeze(false);
        swap(&exe, &new).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "abc");
        assert!(!new.exists());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "o antigo fica ao lado até fechar");
        assert!(swap(&exe, &d.join("nada.exe")).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "abc", "deu errado no meio: volta o que estava");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
