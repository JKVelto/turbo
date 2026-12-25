//! Ajustes do programa e o que estava aberto da última vez. Dois arquivos simples em %APPDATA%\Turbo.

use crate::sys;
use crate::theme::{TINTS, tint_of};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub mode: Mode,
    pub zoom: f32,
    pub code_size: f32,
    pub term_size: f32,
    /// Nome do terminal preferido.
    pub shell: String,
    pub split_diff: bool,
    /// Minutos entre uma busca automática e outra; zero desliga.
    pub auto_fetch: u32,
    pub rebase: bool,
    /// Terminal ao lado do código em vez de embaixo.
    pub term_side: bool,
    /// Pastas onde ficam os projetos.
    pub folders: Vec<PathBuf>,
    /// Procurar versão nova do Turbo e deixar pronta.
    pub updates: bool,
    /// Projetos que podem rodar os programas que trazem. Quem escreve e lê é o `guard`.
    pub trusted: BTreeMap<String, Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::System,
            zoom: 1.0,
            code_size: 15.0,
            term_size: 15.0,
            shell: "PowerShell".into(),
            split_diff: true,
            auto_fetch: 10,
            rebase: false,
            term_side: false,
            folders: Vec::new(),
            updates: true,
            trusted: BTreeMap::new(),
        }
    }
}

fn path(name: &str) -> PathBuf {
    sys::data_dir().join(name)
}

fn read(name: &str) -> Value {
    std::fs::read(path(name)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

fn write(name: &str, v: &Value) {
    let p = path(name);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(s) = serde_json::to_string_pretty(v) {
        let _ = sys::write_atomic(&p, s.as_bytes());
    }
}

impl Settings {
    pub fn load() -> Self {
        Self::from(&read("ajustes.json"))
    }

    fn from(v: &Value) -> Self {
        let d = Self::default();
        let num = |k: &str, d: f32, a: f32, b: f32| v[k].as_f64().map_or(d, |n| (n as f32).clamp(a, b));
        let flag = |k: &str, d: bool| v[k].as_bool().unwrap_or(d);
        Self {
            mode: match v["tema"].as_str() {
                Some("claro") => Mode::Light,
                Some("escuro") => Mode::Dark,
                _ => Mode::System,
            },
            zoom: num("zoom", d.zoom, 0.7, 2.0),
            code_size: num("letra_do_editor", d.code_size, 9.0, 32.0),
            term_size: num("letra_do_terminal", d.term_size, 9.0, 32.0),
            shell: v["terminal"].as_str().unwrap_or(&d.shell).to_owned(),
            split_diff: flag("diferencas_lado_a_lado", d.split_diff),
            auto_fetch: v["fetch_automatico_minutos"].as_u64().map_or(d.auto_fetch, |n| n.min(1440) as u32),
            rebase: flag("pull_com_rebase", d.rebase),
            term_side: flag("terminal_ao_lado", d.term_side),
            folders: paths(&v["pastas_de_projetos"]),
            updates: flag("atualizar_sozinho", d.updates),
            trusted: v["projetos_confiados"]
                .as_object()
                .map(|o| {
                    let marks = |m: &Value| m.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                    o.iter().map(|(k, m)| (k.clone(), marks(m))).collect()
                })
                .unwrap_or_default(),
        }
    }

    fn json(&self) -> Value {
        json!({
            "tema": match self.mode { Mode::System => "sistema", Mode::Light => "claro", Mode::Dark => "escuro" },
            "zoom": round(self.zoom),
            "letra_do_editor": round(self.code_size),
            "letra_do_terminal": round(self.term_size),
            "terminal": self.shell,
            "terminal_ao_lado": self.term_side,
            "diferencas_lado_a_lado": self.split_diff,
            "fetch_automatico_minutos": self.auto_fetch,
            "pull_com_rebase": self.rebase,
            "pastas_de_projetos": self.folders,
            "atualizar_sozinho": self.updates,
            "projetos_confiados": self.trusted,
        })
    }

    pub fn save(&self) {
        write("ajustes.json", &self.json());
    }

    pub fn file() -> PathBuf {
        path("ajustes.json")
    }
}

fn round(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub path: PathBuf,
    /// Arquivos abertos.
    pub files: Vec<PathBuf>,
    pub active: usize,
}

/// O que estava na tela quando o programa fechou.
#[derive(Clone, Debug, PartialEq)]
pub struct Memory {
    pub window: Option<(i32, i32, i32, i32, bool)>,
    pub projects: Vec<Project>,
    pub current: usize,
    pub left_open: bool,
    pub left_w: f32,
    pub panel: String,
    pub term_share: f32,
    /// Mais recente primeiro.
    pub recent: Vec<PathBuf>,
    pub pinned: Vec<PathBuf>,
    /// Quando procurou versão nova do Turbo pela última vez.
    pub looked: i64,
    /// Versão que abriu da última vez.
    pub version: String,
    /// Pasta do projeto -> mensagem de commit escrita e ainda não usada.
    notes: BTreeMap<String, String>,
    /// Cor de cada projeto, como a de uma equipe: a primeira que ele ganhou fica para sempre.
    tints: BTreeMap<String, u8>,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            window: None,
            projects: Vec::new(),
            current: 0,
            left_open: true,
            left_w: 353.0,
            panel: "git".into(),
            term_share: 0.42,
            recent: Vec::new(),
            pinned: Vec::new(),
            looked: 0,
            version: String::new(),
            notes: BTreeMap::new(),
            tints: BTreeMap::new(),
        }
    }
}

