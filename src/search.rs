//! Procurar em todos os arquivos do projeto. Pula o que o git ignora e mostra os achados conforme aparecem.

use crate::app::{App, Focus, Jobs};
use crate::editor::{decode, make_regex};
use crate::font::Font;
use crate::geom::Rect;
use crate::icon;
use crate::pop::Acts;
use crate::ui::{Align, Cursor, Field, Scroll, Style, Ui, vk};
use regex::Regex;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const MAX_HITS: usize = 5000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub line: usize,
    pub col: usize,
    pub text: String,
    /// Trecho achado, em bytes do `text`.
    pub at: (usize, usize),
}

#[derive(Clone, Debug)]
pub struct Found {
    pub rel: String,
    pub hits: Vec<Hit>,
}

#[derive(Default)]
pub struct Search {
    pub q: Field,
    pub only: Field,
    case: bool,
    word: bool,
    regex: bool,
    pub at: u8,
    found: Vec<Found>,
    total: usize,
    stop: Option<Arc<AtomicBool>>,
    run: u64,
    done_for: Option<String>,
    due: Option<Instant>,
    sc: Scroll,
    folded: HashSet<String>,
    sel: Option<(usize, usize)>,
}

/// "src, *.ts, !test" -> o arquivo passa?
fn passes(only: &str, rel: &str) -> bool {
    let low = rel.to_lowercase();
    let test = |p: &str| {
        let p = p.to_lowercase().replace('\\', "/");
        if let Some(ext) = p.strip_prefix('*') {
            return low.ends_with(ext.trim_end_matches('*'));
        }
        low.contains(p.trim_matches('*'))
    };
    let parts: Vec<&str> = only.split([',', ' ', ';']).filter(|p| !p.is_empty()).collect();
    let (no, yes): (Vec<&&str>, Vec<&&str>) = parts.iter().partition(|p| p.starts_with('!'));
    !no.iter().any(|p| p.len() > 1 && test(&p[1..])) && (yes.is_empty() || yes.iter().any(|p| test(p)))
}

/// Percorre a pasta em paralelo. `out` recebe um arquivo por vez.
pub fn walk(root: &Path, re: &Regex, only: &str, stop: &Arc<AtomicBool>, out: &(dyn Fn(Found) + Sync)) -> usize {
    let count = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 6));
    let w = ignore::WalkBuilder::new(root)
        .hidden(false)
        .follow_links(false)
        .max_filesize(Some(4 << 20))
        .threads(threads)
        .filter_entry(|e| !matches!(e.file_name().to_str(), Some(".git" | "node_modules")))
        .build_parallel();
    w.run(|| {
        Box::new(|e| {
            if stop.load(Ordering::Relaxed) || count.load(Ordering::Relaxed) >= MAX_HITS {
                return ignore::WalkState::Quit;
            }
            let Ok(e) = e else { return ignore::WalkState::Continue };
            if !e.file_type().is_some_and(|t| t.is_file()) {
                return ignore::WalkState::Continue;
            }
            let rel = e.path().strip_prefix(root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
            if !only.is_empty() && !passes(only, &rel) {
                return ignore::WalkState::Continue;
            }
            let Some((s, _)) = std::fs::read(e.path()).ok().and_then(|b| decode(&b)) else { return ignore::WalkState::Continue };
            let mut hits = Vec::new();
            for (n, l) in s.lines().enumerate() {
                for m in re.find_iter(l).filter(|m| !m.is_empty()) {
                    hits.push(cut_around(l, n, m.start(), m.end()));
                    if hits.len() >= 300 {
                        break;
                    }
                }
                if hits.len() >= 300 {
                    break;
                }
            }
            if !hits.is_empty() {
                count.fetch_add(hits.len(), Ordering::Relaxed);
                out(Found { rel, hits });
            }
            ignore::WalkState::Continue
        })
    });
    count.into_inner()
}

