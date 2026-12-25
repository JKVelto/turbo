//! Rascunhos: o que foi digitado e ainda não foi salvo sobrevive a uma queda de luz ou a um reinício do Windows.
//!
//! Enquanto um arquivo tem mudança sem salvar, uma cópia do texto fica em %APPDATA%\Turbo\rascunhos. Quando a pessoa
//! salva, desiste ou fecha o programa sabendo do aviso, a cópia some. Na abertura seguinte, o que sobrou volta para a
//! tela como estava: sem salvar, à espera dela.

use crate::app::{App, Focus};
use crate::editor::{Editor, decode};
use crate::pop::{Toast, Tone};
use crate::space::{Body, Tab, Worker, inside, same};
use crate::sys;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const WAIT: Duration = Duration::from_secs(3);
/// Juntar um texto maior que isto a cada poucos segundos pesaria na digitação. Ele espera mais.
const HEAVY: usize = 2 << 20;
const LONG: Duration = Duration::from_secs(30);

fn heavy(e: &Editor) -> bool {
    e.t.lines.iter().map(String::len).sum::<usize>() > HEAVY
}

/// O arquivo como estava no disco quando o texto partiu dele: hora e tamanho.
type Base = Option<(SystemTime, u64)>;
/// Muda qualquer um destes, o rascunho já não serve: versão do texto, de onde ele partiu e se o disco mudou por baixo.
type Key = (u64, Base, bool);

fn key(e: &Editor) -> Key {
    (e.t.version, e.disk, e.conflict)
}

#[derive(Default)]
pub struct Drafts {
    /// Arquivo -> o que já está guardado.
    kept: HashMap<PathBuf, Key>,
    /// Quando guardar os comuns e os muito grandes.
    due: [Option<Instant>; 2],
    /// Sobrou texto de um projeto que não estava aberto.
    pub waiting: bool,
    /// Um de cada vez e na ordem: apagar nunca passa na frente de gravar.
    line: Option<Worker>,
}

impl Drafts {
    fn run(&mut self, f: impl FnOnce() + Send + 'static) {
        self.line.get_or_insert_with(|| Worker::new("rascunhos")).add(f);
    }
    /// Espera o que está na fila terminar.
    fn settle(&mut self) {
        if let Some(l) = &self.line {
            l.finish(Duration::from_secs(4));
        }
    }
}

fn dir() -> PathBuf {
    sys::data_dir().join("rascunhos")
}

fn place(p: &Path) -> PathBuf {
    let s = p.to_string_lossy().to_lowercase();
    dir().join(sys::sha256(s.as_bytes()).map_or_else(|| "rascunho".into(), |h| sys::hex(&h[..12])) + ".json")
}

/// Hora e tamanho em números, para escrever e comparar.
fn numbers(b: Base) -> Option<(u64, u64)> {
    b.map(|(t, n)| (t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64), n))
}

fn write(p: &Path, text: &str, k: Key) -> String {
    let base = numbers(k.1).map(|(t, n)| [t, n]);
    json!({ "arquivo": p, "texto": text, "partiu_de": base, "mudou_por_fora": k.2 }).to_string()
}

fn put(p: &Path, text: &str, k: Key) {
    let _ = std::fs::create_dir_all(dir());
    let _ = sys::write_atomic(&place(p), write(p, text, k).as_bytes());
}

#[derive(Debug, PartialEq, Eq)]
struct Draft {
    path: PathBuf,
    text: String,
    base: Option<(u64, u64)>,
    conflict: bool,
}

fn read(b: &[u8]) -> Option<Draft> {
    let v: Value = serde_json::from_slice(b).ok()?;
    Some(Draft {
        path: PathBuf::from(v["arquivo"].as_str()?),
        text: v["texto"].as_str()?.to_owned(),
        base: v["partiu_de"].as_array().and_then(|a| Some((a.first()?.as_u64()?, a.get(1)?.as_u64()?))),
        conflict: v["mudou_por_fora"].as_bool() != Some(false),
    })
}

