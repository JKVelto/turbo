//! Turbo: projetos, Git, terminal e editor num programa só, leve e sem navegador por dentro.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod cmd;
mod deck;
mod diffview;
mod draft;
mod editor;
mod font;
mod garage;
mod geom;
mod gfx;
mod git;
mod github;
mod guard;
mod icon;
mod pop;
mod prefs;
mod roteiro;
mod search;
mod settings;
mod side;
mod space;
mod syntax;
mod sys;
mod term;
mod text;
mod theme;
mod tree;
mod ui;
mod update;
mod watch;
mod win;

use std::sync::atomic::{AtomicU32, Ordering};

fn main() {
    sys::only_system_dlls();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    note_crashes();
    // A versão nova responde isto antes de entrar no lugar da antiga.
    if args.first().is_some_and(|a| a == "--versao") {
        println!("{}", update::NOW);
        return;
    }
    // Reabrindo depois de atualizar: espera a janela antiga terminar de fechar.
    if args.first().is_some_and(|a| a == "--depois-de") {
        if let Some(pid) = args.get(1).and_then(|p| p.parse().ok()) {
            sys::wait_exit(pid, 20_000);
        }
        args.drain(..args.len().min(2));
    }
    sys::allow_ctrl_c();
    if args.first().is_some_and(|a| a == "--roteiro") {
        let code = {
            let _com = sys::Com::new();
            roteiro::run(args.get(1).map_or("", String::as_str))
        };
        std::process::exit(code);
    }
    let here = std::env::current_dir().unwrap_or_default();
    let paths: Vec<String> = args.iter().filter(|a| !a.starts_with("--")).map(|a| here.join(a.trim_matches('"')).display().to_string()).collect();
    // Aberto de dentro de uma pasta, o Windows a prende enquanto o programa roda e procura nela programas e bibliotecas.
    let _ = std::env::set_current_dir(std::env::var_os("USERPROFILE").map_or_else(|| sys::system(""), std::path::PathBuf::from));
    // Já tem um Turbo aberto: ele recebe a pasta e vem para a frente.
    if std::env::var_os("TURBO_DADOS").is_none() && win::hand_over(paths.first().map_or("", String::as_str)) {
        return;
    }
    let _com = sys::Com::new();
    let place = settings::Memory::load().window;
    let start = || -> windows::core::Result<()> {
        let (hwnd, w, h, scale) = win::create(place)?;
        let ui = ui::Ui::new(w, h, scale, true)?;
        let mut a = app::App::new(ui, scale, false);
        win::set_canvas(a.ui.g.canvas(), w, h);
        a.start(&paths);
        win::run(a, hwnd, place.is_some_and(|p| p.4));
        Ok(())
    };
    if let Err(e) = start() {
        sys::alert(&format!("O Turbo não conseguiu abrir a janela.\n\n{e}"));
    }
    term::farewell();
}

/// Anota em erro.log onde o programa tropeçou. Só o lugar no código e a mensagem, nada do que está aberto.
fn note_crashes() {
    std::panic::set_hook(Box::new(|i| {
        static N: AtomicU32 = AtomicU32::new(0);
        if N.fetch_add(1, Ordering::Relaxed) > 20 {
            return;
        }
        let what: String =
            i.payload().downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| i.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        // Algumas mensagens trazem um pedaço do texto que estava aberto: corta curto.
        let what: String = what.chars().take(160).collect();
        let at = i.location().map_or(String::new(), |l| format!("{}:{}", l.file(), l.line()));
        let (y, m, d, h, min) = git::date_time(git::now());
        let line = format!("{d:02}/{m:02}/{y} {h:02}:{min:02}  versão {}  {at}  {what}\n", env!("CARGO_PKG_VERSION"));
        eprint!("{line}");
        let f = sys::data_dir().join("erro.log");
        let old = std::fs::metadata(&f).is_ok_and(|m| m.len() > 200_000);
        let _ = std::fs::create_dir_all(sys::data_dir());
        let mut o = std::fs::OpenOptions::new();
        if old {
            o.write(true).truncate(true);
        } else {
            o.append(true);
        }
        if let Ok(mut o) = o.create(true).open(&f) {
            use std::io::Write;
            let _ = o.write_all(line.as_bytes());
        }
    }));
}
