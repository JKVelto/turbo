//! GitHub: lista os repositórios da pessoa e cria um novo. Usa o login que o git ou o `gh` já têm.
//! A conversa sai pelo `curl` que vem no Windows; a chave vai pela entrada, nunca pela linha de comando.

use crate::sys;
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    /// "dono/nome"
    pub full: String,
    pub name: String,
    pub about: String,
    pub private: bool,
    pub pushed: i64,
    pub clone: String,
}

fn feed(mut program: Command, args: &[&str], input: &str) -> Option<(bool, String)> {
    let mut p = program
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut i) = p.stdin.take() {
        let _ = i.write_all(input.as_bytes());
    }
    let o = p.wait_with_output().ok()?;
    Some((o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()))
}

/// Chave de acesso já guardada neste computador. Nunca é gravada nem mostrada pelo Turbo.
fn token() -> Option<String> {
    if let Some((true, t)) = sys::gh().and_then(|gh| feed(sys::command(gh), &["auth", "token", "--hostname", "github.com"], "")) {
        let t = t.trim();
        if !t.is_empty() {
            return Some(t.to_owned());
        }
    }
    let mut git = sys::git()?;
    git.current_dir(std::env::temp_dir());
    let (ok, out) = feed(git, &["credential", "fill"], "protocol=https\nhost=github.com\n\n")?;
    out.lines().find_map(|l| l.strip_prefix("password=")).filter(|_| ok).map(str::to_owned)
}

fn call(token: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut cfg = format!(
        "url = \"https://api.github.com{}\"\nproto = \"=https\"\nheader = \"Authorization: Bearer {}\"\nheader = \"Accept: application/vnd.github+json\"\nuser-agent = \"Turbo\"\nsilent\nmax-time = 25\nwrite-out = \"\\n%{{http_code}}\"\n",
        quote(path),
        quote(token)
    );
    if let Some(b) = body {
        cfg += &format!("request = \"POST\"\nheader = \"Content-Type: application/json\"\ndata = \"{}\"\n", quote(&b.to_string()));
    }
    // O "-q" vem primeiro para o curl não juntar ajustes de outros lugares do computador.
    let (_, out) = feed(sys::command(sys::system("curl.exe")), &["-q", "-K", "-"], &cfg).ok_or("Não consegui falar com a internet")?;
    let (text, code) = out.rsplit_once('\n').ok_or("O GitHub não respondeu")?;
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    match code.trim() {
        "200" | "201" => Ok(v),
        "000" => Err("Sem internet, ou o GitHub não respondeu".into()),
        "401" => Err("O login do GitHub venceu".into()),
        "403" | "429" => Err("O GitHub pediu para esperar um pouco antes de tentar de novo".into()),
        "422" => Err("Já existe um repositório seu com esse nome, ou o nome não é aceito".into()),
        c => Err(format!("O GitHub respondeu com o erro {c}: {}", v["message"].as_str().unwrap_or(""))),
    }
}

/// "2026-12-25T10:00:00Z" -> segundos.
fn when(s: &str) -> i64 {
    let n: Vec<i64> = s.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).collect();
    let [y, m, d, h, mi, sec] = n[..] else { return 0 };
    // Dias desde 1970 pelo calendário civil.
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    days * 86_400 + h * 3600 + mi * 60 + sec
}

fn parse(v: &Value) -> Vec<Remote> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| {
                    Some(Remote {
                        full: r["full_name"].as_str()?.to_owned(),
                        name: r["name"].as_str()?.to_owned(),
                        about: r["description"].as_str().unwrap_or("").to_owned(),
                        private: r["private"].as_bool().unwrap_or(false),
                        pushed: when(r["pushed_at"].as_str().unwrap_or("")),
                        clone: r["clone_url"].as_str()?.to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

const NO_LOGIN: &str = "Falta entrar no GitHub neste computador";

pub fn repos() -> Result<Vec<Remote>, String> {
    let t = token().ok_or(NO_LOGIN)?;
    let mut all = Vec::new();
    for page in 1..=5 {
        let v = parse(&call(&t, &format!("/user/repos?per_page=100&sort=pushed&page={page}"), None)?);
        let n = v.len();
        all.extend(v);
        if n < 100 {
            break;
        }
    }
    Ok(all)
}

pub fn create(name: &str, private: bool) -> Result<Remote, String> {
    let t = token().ok_or(NO_LOGIN)?;
    let v = call(&t, "/user/repos", Some(&json!({ "name": name, "private": private })))?;
    parse(&Value::Array(vec![v])).pop().ok_or_else(|| "O GitHub respondeu de um jeito que eu não esperava".into())
}

/// Endereço digitado de qualquer jeito -> (endereço para clonar, nome da pasta).
pub fn read_address(s: &str) -> Option<(String, String)> {
    let s = s.trim().trim_end_matches('/');
    if s.is_empty() || s.contains(char::is_whitespace) {
        return None;
    }
    let clean = s.strip_suffix(".git").unwrap_or(s);
    let name = clean.rsplit(['/', ':']).next()?.to_owned();
    let good = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if !good(&name) {
        return None;
    }
    if s.starts_with("https://") || s.starts_with("http://") || s.starts_with("git@") || s.starts_with("ssh://") {
        // Página dentro do repositório: fica só com dono e nome.
        if let Some(r) = clean.strip_prefix("https://github.com/") {
            let mut p = r.split('/');
            let (o, n) = (p.next()?, p.next()?);
            return Some((format!("https://github.com/{o}/{n}.git"), n.to_owned()));
        }
        return Some((s.to_owned(), name));
    }
    let clean = clean.strip_prefix("github.com/").unwrap_or(clean);
    match clean.split('/').collect::<Vec<_>>()[..] {
        [o, n] if good(o) && good(n) => Some((format!("https://github.com/{o}/{n}.git"), n.to_owned())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_do_github() {
        assert_eq!(when("1970-01-01T00:00:00Z"), 0);
        assert_eq!(when("2026-12-25T10:00:00Z"), 1_798_192_800);
        assert_eq!(when("2024-02-29T23:59:59Z"), 1_709_251_199);
        assert_eq!(when(""), 0);
    }

    #[test]
    fn endereco_de_qualquer_jeito() {
        let ok = |s: &str| read_address(s).unwrap();
        assert_eq!(ok("dono/projeto"), ("https://github.com/dono/projeto.git".into(), "projeto".into()));
        assert_eq!(ok("https://github.com/dono/projeto/tree/main"), ("https://github.com/dono/projeto.git".into(), "projeto".into()));
        assert_eq!(ok("git@github.com:a/b.git"), ("git@github.com:a/b.git".into(), "b".into()));
        assert_eq!(ok("github.com/a/b/"), ("https://github.com/a/b.git".into(), "b".into()));
        assert!(read_address("procurando algo").is_none());
        assert!(read_address("nome").is_none());
    }

    #[test]
    fn lista_da_api() {
        let v = json!([{ "full_name": "a/b", "name": "b", "description": null, "private": true, "pushed_at": "2026-12-25T10:00:00Z", "clone_url": "https://github.com/a/b.git" }]);
        let r = parse(&v);
        assert_eq!((r[0].private, r[0].about.as_str(), r[0].name.as_str()), (true, "", "b"));
    }
}