impl App {
    fn unsaved(&self) -> impl Iterator<Item = &Editor> {
        self.spaces.iter().flat_map(|s| &s.tabs).filter_map(Tab::file).filter(|e| e.dirty())
    }
    fn is_kept(&self, e: &Editor) -> bool {
        self.drafts.kept.get(&e.path) == Some(&key(e))
    }

    /// Guarda o que está sem salvar e joga fora o que já não precisa. Devolve quando olhar de novo.
    pub fn draft_tick(&mut self, now: Instant) -> Option<Instant> {
        let gone: Vec<PathBuf> = self.drafts.kept.keys().filter(|k| !self.unsaved().any(|e| e.path == **k)).cloned().collect();
        for p in gone {
            self.drafts.kept.remove(&p);
            self.drafts.run(move || {
                let _ = std::fs::remove_file(place(&p));
            });
        }
        let mut next: Option<Instant> = None;
        for (i, wait) in [WAIT, LONG].into_iter().enumerate() {
            let left: Vec<&Editor> = self.unsaved().filter(|e| !self.is_kept(e) && heavy(e) == (i == 1)).collect();
            let due = self.drafts.due[i].unwrap_or(now + wait);
            if !left.is_empty() && now < due {
                self.drafts.due[i] = Some(due);
                next = Some(next.map_or(due, |n| n.min(due)));
                continue;
            }
            let fresh: Vec<_> = left.into_iter().map(|e| (e.path.clone(), e.t.text(), key(e))).collect();
            self.drafts.due[i] = None;
            for (p, text, k) in fresh {
                self.drafts.kept.insert(p.clone(), k);
                self.drafts.run(move || put(&p, &text, k));
            }
        }
        next
    }

    /// O Windows está desligando, ou o Turbo vai reabrir: guarda tudo agora, antes de seguir.
    pub fn keep_drafts(&mut self) {
        self.drafts.settle();
        let fresh: Vec<_> = self.unsaved().filter(|e| !self.is_kept(e)).map(|e| (e.path.clone(), key(e))).collect();
        for (p, k) in fresh {
            if let Some(e) = self.unsaved().find(|e| e.path == p) {
                put(&p, &e.t.text(), k);
            }
            self.drafts.kept.insert(p, k);
        }
    }

    /// A pessoa viu o que estava sem salvar e fechou assim mesmo.
    pub fn drop_drafts(&mut self) {
        self.drafts.settle();
        for p in std::mem::take(&mut self.drafts.kept).into_keys() {
            let _ = std::fs::remove_file(place(&p));
        }
    }

