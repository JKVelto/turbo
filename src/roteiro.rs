//! Turbo sem janela, seguindo um roteiro escrito. Serve para testar a tela de verdade e tirar as fotos do README.
//!
//! `Turbo.exe --roteiro arquivo.txt`, uma ordem por linha:
//!
//! ```text
//! tamanho 1280 800
//! tema escuro
//! abrir D:\projeto
//! ate "Mudanças" 5000
//! clicar "Histórico"
//! tecla Ctrl+Shift+P
//! digitar ramo
//! foto saida.png
//! ```

use crate::app::App;
use crate::geom::Rect;
use crate::settings::Mode;
use crate::sys;
use crate::ui::{Key, Mods, Ui, vk};
use crate::win::Ev;
use std::path::Path;
use std::time::{Duration, Instant};

/// Separa por espaço, respeitando aspas.
fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut cur, mut quoted, mut any) = (String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

fn read_key(s: &str) -> Option<Key> {
    let mut m = Mods::default();
    let mut rest = s;
    loop {
        if let Some(r) = rest.strip_prefix("Ctrl+") {
            m.ctrl = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("Shift+") {
            m.shift = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("Alt+") {
            m.alt = true;
            rest = r;
        } else {
            break;
        }
    }
    let code = match rest {
        "Enter" => vk::ENTER,
        "Esc" => vk::ESC,
        "Tab" => vk::TAB,
        "Espaço" => vk::SPACE,
        "Backspace" => vk::BACK,
        "Delete" => vk::DELETE,
        "Cima" => vk::UP,
        "Baixo" => vk::DOWN,
        "Esquerda" => vk::LEFT,
        "Direita" => vk::RIGHT,
        "Home" => vk::HOME,
        "End" => vk::END,
        "PgUp" => vk::PGUP,
        "PgDn" => vk::PGDN,
        "'" => vk::GRAVE,
        "," => vk::COMMA,
        "-" => vk::MINUS,
        "=" => vk::PLUS,
        f if f.len() > 1 && f.starts_with('F') => 0x6f + f[1..].parse::<u16>().ok()?,
        c if c.chars().count() == 1 => c.chars().next()? as u16,
        _ => return None,
    };
    Some(Key { vk: code, m })
}

struct Play {
    a: App,
    /// Quanto tempo cada volta do programa levou, e em que linha do roteiro.
    laps: Vec<(Duration, usize)>,
    line: usize,
    /// Segue sem esperar a tela assentar, para pegar um trabalho no meio.
    hasty: bool,
}

impl Play {
    fn turn(&mut self, evs: Vec<Ev>) {
        let t = Instant::now();
        self.a.run(evs);
        self.laps.push((t.elapsed(), self.line));
    }

    /// Deixa o programa trabalhar por um tempo.
    fn wait(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(12));
            self.turn(Vec::new());
        }
    }

    /// Espera as tarefas de fundo terminarem e a tela assentar.
    fn settle(&mut self) {
        if self.hasty {
            return;
        }
        let end = Instant::now() + Duration::from_secs(20);
        let mut calm = 0;
        while calm < 3 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(12));
            self.turn(Vec::new());
            calm = if self.a.jobs.busy() || self.a.ui.animate { 0 } else { calm + 1 };
        }
    }

    /// Texto igual primeiro; se não houver, algum que contenha.
    fn find(&self, s: &str, nth: usize) -> Option<Rect> {
        let log = self.a.ui.log.as_ref()?;
        let same: Vec<Rect> = log.iter().filter(|x| x.0 == s).map(|x| x.1).collect();
        let v = if same.is_empty() { log.iter().filter(|x| x.0.contains(s)).map(|x| x.1).collect() } else { same };
        v.get(nth.saturating_sub(1)).copied()
    }

    fn texts(&self) -> String {
        let mut v: Vec<&str> = self.a.ui.log.iter().flatten().map(|x| x.0.as_str()).filter(|s| !s.trim().is_empty()).collect();
        v.dedup();
        v.join(" | ")
    }

    fn click(&mut self, r: Rect, button: usize, times: usize) {
        let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
        self.turn(vec![Ev::Move(x, y)]);
        for _ in 0..times {
            self.turn(vec![Ev::Down(button, x, y)]);
            self.turn(vec![Ev::Up(button, x, y)]);
        }
    }

    fn step(&mut self, line: &str) -> Result<(), String> {
        let w = words(line);
        let Some(cmd) = w.first() else { return Ok(()) };
        let arg = |i: usize| w.get(i).map(String::as_str).unwrap_or("");
        let num = |i: usize, d: i64| arg(i).parse::<i64>().unwrap_or(d);
        match cmd.as_str() {
            "tamanho" => self.turn(vec![Ev::Size(num(1, 1280) as i32, num(2, 800) as i32)]),
            "zoom" => {
                self.a.set.zoom = arg(1).parse().unwrap_or(1.0);
                self.a.apply_theme();
                self.turn(vec![Ev::Mods]);
                self.settle();
            }
            "tema" => {
                self.a.set.mode = if arg(1) == "claro" { Mode::Light } else { Mode::Dark };
                self.a.apply_theme();
                self.turn(vec![Ev::Mods]);
                self.settle();
            }
            "abrir" => {
                self.a.open_path(arg(1));
                self.settle();
            }
            // "ja clicar ..." faz e segue na hora.
            "ja" => {
                self.hasty = true;
                let r = self.step(&line.trim_start()["ja".len()..]);
                self.hasty = false;
                return r;
            }
            "esperar" => self.wait(num(1, 300) as u64),
            "assentar" => self.settle(),
            "ate" => {
                let end = Instant::now() + Duration::from_millis(num(2, 8000) as u64);
                while self.find(arg(1), 1).is_none() {
                    if Instant::now() > end {
                        return Err(format!("não apareceu \"{}\". Na tela: {}", arg(1), self.texts()));
                    }
                    self.wait(15);
                }
            }
            // O texto do terminal não passa pelas letras da tela: é lido direto dele.
            "ate-terminal" => {
                let end = Instant::now() + Duration::from_millis(num(2, 12000) as u64);
                loop {
                    let s = self.a.now().and_then(|s| s.terms.get(s.term)).map(|t| t.screen()).unwrap_or_default();
                    if s.contains(arg(1)) {
                        break;
                    }
                    if Instant::now() > end {
                        return Err(format!("o terminal não mostrou \"{}\". Nele:\n{}", arg(1), s.trim_end()));
                    }
                    self.wait(15);
                }
            }
            "some" => {
                let end = Instant::now() + Duration::from_millis(num(2, 5000) as u64);
                while self.find(arg(1), 1).is_some() {
                    if Instant::now() > end {
                        return Err(format!("\"{}\" ainda está na tela", arg(1)));
                    }
                    self.wait(15);
                }
            }
            "clicar" | "clicar-direito" | "clicar-meio" | "duplo" => {
                let r = self.find(arg(1), num(2, 1) as usize).ok_or_else(|| format!("não achei \"{}\" para clicar. Na tela: {}", arg(1), self.texts()))?;
                let (b, n) = match cmd.as_str() {
                    "clicar-direito" => (1, 1),
                    "clicar-meio" => (2, 1),
                    "duplo" => (0, 2),
                    _ => (0, 1),
                };
                self.click(r, b, n);
                self.settle();
            }
            // x y e, se quiser, o botão: 1 é o direito.
            "ponto" => {
                self.click(Rect::new(num(1, 0) as i32, num(2, 0) as i32, 1, 1), num(3, 0) as usize, 1);
                self.settle();
            }
            "arrastar" => {
                let (x, y, x2, y2) = (num(1, 0) as i32, num(2, 0) as i32, num(3, 0) as i32, num(4, 0) as i32);
                self.turn(vec![Ev::Move(x, y)]);
                self.turn(vec![Ev::Down(0, x, y)]);
                for i in 1..=8 {
                    self.turn(vec![Ev::Move(x + (x2 - x) * i / 8, y + (y2 - y) * i / 8)]);
                }
                self.turn(vec![Ev::Up(0, x2, y2)]);
                self.settle();
            }
            "colar" => {
                sys::clipboard_set(&line.trim_start()["colar".len()..].trim_start().replace("\\n", "\n"));
                self.turn(vec![Ev::Key(Key { vk: u16::from(b'V'), m: Mods { ctrl: true, ..Mods::default() } })]);
                self.a.ui.inp.mods = Mods::default();
                self.settle();
            }
            "copiado" => {
                let s = sys::clipboard_get().unwrap_or_default();
                if s != arg(1) {
                    return Err(format!("o copiado era \"{s}\""));
                }
            }
            "ritmo" => {
                self.laps.sort_unstable();
                let n = self.laps.len().max(1);
                let ms = |i: usize| self.laps.get(i).map_or(0.0, |d| d.0.as_secs_f64() * 1000.0);
                let sum: Duration = self.laps.iter().map(|l| l.0).sum();
                println!(
                    "ritmo: {n} voltas, média {:.2} ms, 99% até {:.2} ms, pior {:.2} ms",
                    sum.as_secs_f64() * 1000.0 / n as f64,
                    ms(n * 99 / 100),
                    ms(n - 1)
                );
                let worst: Vec<String> = self.laps.iter().rev().take(5).map(|(d, l)| format!("{:.0} ms na linha {l}", d.as_secs_f64() * 1000.0)).collect();
                println!("as mais lentas: {}", worst.join(", "));
                self.laps.clear();
            }
            "mover" => {
                let to = match arg(1).parse::<i32>() {
                    Ok(x) => (x, num(2, 0) as i32),
                    Err(_) => {
                        let r = self.find(arg(1), num(2, 1) as usize).ok_or_else(|| format!("não achei \"{}\"", arg(1)))?;
                        (r.x + r.w / 2, r.y + r.h / 2)
                    }
                };
                self.turn(vec![Ev::Move(to.0, to.1)]);
            }
            "sair-mouse" => self.turn(vec![Ev::Move(-10, -10), Ev::Leave]),
            "rolar" => {
                self.turn(vec![Ev::Wheel(num(1, -3) as f32, 0.0)]);
                self.settle();
            }
            "tecla" => {
                let k = read_key(arg(1)).ok_or_else(|| format!("não conheço a tecla {}", arg(1)))?;
                self.turn(vec![Ev::Key(k)]);
                // Soltou as teclas: sem isto, a próxima rolagem valeria como Ctrl com a roda.
                self.a.ui.inp.mods = Mods::default();
                self.settle();
            }
            "digitar" => {
                let text = line.trim_start()["digitar".len()..].trim_start();
                for c in text.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(text).chars() {
                    self.turn(vec![Ev::Char(c)]);
                }
                self.settle();
            }
            "foto" => {
                // Sem mais nada: a tela toda. Com "x y larg alt escala": só um pedaço, ampliado.
                let (w, h, px) = self.a.ui.g.snapshot();
                let (x, y) = (num(2, 0).clamp(0, i64::from(w) - 1) as i32, num(3, 0).clamp(0, i64::from(h) - 1) as i32);
                let (cw, ch) = ((num(4, i64::from(w)) as i32).clamp(1, w - x), (num(5, i64::from(h)) as i32).clamp(1, h - y));
                let k = num(6, 1).clamp(1, 12) as i32;
                let cut: Vec<u32> = (0..ch * k).flat_map(|r| (0..cw * k).map(move |c| ((y + r / k) * w + x + c / k) as usize)).map(|i| px[i]).collect();
                sys::save_png(Path::new(arg(1)), cw * k, ch * k, &cut).map_err(|e| format!("não gravei a foto: {e}"))?;
            }
            "textos" => println!("{}", self.texts()),
            "terminal" => println!("{}", self.a.now().and_then(|s| s.terms.get(s.term)).map(|t| t.screen()).unwrap_or_default().trim_end()),
            "memoria" => println!("memória: {:.1} MB próprios, {:.1} MB na tela", sys::memory_mb().0, sys::memory_mb().1),
            "diga" => println!("{}", arg(1)),
            c => return Err(format!("não conheço a ordem \"{c}\"")),
        }
        Ok(())
    }
}