/// Guarda só o pedaço da linha em volta do achado.
fn cut_around(l: &str, n: usize, a: usize, b: usize) -> Hit {
    let edge = |mut i: usize| {
        while !l.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let lead = l.len() - l.trim_start().len();
    let from = edge(a.saturating_sub(40).max(lead.min(a)));
    let to = edge((b + 160).min(l.len())).max(b);
    let dots = if from > lead { "…" } else { "" };
    let text = format!("{dots}{}", &l[from..to]);
    let d = dots.len();
    Hit { line: n, col: l[..a].chars().count(), text, at: (a - from + d, b - from + d) }
}

impl Search {
    fn key(&self) -> String {
        format!("{}\0{}\0{}{}{}", self.q.text(), self.only.text(), self.case, self.word, self.regex)
    }

    fn start(&mut self, jobs: &Jobs, id: u32, root: &Path) {
        if let Some(s) = self.stop.take() {
            s.store(true, Ordering::Relaxed);
        }
        self.done_for = Some(self.key());
        self.due = None;
        self.found.clear();
        self.total = 0;
        self.sel = None;
        self.sc.jump(0.0);
        self.run += 1;
        let Some(re) = make_regex(self.q.text(), self.case, self.word, self.regex) else { return };
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        let (run, only, root, jobs2) = (self.run, self.only.text().trim().to_owned(), root.to_owned(), jobs.clone());
        jobs.run(
            move || {
                walk(&root, &re, &only, &stop, &|f| {
                    jobs2.send(Box::new(move |a: &mut App| {
                        if let Some(s) = a.by_id(id).map(|s| &mut s.search)
                            && s.run == run
                        {
                            s.total += f.hits.len();
                            let i = s.found.partition_point(|x| x.rel < f.rel);
                            s.found.insert(i, f);
                        }
                    }));
                })
            },
            move |a, _| {
                if let Some(s) = a.by_id(id).map(|s| &mut s.search)
                    && s.run == run
                {
                    s.stop = None;
                }
            },
        );
    }

    /// Prepara para procurar o texto que estava selecionado.
    pub fn open(&mut self, with: Option<&str>) {
        if let Some(w) = with.filter(|w| !w.is_empty() && !w.contains('\n')) {
            self.q.set(w);
        }
        self.q.select_all();
        self.at = 0;
    }

    pub fn draw(&mut self, ui: &mut Ui, acts: &mut Acts, jobs: &Jobs, id: u32, root: &Path, r: Rect, focused: bool) {
        let mut r = r;
        let mut top = r.cut_top(ui.s(76)).inset(ui.s(8), ui.s(6));
        let mut boxed = |ui: &mut Ui, on: bool| {
            let b = top.cut_top(ui.s(28));
            top.cut_top(ui.s(6));
            let c = if on { ui.t.accent } else { ui.t.border };
            ui.g.round_border(b, ui.s(4), ui.t.paper, c, 1);
            b.inset(ui.s(8), 0)
        };
        if focused && (ui.inp.plain(vk::TAB) || ui.inp.take(vk::TAB, false, true, false)) {
            self.at = 1 - self.at.min(1);
        }
        let mut now = focused && ui.inp.plain(vk::ENTER) && self.sel.is_none();
        let mut b = boxed(ui, focused && self.at == 0);
        for (on, i, tip) in [
            (&mut self.regex, icon::I_REGEX, "Expressão regular"),
            (&mut self.word, icon::I_WHOLE_WORD, "Palavra inteira"),
            (&mut self.case, icon::I_CASE_SENSITIVE, "Diferenciar maiúsculas"),
        ] {
            if ui.icon_btn(b.cut_right(ui.s(24)).centered(ui.s(22), ui.s(22)), i, *on, tip, "") {
                *on = !*on;
                now = true;
            }
        }
        let grab = |a: &mut App| {
            a.focus = Focus::Search;
        };
        if ui.field(b, &mut self.q, focused && self.at == 0, "Procurar no projeto", 14.0) {
            self.at = 0;
            acts.add(grab);
        }
        let b = boxed(ui, focused && self.at == 1);
        if ui.field(b, &mut self.only, focused && self.at == 1, "Só em: src, *.ts, !test", 14.0) {
            self.at = 1;
            acts.add(grab);
        }
        // Procura sozinho pouco depois de parar de digitar.
        if self.done_for.as_ref() != Some(&self.key()) {
            if now {
                self.start(jobs, id, root);
            } else if !ui.inp.text.is_empty() || self.due.is_none() || focused && ui.inp.key.is_some() {
                self.due = Some(ui.now + Duration::from_millis(220));
            }
        }
        if let Some(d) = self.due {
            if self.done_for.as_ref() == Some(&self.key()) {
                self.due = None;
            } else if ui.now >= d {
                self.start(jobs, id, root);
            } else {
                ui.wake_at(d);
            }
        }
        let mut info = r.cut_top(ui.s(24));
        info.cut_left(ui.s(12));
        if self.stop.is_some() {
            ui.spinner(info.cut_right(ui.s(30)), ui.t.muted);
        }
        let bad = !self.q.is_empty() && make_regex(self.q.text(), true, self.word, self.regex).is_none();
        let label = if self.q.is_empty() {
            String::new()
        } else if bad {
            "Expressão inválida".into()
        } else if self.total == 0 {
            if self.stop.is_some() { "Procurando…".into() } else { "Nada encontrado".into() }
        } else {
            let n = if self.total >= MAX_HITS { format!("mais de {MAX_HITS}") } else { self.total.to_string() };
            format!("{n} em {} arquivo{}", self.found.len(), if self.found.len() == 1 { "" } else { "s" })
        };
        let st = ui.small(if bad { ui.t.error } else { ui.t.muted });
        ui.text_in(info, &label, st, Align::Left);

        // Linhas da lista: arquivo, e os achados dele.
        let mut rows: Vec<(usize, Option<usize>)> = Vec::new();
        for (i, f) in self.found.iter().enumerate() {
            rows.push((i, None));
            if !self.folded.contains(&f.rel) {
                rows.extend((0..f.hits.len()).map(|h| (i, Some(h))));
            }
        }
        let rh = ui.s(24);
        let content = rows.len() as i32 * rh + ui.s(20);
        if focused && !rows.is_empty() {
            let at = self.sel.and_then(|s| rows.iter().position(|r| *r == (s.0, Some(s.1))));
            let step = if ui.inp.plain(vk::DOWN) { 1 } else { -i32::from(ui.inp.plain(vk::UP)) };
            if step != 0 {
                let mut i = at.map_or(-1, |a| a as i32) + step;
                while (0..rows.len() as i32).contains(&i) && rows[i as usize].1.is_none() {
                    i += step;
                }
                if let Some((f, Some(h))) = usize::try_from(i).ok().and_then(|i| rows.get(i).copied()) {
                    self.sel = Some((f, h));
                    self.sc.reveal((i * rh - rh) as f32, ((i + 2) * rh) as f32, r.h as f32);
                    self.open_hit(acts, f, h, false);
                } else if i < 0 {
                    self.sel = None;
                }
            }
            if ui.inp.plain(vk::ENTER)
                && let Some((f, h)) = self.sel
            {
                self.open_hit(acts, f, h, true);
            }
        }
        let off = ui.scroll(&mut self.sc, r, content);
        ui.g.push_clip(r);
        let first = (off / rh) as usize;
        let mut fold = None;
        for (i, &(fi, hi)) in rows.iter().enumerate().skip(first).take((r.h / rh) as usize + 2) {
            let b = Rect::new(r.x, r.y + i as i32 * rh - off, r.w, rh);
            let f = &self.found[fi];
            let sel = hi.is_some_and(|h| self.sel == Some((fi, h)));
            if sel {
                ui.g.round(b.inset(ui.s(4), 0), ui.s(4), ui.t.active);
            } else if ui.over(b) {
                ui.g.round(b.inset(ui.s(4), 0), ui.s(4), ui.t.hover);
                ui.cursor = Cursor::Hand;
            }
            let mut c = b.inset(ui.s(10), 0);
            let Some(h) = hi else {
                let open = !self.folded.contains(&f.rel);
                ui.icon(c.cut_left(ui.s(16)), if open { icon::I_CHEVRON_DOWN } else { icon::I_CHEVRON_RIGHT }, 13, ui.t.muted);
                let (dir, name) = f.rel.rsplit_once('/').unwrap_or(("", &f.rel));
                ui.file_icon(c.cut_left(ui.s(18)), icon::for_file(name), false);
                c.cut_left(ui.s(4));
                let sm = ui.small(ui.t.faint);
                let n = f.hits.len().to_string();
                let w = ui.width(&n, sm);
                ui.text_in(c.cut_right(w + ui.s(4)), &n, sm, Align::Right);
                let st = ui.st(ui.t.text);
                let w = ui.text_in(c, name, st, Align::Left);
                c.cut_left(w + ui.s(8));
                ui.text_tail(c, dir, sm);
                if ui.clicked(b) {
                    fold = Some(f.rel.clone());
                }
                continue;
            };
            c.cut_left(ui.s(22));
            let hit = &f.hits[h];
            let mono = Style { font: Font::Mono, size: 12.0, color: ui.t.muted };
            let sh = ui.shape(&hit.text, mono);
            let (x0, x1) = (sh.x_at(hit.at.0) as i32, sh.x_at(hit.at.1) as i32);
            ui.g.push_clip(c);
            ui.g.round(Rect::new(c.x + x0 - 1, b.y + ui.s(3), x1 - x0 + 2, rh - ui.s(6)), ui.s(2), ui.t.find);
            let base = ui.base(b.cy(), 12.0);
            ui.g.text(c.x as f32, base, &sh, ui.t.text);
            ui.g.pop_clip();
            ui.tip(b, &format!("linha {}", hit.line + 1), "");
            if ui.pressed(b) {
                self.sel = Some((fi, h));
                self.open_hit(acts, fi, h, ui.inp.clicks > 1);
                acts.add(|a| a.focus = Focus::Search);
            }
        }
        ui.g.pop_clip();
        ui.scrollbar(0x5ea_4c40, &mut self.sc, r, content);
        if let Some(f) = fold
            && !self.folded.remove(&f)
        {
            self.folded.insert(f);
        }
    }

    fn open_hit(&self, acts: &mut Acts, f: usize, h: usize, keep: bool) {
        let Some(f) = self.found.get(f) else { return };
        let (rel, line, col, len) = (f.rel.clone(), f.hits[h].line, f.hits[h].col, f.hits[h].at.1 - f.hits[h].at.0);
        acts.add(move |a| {
            let Some(p) = a.now().map(|s| s.path.join(rel.replace('/', "\\"))) else { return };
            a.open_file(&p, Some((line, col)), keep);
            if let Some(e) = a.now_mut().and_then(crate::space::Space::editor) {
                let from = e.t.cur;
                let to = e.t.clamp(crate::text::pos(from.l, from.c + len));
                e.select(from, to);
            }
            a.focus = if keep { Focus::Tab } else { Focus::Search };
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn filtro_de_arquivos() {
        assert!(passes("*.ts", "src/a.ts"));
        assert!(!passes("*.ts", "src/a.rs"));
        assert!(passes("src, *.md", "LEIA.md"));
        assert!(!passes("src !test", "src/test/a.ts"));
        assert!(passes("!test", "src/a.ts"));
    }

    #[test]
    fn procura_pulando_o_que_o_git_ignora() {
        let d = std::env::temp_dir().join(format!("turbo-procura-{}", std::process::id()));
        for (f, c) in [
            (".git/config", "agulha"),
            (".gitignore", "saida/\n"),
            ("saida/x.txt", "agulha"),
            ("src/a.txt", "nada\n   a Agulha e a agulha\n"),
            ("ção.md", "agulha"),
        ] {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, c).unwrap();
        }
        let re = make_regex("agulha", false, false, false).unwrap();
        let got = Mutex::new(Vec::new());
        let n = walk(&d, &re, "", &Arc::default(), &|f| got.lock().unwrap().push(f));
        let mut got = got.into_inner().unwrap();
        got.sort_by(|a, b| a.rel.cmp(&b.rel));
        assert_eq!(n, 3);
        assert_eq!(got.iter().map(|f| f.rel.as_str()).collect::<Vec<_>>(), ["src/a.txt", "ção.md"]);
        let h = &got[0].hits[0];
        assert_eq!((h.line, h.col, &h.text[h.at.0..h.at.1]), (1, 5, "Agulha"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn corte_de_linha_comprida_mantem_o_achado() {
        let l = format!("{}ção agulha {}", "é".repeat(200), "x".repeat(500));
        let a = l.find("agulha").unwrap();
        let h = cut_around(&l, 0, a, a + 6);
        assert_eq!(&h.text[h.at.0..h.at.1], "agulha");
        assert!(h.text.len() < 400);
    }
}