    /// Traz de volta o que não tinha sido salvo.
    pub fn bring_drafts(&mut self) {
        let mut names = Vec::new();
        self.drafts.waiting = false;
        for f in std::fs::read_dir(dir()).into_iter().flatten().filter_map(Result::ok).map(|e| e.path()) {
            // O que está sendo guardado agora já está na tela.
            if f.extension().is_none_or(|e| e != "json") || self.drafts.kept.keys().any(|k| place(k) == f) {
                continue;
            }
            let Ok(b) = std::fs::read(&f) else { continue };
            let Some(Draft { path, text, base, conflict }) = read(&b) else {
                let _ = std::fs::remove_file(&f);
                continue;
            };
            // Alguém já gravou exatamente isso.
            let disk = std::fs::read(&path).ok().and_then(|b| decode(&b)).map(|x| x.0.replace("\r\n", "\n"));
            if disk.as_deref() == Some(text.as_str()) {
                let _ = std::fs::remove_file(&f);
                continue;
            }
            let tab = |s: &crate::space::Space| s.tabs.iter().position(|t| t.file().is_some_and(|e| same(&e.path, &path)));
            let at = self.spaces.iter().position(|s| tab(s).is_some()).or_else(|| {
                let fits = self.spaces.iter().enumerate().filter(|(_, s)| inside(&s.path, &path).is_some());
                fits.max_by_key(|(_, s)| s.path.as_os_str().len()).map(|x| x.0)
            });
            // Sem o projeto dele aberto, aparece no que está na tela. Sem nenhum, espera abrir um.
            let Some(i) = at.or((!self.spaces.is_empty()).then_some(self.cur)) else {
                self.drafts.waiting = true;
                continue;
            };
            let id = self.fresh_id();
            let s = &mut self.spaces[i];
            let n = tab(s).unwrap_or_else(|| {
                s.restore(Tab::file_tab(id, &path));
                s.tabs.len() - 1
            });
            let Body::File(e) = &mut s.tabs[n].body else { continue };
            e.bring_back(&text);
            // Alguém mexeu no arquivo desde que a pessoa começou a editar: ela escolhe com qual fica.
            e.conflict = conflict || numbers(e.disk) != base;
            names.push(e.name());
            self.drafts.kept.insert(e.path.clone(), key(e));
            s.tab = n;
        }
        if !names.is_empty() {
            let what = if let [one] = &names[..] { format!("o que faltava salvar em {one}") } else { format!("{} arquivos que faltava salvar", names.len()) };
            self.toast(Toast::new(Tone::Good, format!("Trouxe de volta {what}")).detail("O Turbo fechou antes de você salvar. Confira e salve com Ctrl+S."));
            if self.focus == Focus::Term {
                self.focus = Focus::Tab;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reabrir na versão nova não pergunta pelo que falta salvar. Então ele tem de estar lá quando ela abre.
    #[test]
    fn reabrir_traz_o_que_faltava_salvar() {
        let d = sys::data_dir().join("reabrir");
        let f = d.join("a.txt");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(&f, "um\n").unwrap();
        std::fs::write(sys::data_dir().join("ajustes.json"), r#"{"terminal":"Prompt de Comando"}"#).unwrap();
        let open = || {
            let mut a = App::new(crate::ui::Ui::new(900, 600, 1.0, true).unwrap(), 1.0, true);
            a.start(&[]);
            a.open_project(&d);
            a.open_file(&f, None, true);
            // Terminal encerrado antes de terminar de abrir segura a pasta por uns segundos.
            for _ in 0..200 {
                a.run(Vec::new());
                if a.now().and_then(|s| s.terms.first()).is_some_and(|t| t.screen().contains('>')) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            a
        };
        let text = |a: &mut App| a.now_mut().and_then(crate::space::Space::editor).map(|e| (e.t.text(), e.dirty()));

        let mut a = open();
        a.now_mut().and_then(crate::space::Space::editor).unwrap().t.insert("dois ");
        a.run(Vec::new());
        a.ask_reopen();
        // As voltas que ainda acontecem até a janela sumir.
        for _ in 0..3 {
            a.run(Vec::new());
        }
        drop(a);
        assert_eq!(text(&mut open()), Some(("dois um\n".into(), true)));

        // Fechar sabendo do aviso é outra coisa: não volta nada.
        let mut a = open();
        a.drop_drafts();
        drop(a);
        assert_eq!(text(&mut open()), Some(("um\n".into(), false)));
        crate::term::farewell();
        for _ in 0..40 {
            if std::fs::remove_dir_all(sys::data_dir()).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn guarda_e_le_de_volta() {
        let (path, text) = (PathBuf::from(r"C:\a b\ç.txt"), "linha 1\n\tção \"aspas\" \\ 😀\n");
        let when = UNIX_EPOCH + Duration::new(1_798_000_000, 123_456_700);
        let k = (7, Some((when, 42)), false);
        let d = read(write(&path, text, k).as_bytes()).unwrap();
        assert_eq!(d, Draft { path: path.clone(), text: text.into(), base: numbers(k.1), conflict: false });
        let d = read(write(&path, text, (7, None, true)).as_bytes()).unwrap();
        assert_eq!((d.base, d.conflict), (None, true));
        assert_eq!(read(b"{cortado"), None);
        assert_eq!(place(Path::new(r"C:\A.txt")), place(Path::new(r"c:\a.txt")), "o mesmo arquivo tem um rascunho só");
    }
}