/// Devolve o código de saída: zero se tudo deu certo.
pub fn run(file: &str) -> i32 {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("não li o roteiro {file}: {e}");
            return 2;
        }
    };
    let ui = match Ui::new(1280, 800, 1.0, true) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("não consegui preparar a tela: {e}");
            return 2;
        }
    };
    sys::stay_apart();
    let mut a = App::new(ui, 1.0, true);
    a.ui.log = Some(Vec::new());
    a.start(&[]);
    let mut p = Play { a, laps: Vec::new(), line: 0, hasty: false };
    p.turn(Vec::new());
    let code = play(&mut p, &text);
    p.a.spaces.clear();
    crate::term::farewell();
    code
}

fn play(p: &mut Play, text: &str) -> i32 {
    for (n, l) in text.lines().enumerate() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        p.line = n + 1;
        if let Err(e) = p.step(l) {
            eprintln!("linha {}: {l}\n  {e}", n + 1);
            let shot = std::env::temp_dir().join("turbo-roteiro-parou.png");
            let (w, h, px) = p.a.ui.g.snapshot();
            if sys::save_png(&shot, w, h, &px).is_ok() {
                eprintln!("  foto de como estava: {}", shot.display());
            }
            return 1;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separa_as_palavras() {
        assert_eq!(words(r#"ate "Meu texto" 500"#), ["ate", "Meu texto", "500"]);
        assert_eq!(words("  a   b "), ["a", "b"]);
        assert_eq!(words(r#"x """#), ["x", ""]);
    }

    #[test]
    fn le_teclas() {
        let k = read_key("Ctrl+Shift+P").unwrap();
        assert!(k.m.ctrl && k.m.shift && !k.m.alt && k.vk == u16::from(b'P'));
        assert_eq!(read_key("F11").unwrap().vk, 0x7a);
        assert_eq!(read_key("F").unwrap().vk, u16::from(b'F'));
        assert!(read_key("Nada").is_none());
    }
}