fn paths(v: &Value) -> Vec<PathBuf> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(PathBuf::from)).collect()).unwrap_or_default()
}

impl Memory {
    pub fn load() -> Self {
        Self::from(&read("estado.json"))
    }

    fn from(v: &Value) -> Self {
        let d = Self::default();
        let w: Vec<i32> = v["janela"].as_array().map(|a| a.iter().filter_map(|n| n.as_i64().map(|n| n as i32)).collect()).unwrap_or_default();
        Self {
            window: if let [x, y, w, h] = w[..] { Some((x, y, w, h, v["maximizada"].as_bool().unwrap_or(false))) } else { None },
            projects: v["projetos"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|p| {
                            Some(Project {
                                path: PathBuf::from(p["pasta"].as_str()?),
                                files: paths(&p["arquivos"]),
                                active: p["ativo"].as_u64().unwrap_or(0) as usize,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
            current: v["atual"].as_u64().unwrap_or(0) as usize,
            left_open: v["lateral_aberta"].as_bool().unwrap_or(d.left_open),
            left_w: v["lateral_largura"].as_f64().map_or(d.left_w, |n| (n as f32).clamp(220.0, 900.0)),
            panel: v["painel"].as_str().unwrap_or(&d.panel).to_owned(),
            term_share: v["terminal_parte"].as_f64().map_or(d.term_share, |n| (n as f32).clamp(0.1, 0.9)),
            recent: paths(&v["recentes"]),
            pinned: paths(&v["fixados"]),
            looked: v["versao_procurada_em"].as_i64().unwrap_or(0),
            version: v["versao"].as_str().unwrap_or_default().to_owned(),
            notes: v["mensagens"].as_object().map(|o| o.iter().filter_map(|(k, s)| Some((k.clone(), s.as_str()?.to_owned()))).collect()).unwrap_or_default(),
            tints: v["cores"].as_object().map(|o| o.iter().filter_map(|(k, n)| Some((k.clone(), n.as_u64()? as u8 % TINTS))).collect()).unwrap_or_default(),
        }
    }

    fn json(&self) -> Value {
        let mut m = Map::new();
        if let Some((x, y, w, h, max)) = self.window {
            m.insert("janela".into(), json!([x, y, w, h]));
            m.insert("maximizada".into(), json!(max));
        }
        let projects: Vec<Value> = self.projects.iter().map(|p| json!({ "pasta": p.path, "arquivos": p.files, "ativo": p.active })).collect();
        m.insert("projetos".into(), Value::Array(projects));
        m.insert("atual".into(), json!(self.current));
        m.insert("lateral_aberta".into(), json!(self.left_open));
        m.insert("lateral_largura".into(), json!(round(self.left_w)));
        m.insert("painel".into(), json!(self.panel));
        m.insert("terminal_parte".into(), json!(round(self.term_share)));
        m.insert("recentes".into(), json!(self.recent));
        m.insert("fixados".into(), json!(self.pinned));
        m.insert("versao_procurada_em".into(), json!(self.looked));
        m.insert("versao".into(), json!(self.version));
        m.insert("mensagens".into(), json!(self.notes));
        m.insert("cores".into(), json!(self.tints));
        Value::Object(m)
    }

    pub fn save(&self) {
        write("estado.json", &self.json());
    }

    /// Guarda a mensagem de commit em andamento de um projeto. Devolve se algo mudou.
    pub fn note(&mut self, project: &Path, text: &str) -> bool {
        const MOST: usize = 10_000;
        let k = project.to_string_lossy().into_owned();
        if text.trim().is_empty() || text.len() > MOST {
            return self.notes.remove(&k).is_some();
        }
        self.notes.insert(k, text.to_owned()).as_deref() != Some(text)
    }
    pub fn noted(&self, project: &Path) -> Option<String> {
        self.notes.get(&*project.to_string_lossy()).cloned()
    }

    pub fn tint(&self, name: &str) -> u8 {
        self.tints.get(name).copied().unwrap_or_else(|| tint_of(name))
    }
    /// Dá uma cor ao projeto, fugindo das que os outros já usam.
    pub fn paint(&mut self, name: &str) {
        if self.tints.contains_key(name) {
            return;
        }
        let mut used = [0u32; TINTS as usize];
        for t in self.tints.values() {
            used[*t as usize] += 1;
        }
        let first = tint_of(name);
        let best = (0..TINTS).map(|i| (first + i * 5) % TINTS).min_by_key(|i| used[*i as usize]).unwrap_or(first);
        self.tints.insert(name.to_owned(), best);
    }

    pub fn touch(&mut self, p: &Path) {
        self.recent.retain(|r| r != p);
        self.recent.insert(0, p.to_owned());
        self.recent.truncate(60);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vai_e_volta() {
        let trusted = BTreeMap::from([(r"d:\x\.git".to_owned(), vec!["core.hookspath#ab".to_owned()])]);
        let s = Settings { mode: Mode::Dark, zoom: 1.25, folders: vec![r"D:\Ção".into()], split_diff: false, updates: false, trusted, ..Default::default() };
        assert_eq!(Settings::from(&s.json()), s);
        let mut m = Memory { window: Some((-5, 1, 900, 700, true)), current: 1, looked: 5, version: "1.0.0".into(), ..Default::default() };
        m.projects = vec![Project { path: r"C:\a b".into(), files: vec!["x.md".into()], active: 0 }];
        m.touch(Path::new("a"));
        m.touch(Path::new("b"));
        m.touch(Path::new("a"));
        assert_eq!(m.recent, [PathBuf::from("a"), PathBuf::from("b")]);
        m.paint("site");
        assert!(m.note(Path::new(r"C:\ção"), "Título\n\ncorpo") && !m.note(Path::new(r"C:\ção"), "Título\n\ncorpo"));
        assert_eq!(Memory::from(&m.json()), m);
        assert_eq!(m.noted(Path::new(r"C:\ção")).as_deref(), Some("Título\n\ncorpo"));
        assert!(m.note(Path::new(r"C:\ção"), " \n") && m.noted(Path::new(r"C:\ção")).is_none());
    }

    #[test]
    fn projetos_nao_repetem_cor() {
        let mut m = Memory::default();
        for i in 0..12 {
            m.paint(&format!("projeto-{i}"));
        }
        let v: std::collections::HashSet<u8> = (0..12).map(|i| m.tint(&format!("projeto-{i}"))).collect();
        assert_eq!(v.len(), 12);
        let was = m.tint("projeto-3");
        m.paint("projeto-3");
        assert_eq!(m.tint("projeto-3"), was, "a cor não muda depois");
    }

    #[test]
    fn arquivo_estragado_vira_o_padrao() {
        assert_eq!(Settings::from(&Value::Null), Settings::default());
        assert_eq!(Memory::from(&json!({"janela": [1, 2], "projetos": 3})), Memory::default());
        assert_eq!(Settings::from(&json!({"zoom": 99, "tema": 1})).zoom, 2.0);
    }
}
