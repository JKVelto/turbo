//! Miolo de edição: linhas, cursor, seleção, desfazer. Serve ao editor, à mensagem de commit e aos campos.

use std::time::Instant;
use unicode_width::UnicodeWidthChar;

/// Linha e byte dentro da linha.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Hash)]
pub struct Pos {
    pub l: usize,
    pub c: usize,
}

pub const fn pos(l: usize, c: usize) -> Pos {
    Pos { l, c }
}

struct Edit {
    at: Pos,
    removed: String,
    inserted: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Run {
    Other,
    Typing,
    Erasing,
}

struct Group {
    id: u64,
    edits: Vec<Edit>,
    before: (Pos, Pos),
    after: (Pos, Pos),
    run: Run,
    when: Instant,
}

pub struct Text {
    pub lines: Vec<String>,
    pub cur: Pos,
    pub anchor: Pos,
    /// Muda a cada alteração.
    pub version: u64,
    /// Menor linha mexida desde a última leitura (para refazer cores só dali em diante).
    pub touched: usize,
    pub tab: usize,
    /// Preencher com tabulação em vez de espaços.
    pub hard_tabs: bool,
    /// Coluna que o cursor tenta manter ao subir e descer.
    pub goal: Option<usize>,
    undo: Vec<Group>,
    redo: Vec<Group>,
    next_id: u64,
    saved: u64,
    open: bool,
}

impl Default for Text {
    fn default() -> Self {
        Self::new("")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Punct,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

/// Sinal que está no texto e não tem desenho: serve para esconder, inverter ou mudar o que está escrito sem ninguém ver.
/// Aqui ele aparece, como `�`. Ficam de fora os que juntam emojis e os que o persa e o hindi usam todo dia.
pub fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0d}' | '\u{e0000}'..='\u{e0fff}')
}

/// Quantas colunas a letra ocupa.
pub fn cols_of(c: char) -> usize {
    if matches!(c, ' '..='~') || unseen(c) { 1 } else { c.width().unwrap_or(0) }
}

pub fn char_cells(c: char, col: usize, tab: usize) -> usize {
    if c == '\t' { tab - col % tab } else { cols_of(c) }
}

impl Text {
    pub fn new(s: &str) -> Self {
        let mut t = Self {
            lines: Vec::new(),
            cur: Pos::default(),
            anchor: Pos::default(),
            version: 1,
            touched: 0,
            tab: 4,
            hard_tabs: false,
            goal: None,
            undo: Vec::new(),
            redo: Vec::new(),
            next_id: 1,
            saved: 0,
            open: false,
        };
        t.load(s);
        t
    }

    /// Troca tudo e esquece o histórico.
    pub fn load(&mut self, s: &str) {
        self.lines = s.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned()).collect();
        self.undo.clear();
        self.redo.clear();
        self.saved = 0;
        self.open = false;
        self.version += 1;
        self.touched = 0;
        self.cur = self.clamp(self.cur);
        self.anchor = self.cur;
        self.goal = None;
    }

    /// Troca o conteúdo como uma alteração normal (dá para desfazer), mantendo o cursor por perto.
    pub fn replace_all_text(&mut self, s: &str) {
        let cur = self.cur;
        self.begin(Run::Other);
        let end = self.end();
        self.splice(pos(0, 0), end, s);
        self.cur = self.clamp(cur);
        self.anchor = self.cur;
        self.commit();
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }
    pub fn is_blank(&self) -> bool {
        self.lines.iter().all(|l| l.trim().is_empty())
    }
    pub fn end(&self) -> Pos {
        let l = self.lines.len() - 1;
        pos(l, self.lines[l].len())
    }
    pub fn clamp(&self, p: Pos) -> Pos {
        let l = p.l.min(self.lines.len() - 1);
        let s = &self.lines[l];
        let mut c = p.c.min(s.len());
        while !s.is_char_boundary(c) {
            c -= 1;
        }
        pos(l, c)
    }

    pub fn dirty(&self) -> bool {
        self.undo.last().map_or(0, |g| g.id) != self.saved
    }
    pub fn mark_saved(&mut self) {
        self.saved = self.undo.last().map_or(0, |g| g.id);
        self.open = false;
    }

    // ---- seleção ----

    pub fn has_sel(&self) -> bool {
        self.cur != self.anchor
    }
    pub fn sel(&self) -> (Pos, Pos) {
        if self.cur < self.anchor { (self.cur, self.anchor) } else { (self.anchor, self.cur) }
    }
    pub fn slice(&self, a: Pos, b: Pos) -> String {
        if a.l == b.l {
            return self.lines[a.l][a.c..b.c].to_owned();
        }
        let mut out = self.lines[a.l][a.c..].to_owned();
        for l in &self.lines[a.l + 1..b.l] {
            out.push('\n');
            out.push_str(l);
        }
        out.push('\n');
        out.push_str(&self.lines[b.l][..b.c]);
        out
    }
    pub fn sel_text(&self) -> String {
        let (a, b) = self.sel();
        self.slice(a, b)
    }
    pub fn select_all(&mut self) {
        self.anchor = pos(0, 0);
        self.cur = self.end();
        self.open = false;
    }
    pub fn set(&mut self, p: Pos, keep: bool) {
        self.cur = self.clamp(p);
        if !keep {
            self.anchor = self.cur;
        }
        self.goal = None;
        self.open = false;
    }
    pub fn word_at(&self, p: Pos) -> (Pos, Pos) {
        let s = &self.lines[p.l];
        let at = s[p.c..].chars().next().or_else(|| s[..p.c].chars().next_back());
        let Some(ch) = at else { return (p, p) };
        let mut k = class(ch);
        // No fim de uma palavra, vale a palavra de trás.
        if k != Class::Word && s[..p.c].chars().next_back().is_some_and(|c| class(c) == Class::Word) {
            k = Class::Word;
        }
        let a = s[..p.c].char_indices().rev().take_while(|x| class(x.1) == k).last().map_or(p.c, |x| x.0);
        let b = p.c + s[p.c..].chars().take_while(|c| class(*c) == k).map(char::len_utf8).sum::<usize>();
        (pos(p.l, a), pos(p.l, b))
    }
    pub fn select_word(&mut self, p: Pos) {
        let (a, b) = self.word_at(self.clamp(p));
        self.anchor = a;
        self.cur = b;
        self.open = false;
    }
    pub fn select_line(&mut self, l: usize) {
        self.anchor = pos(l, 0);
        self.cur = if l + 1 < self.lines.len() { pos(l + 1, 0) } else { pos(l, self.lines[l].len()) };
        self.open = false;
    }

    // ---- movimento ----

    pub fn prev(&self, p: Pos) -> Pos {
        if p.c == 0 {
            return if p.l == 0 { p } else { pos(p.l - 1, self.lines[p.l - 1].len()) };
        }
        let s = &self.lines[p.l];
        let mut c = p.c;
        // Anda junto com acento solto, emoji composto e afins.
        while let Some(ch) = s[..c].chars().next_back() {
            c -= ch.len_utf8();
            let joined = s[..c].ends_with('\u{200d}');
            if cols_of(ch) > 0 && !joined {
                break;
            }
        }
        pos(p.l, c)
    }
    pub fn next(&self, p: Pos) -> Pos {
        let s = &self.lines[p.l];
        if p.c >= s.len() {
            return if p.l + 1 < self.lines.len() { pos(p.l + 1, 0) } else { p };
        }
        let mut c = p.c;
        let mut first = true;
        let mut joined = false;
        for ch in s[p.c..].chars() {
            if !first && !joined && cols_of(ch) > 0 {
                break;
            }
            joined = ch == '\u{200d}';
            c += ch.len_utf8();
            first = false;
        }
        pos(p.l, c)
    }
    pub fn prev_word(&self, p: Pos) -> Pos {
        if p.c == 0 {
            return self.prev(p);
        }
        let s = &self.lines[p.l][..p.c];
        let trimmed = s.trim_end();
        let Some(last) = trimmed.chars().next_back() else { return pos(p.l, 0) };
        let k = class(last);
        let c = trimmed.char_indices().rev().take_while(|x| class(x.1) == k).last().map_or(0, |x| x.0);
        pos(p.l, c)
    }
    pub fn next_word(&self, p: Pos) -> Pos {
        let s = &self.lines[p.l][p.c..];
        if s.is_empty() {
            return self.next(p);
        }
        let skip = s.len() - s.trim_start().len();
        let rest = &s[skip..];
        let Some(first) = rest.chars().next() else { return pos(p.l, self.lines[p.l].len()) };
        let k = class(first);
        let n: usize = rest.chars().take_while(|c| class(*c) == k).map(char::len_utf8).sum();
        pos(p.l, p.c + skip + n)
    }
    /// Início da linha: primeiro no texto, depois na margem.
    pub fn home(&self, p: Pos) -> Pos {
        let s = &self.lines[p.l];
        let first = s.len() - s.trim_start().len();
        pos(p.l, if p.c == first { 0 } else { first })
    }

    /// Coluna na tela (tabulação e letras largas contam certo).
    pub fn cells(&self, p: Pos) -> usize {
        let mut col = 0;
        for ch in self.lines[p.l][..p.c].chars() {
            col += char_cells(ch, col, self.tab);
        }
        col
    }
    /// Caminho inverso: da coluna na tela para o byte da linha.
    pub fn at_cells(&self, l: usize, want: f32) -> usize {
        let mut col = 0;
        for (b, ch) in self.lines[l].char_indices() {
            let w = char_cells(ch, col, self.tab);
            if want < col as f32 + w as f32 / 2.0 {
                return b;
            }
            col += w;
        }
        self.lines[l].len()
    }

    // ---- alteração ----

    fn begin(&mut self, run: Run) {
        let now = Instant::now();
        if self.open
            && run != Run::Other
            && let Some(g) = self.undo.last_mut()
            && g.run == run
            && g.after == (self.cur, self.anchor)
            && now.duration_since(g.when).as_millis() < 1200
        {
            g.when = now;
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.undo.push(Group { id, edits: Vec::new(), before: (self.cur, self.anchor), after: (self.cur, self.anchor), run, when: now });
        if self.undo.len() > 2000 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.open = true;
    }

    fn commit(&mut self) {
        let sel = (self.cur, self.anchor);
        self.goal = None;
        if let Some(g) = self.undo.last_mut() {
            if g.edits.is_empty() {
                self.undo.pop();
                self.open = false;
                return;
            }
            g.after = sel;
            if g.run == Run::Other {
                self.open = false;
            }
        }
    }

    fn apply(&mut self, a: Pos, b: Pos, ins: &str) -> Pos {
        self.version += 1;
        self.touched = self.touched.min(a.l);
        let tail = self.lines[b.l][b.c..].to_owned();
        self.lines[a.l].truncate(a.c);
        let mut parts = ins.split('\n');
        self.lines[a.l].push_str(parts.next().unwrap_or(""));
        let mut news: Vec<String> = parts.map(str::to_owned).collect();
        let end = match news.last() {
            Some(l) => pos(a.l + news.len(), l.len()),
            None => pos(a.l, self.lines[a.l].len()),
        };
        match news.last_mut() {
            Some(l) => l.push_str(&tail),
            None => self.lines[a.l].push_str(&tail),
        }
        self.lines.splice(a.l + 1..=b.l, news);
        end
    }

    /// Troca o trecho `a..b` por `ins`, anotando para desfazer. Devolve onde o texto novo termina.
    fn splice(&mut self, a: Pos, b: Pos, ins: &str) -> Pos {
        let removed = self.slice(a, b);
        if removed.is_empty() && ins.is_empty() {
            return a;
        }
        let end = self.apply(a, b, ins);
        if let Some(g) = self.undo.last_mut() {
            g.edits.push(Edit { at: a, removed, inserted: ins.to_owned() });
        }
        end
    }

    fn after(at: Pos, s: &str) -> Pos {
        match s.rfind('\n') {
            Some(i) => pos(at.l + s.matches('\n').count(), s.len() - i - 1),
            None => pos(at.l, at.c + s.len()),
        }
    }

    pub fn undo(&mut self) -> bool {
        self.open = false;
        let Some(g) = self.undo.pop() else { return false };
        for e in g.edits.iter().rev() {
            self.apply(e.at, Self::after(e.at, &e.inserted), &e.removed);
        }
        (self.cur, self.anchor) = g.before;
        self.redo.push(g);
        self.goal = None;
        true
    }
    pub fn redo(&mut self) -> bool {
        self.open = false;
        let Some(g) = self.redo.pop() else { return false };
        for e in &g.edits {
            self.apply(e.at, Self::after(e.at, &e.removed), &e.inserted);
        }
        (self.cur, self.anchor) = g.after;
        self.undo.push(g);
        self.goal = None;
        true
    }

    /// Escreve no lugar da seleção.
    pub fn insert(&mut self, s: &str) {
        let s = if s.contains('\r') { s.replace("\r\n", "\n").replace('\r', "\n") } else { s.to_owned() };
        let one = s.chars().count() == 1 && s != "\n";
        self.begin(if one && !self.has_sel() { Run::Typing } else { Run::Other });
        let (a, b) = self.sel();
        self.cur = self.splice(a, b, &s);
        self.anchor = self.cur;
        self.commit();
    }

    /// Digitação no editor: fecha parênteses e aspas, e pula o que já está fechado.
    pub fn type_char(&mut self, ch: char) {
        let next = self.lines[self.cur.l][self.cur.c..].chars().next();
        let before = self.lines[self.cur.l][..self.cur.c].chars().next_back();
        let close = match ch {
            '(' => ')',
            '[' => ']',
            '{' => '}',
            '"' => '"',
            '\'' => '\'',
            '`' => '`',
            _ => '\0',
        };
        if self.has_sel() && close != '\0' {
            // Texto escolhido: envolve em vez de apagar.
            let inner = self.sel_text();
            let (a, b) = self.sel();
            self.begin(Run::Other);
            let end = self.splice(a, b, &format!("{ch}{inner}{close}"));
            self.anchor = pos(a.l, a.c + 1);
            self.cur = pos(end.l, end.c - close.len_utf8());
            self.commit();
            return;
        }
        if !self.has_sel() && matches!(ch, ')' | ']' | '}' | '"' | '\'' | '`') && next == Some(ch) {
            self.cur = self.next(self.cur);
            self.anchor = self.cur;
            self.open = false;
            return;
        }
        let free = next.is_none_or(|c| c.is_whitespace() || matches!(c, ')' | ']' | '}' | ',' | ';' | ':' | '>'));
        let quote = matches!(ch, '"' | '\'' | '`');
        let glued = quote && before.is_some_and(|c| class(c) == Class::Word || c == ch);
        if close != '\0' && free && !glued && !self.has_sel() {
            self.begin(Run::Other);
            let mut b = [0u8; 8];
            let n = ch.encode_utf8(&mut b).len();
            let at = self.cur;
            self.splice(at, at, &format!("{ch}{close}"));
            self.cur = pos(at.l, at.c + n);
            self.anchor = self.cur;
            self.commit();
            return;
        }
        let mut b = [0u8; 4];
        self.insert(ch.encode_utf8(&mut b));
    }

    pub fn newline(&mut self) {
        let (a, _) = self.sel();
        let line = &self.lines[a.l];
        let ws = line.len() - line.trim_start().len();
        let mut indent = line[..ws.min(a.c)].to_owned();
        let before = line[..a.c].trim_end().chars().next_back();
        let next = line[a.c..].chars().next();
        let opens = matches!(before, Some('{' | '(' | '['));
        let base = indent.clone();
        if opens {
            indent.push_str(&self.unit());
        }
        self.begin(Run::Other);
        let (a, b) = self.sel();
        self.cur = self.splice(a, b, &format!("\n{indent}"));
        if opens && matches!(next, Some('}' | ')' | ']')) {
            let at = self.cur;
            self.splice(at, at, &format!("\n{base}"));
        }
        self.anchor = self.cur;
        self.commit();
    }

    pub fn unit(&self) -> String {
        if self.hard_tabs { "\t".into() } else { " ".repeat(self.tab) }
    }

    pub fn backspace(&mut self, word: bool) {
        if self.has_sel() {
            self.insert("");
            return;
        }
        let at = self.cur;
        let line = &self.lines[at.l];
        let pair = !word
            && matches!(
                (line[..at.c].chars().next_back(), line[at.c..].chars().next()),
                (Some('('), Some(')')) | (Some('['), Some(']')) | (Some('{'), Some('}')) | (Some('"'), Some('"')) | (Some('\''), Some('\''))
            );
        let from = if word {
            self.prev_word(at)
        } else if at.c > 0 && !self.hard_tabs && line[..at.c].bytes().all(|b| b == b' ') {
            // No recuo, apaga até a parada anterior.
            pos(at.l, (at.c - 1) / self.tab * self.tab)
        } else {
            self.prev(at)
        };
        if from == at {
            return;
        }
        let to = if pair { self.next(at) } else { at };
        self.begin(if pair || word { Run::Other } else { Run::Erasing });
        self.splice(from, to, "");
        self.cur = from;
        self.anchor = from;
        self.commit();
    }

    pub fn delete(&mut self, word: bool) {
        if self.has_sel() {
            self.insert("");
            return;
        }
        let at = self.cur;
        let to = if word { self.next_word(at) } else { self.next(at) };
        if to == at {
            return;
        }
        self.begin(if word { Run::Other } else { Run::Erasing });
        self.splice(at, to, "");
        self.commit();
    }

    /// Linhas cobertas pela seleção.
    fn sel_lines(&self) -> (usize, usize) {
        let (a, b) = self.sel();
        let last = if b.l > a.l && b.c == 0 { b.l - 1 } else { b.l };
        (a.l, last)
    }

    pub fn indent(&mut self) {
        let (a, b) = self.sel();
        if a.l == b.l {
            let unit = if self.hard_tabs { "\t".to_owned() } else { " ".repeat(self.tab - self.cells(a) % self.tab) };
            self.insert(&unit);
            return;
        }
        let (l0, l1) = self.sel_lines();
        let unit = self.unit();
        self.begin(Run::Other);
        for l in l0..=l1 {
            if !self.lines[l].is_empty() {
                self.splice(pos(l, 0), pos(l, 0), &unit);
            }
        }
        let shift = |p: Pos, t: &Self| if p.l >= l0 && p.l <= l1 && p.c > 0 { t.clamp(pos(p.l, p.c + unit.len())) } else { p };
        self.cur = shift(self.cur, self);
        self.anchor = shift(self.anchor, self);
        self.commit();
    }

    pub fn outdent(&mut self) {
        let (l0, l1) = self.sel_lines();
        self.begin(Run::Other);
        let (mut cur, mut anchor) = (self.cur, self.anchor);
        for l in l0..=l1 {
            let s = &self.lines[l];
            let n = if s.starts_with('\t') { 1 } else { s.bytes().take(self.tab).take_while(|b| *b == b' ').count() };
            if n > 0 {
                self.splice(pos(l, 0), pos(l, n), "");
                for p in [&mut cur, &mut anchor] {
                    if p.l == l {
                        p.c = p.c.saturating_sub(n);
                    }
                }
            }
        }
        self.cur = cur;
        self.anchor = anchor;
        self.commit();
    }

    pub fn move_lines(&mut self, down: bool) {
        let (l0, l1) = self.sel_lines();
        if (down && l1 + 1 >= self.lines.len()) || (!down && l0 == 0) {
            return;
        }
        self.begin(Run::Other);
        let block = self.lines[l0..=l1].join("\n");
        let d = if down {
            let next = self.lines[l1 + 1].clone();
            let end = pos(l1 + 1, next.len());
            self.splice(pos(l0, 0), end, &format!("{next}\n{block}"));
            1
        } else {
            let prev = self.lines[l0 - 1].clone();
            let end = pos(l1, self.lines[l1].len());
            self.splice(pos(l0 - 1, 0), end, &format!("{block}\n{prev}"));
            -1
        };
        let go = |p: Pos| pos((p.l as isize + d) as usize, p.c);
        let (c, a) = (go(self.cur), go(self.anchor));
        self.cur = self.clamp(c);
        self.anchor = self.clamp(a);
        self.commit();
    }

    pub fn duplicate_lines(&mut self) {
        let (l0, l1) = self.sel_lines();
        let block = self.lines[l0..=l1].join("\n");
        let n = l1 - l0 + 1;
        self.begin(Run::Other);
        let at = pos(l1, self.lines[l1].len());
        self.splice(at, at, &format!("\n{block}"));
        self.cur = pos(self.cur.l + n, self.cur.c);
        self.anchor = pos(self.anchor.l + n, self.anchor.c);
        self.commit();
    }

    pub fn delete_lines(&mut self) {
        let (l0, l1) = self.sel_lines();
        self.begin(Run::Other);
        let (a, b) = if l1 + 1 < self.lines.len() {
            (pos(l0, 0), pos(l1 + 1, 0))
        } else if l0 > 0 {
            (pos(l0 - 1, self.lines[l0 - 1].len()), pos(l1, self.lines[l1].len()))
        } else {
            (pos(0, 0), pos(l1, self.lines[l1].len()))
        };
        self.splice(a, b, "");
        self.cur = self.clamp(pos(l0, self.cur.c));
        self.anchor = self.cur;
        self.commit();
    }

    /// Liga e desliga o comentário nas linhas escolhidas.
    pub fn toggle_comment(&mut self, mark: (&str, &str)) {
        let (l0, l1) = self.sel_lines();
        let (open, close) = mark;
        let live: Vec<usize> = (l0..=l1).filter(|&l| !self.lines[l].trim().is_empty()).collect();
        if live.is_empty() {
            return;
        }
        let on = live.iter().all(|&l| self.lines[l].trim_start().starts_with(open));
        let col = live.iter().map(|&l| self.lines[l].len() - self.lines[l].trim_start().len()).min().unwrap_or(0);
        self.begin(Run::Other);
        let (mut cur, mut anchor) = (self.cur, self.anchor);
        for l in live {
            if on {
                let s = &self.lines[l];
                let at = s.len() - s.trim_start().len();
                let mut n = open.len();
                if s[at + n..].starts_with(' ') {
                    n += 1;
                }
                if !close.is_empty() && s.trim_end().ends_with(close) {
                    let e = s.trim_end().len();
                    let mut b = e - close.len();
                    if s[..b].ends_with(' ') && b > at + n {
                        b -= 1;
                    }
                    self.splice(pos(l, b), pos(l, e), "");
                }
                self.splice(pos(l, at), pos(l, at + n), "");
                for p in [&mut cur, &mut anchor] {
                    if p.l == l && p.c > at {
                        p.c = p.c.saturating_sub(n).max(at);
                    }
                }
            } else {
                if !close.is_empty() {
                    let e = pos(l, self.lines[l].len());
                    self.splice(e, e, &format!(" {close}"));
                }
                let ins = format!("{open} ");
                self.splice(pos(l, col), pos(l, col), &ins);
                for p in [&mut cur, &mut anchor] {
                    if p.l == l && p.c >= col {
                        p.c += ins.len();
                    }
                }
            }
        }
        self.cur = self.clamp(cur);
        self.anchor = self.clamp(anchor);
        self.commit();
    }

    /// Troca vários trechos de uma vez (de trás para a frente), num passo só de desfazer.
    pub fn replace_many(&mut self, spots: &[(Pos, Pos, String)]) {
        self.begin(Run::Other);
        let mut sorted: Vec<_> = spots.iter().collect();
        sorted.sort_by_key(|s| s.0);
        for (a, b, s) in sorted.iter().rev() {
            self.splice(*a, *b, s);
        }
        self.cur = self.clamp(self.cur);
        self.anchor = self.cur;
        self.commit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digitar_e_desfazer_em_bloco() {
        let mut t = Text::new("");
        for c in "olá mundo".chars() {
            let mut b = [0; 4];
            t.insert(c.encode_utf8(&mut b));
        }
        assert_eq!(t.text(), "olá mundo");
        assert!(t.dirty());
        assert!(t.undo());
        assert_eq!(t.text(), "", "a digitação seguida some de uma vez");
        assert!(!t.dirty());
        assert!(t.redo());
        assert_eq!(t.text(), "olá mundo");
        assert_eq!(t.cur, pos(0, "olá mundo".len()));
    }

    #[test]
    fn letra_que_nao_se_ve_ocupa_uma_coluna() {
        for c in ['\u{202e}', '\u{2066}', '\u{200b}', '\u{fe01}', '\u{e0061}', '\u{e0101}', '\u{1b}', '\0'] {
            assert!(unseen(c) && cols_of(c) == 1, "{c:?}");
        }
        for c in ['a', ' ', 'ç', '世', '😀', '\u{200c}', '\u{200d}', '\u{fe0f}', '\u{301}', '\u{feff}'] {
            assert!(!unseen(c), "{c:?}");
        }
        assert_eq!((cols_of('世'), cols_of('\u{301}'), cols_of('ç'), char_cells('\t', 1, 4)), (2, 0, 1, 3));
        // O cursor para nela, então dá para apagar.
        let t = Text::new("a\u{202e}b");
        assert_eq!((t.next(pos(0, 1)), t.prev(pos(0, 4)), t.cells(pos(0, 5))), (pos(0, 4), pos(0, 1), 3));
    }

    #[test]
    fn colar_varias_linhas_com_crlf() {
        let mut t = Text::new("início fim");
        t.set(pos(0, "início ".len()), false);
        t.insert("a\r\nb\r\nc ");
        assert_eq!(t.lines, vec!["início a", "b", "c fim"]);
        assert_eq!(t.cur, pos(2, 2));
        t.undo();
        assert_eq!(t.lines, vec!["início fim"]);
    }

    #[test]
    fn selecao_atravessando_linhas() {
        let mut t = Text::new("um\ndois\ntrês");
        t.anchor = pos(0, 1);
        t.cur = pos(2, 4);
        assert_eq!(t.sel_text(), "m\ndois\ntrê");
        // Cair no meio de uma letra com acento recua para o começo dela.
        assert_eq!(t.clamp(pos(2, 3)), pos(2, 2));
        t.insert("X");
        assert_eq!(t.lines, vec!["uXs"]);
    }

    #[test]
    fn salvar_marca_o_ponto_certo() {
        let mut t = Text::new("a");
        t.set(pos(0, 1), false);
        t.insert("b");
        t.mark_saved();
        assert!(!t.dirty());
        t.insert("c");
        assert!(t.dirty());
        t.undo();
        assert_eq!(t.text(), "ab");
        assert!(!t.dirty(), "voltou ao que estava salvo");
        t.undo();
        assert!(t.dirty(), "antes do salvo também é diferente do disco");
    }

    #[test]
    fn enter_mantem_o_recuo_e_abre_bloco() {
        let mut t = Text::new("    fn a() {}");
        t.set(pos(0, 12), false);
        t.newline();
        assert_eq!(t.lines, vec!["    fn a() {", "        ", "    }"]);
        assert_eq!(t.cur, pos(1, 8));
    }

    #[test]
    fn fecha_e_pula_parenteses() {
        let mut t = Text::new("");
        t.type_char('(');
        assert_eq!(t.text(), "()");
        t.type_char('x');
        t.type_char(')');
        assert_eq!(t.text(), "(x)");
        assert_eq!(t.cur.c, 3);
        // No meio de palavra a aspa é só uma aspa.
        let mut t = Text::new("d");
        t.set(pos(0, 1), false);
        t.type_char('\'');
        assert_eq!(t.text(), "d'");
    }

    #[test]
    fn envolve_a_selecao() {
        let mut t = Text::new("nome");
        t.select_all();
        t.type_char('"');
        assert_eq!(t.text(), "\"nome\"");
        assert_eq!(t.sel_text(), "nome");
    }

    #[test]
    fn comentar_e_descomentar_volta_igual() {
        let original = "  let a = 1;\n\n    let b = 2;";
        let mut t = Text::new(original);
        t.select_all();
        t.toggle_comment(("//", ""));
        assert_eq!(t.text(), "  // let a = 1;\n\n  //   let b = 2;");
        t.toggle_comment(("//", ""));
        assert_eq!(t.text(), original);
        let mut t = Text::new("<p>oi</p>");
        t.toggle_comment(("<!--", "-->"));
        assert_eq!(t.text(), "<!-- <p>oi</p> -->");
        t.toggle_comment(("<!--", "-->"));
        assert_eq!(t.text(), "<p>oi</p>");
    }

    #[test]
    fn mover_duplicar_e_apagar_linhas() {
        let mut t = Text::new("a\nb\nc");
        t.move_lines(true);
        assert_eq!(t.text(), "b\na\nc");
        assert_eq!(t.cur.l, 1);
        t.move_lines(false);
        assert_eq!(t.text(), "a\nb\nc");
        t.duplicate_lines();
        assert_eq!(t.text(), "a\na\nb\nc");
        t.delete_lines();
        assert_eq!(t.text(), "a\nb\nc");
        t.set(pos(2, 0), false);
        t.delete_lines();
        assert_eq!(t.text(), "a\nb");
        while t.undo() {}
        assert_eq!(t.text(), "a\nb\nc");
    }

    #[test]
    fn palavras_e_acentos() {
        let t = Text::new("ação_rápida = função(x);");
        let p = t.next_word(pos(0, 0));
        assert_eq!(&t.lines[0][..p.c], "ação_rápida");
        assert_eq!(t.prev_word(p), pos(0, 0));
        let (a, b) = t.word_at(pos(0, 3));
        assert_eq!(&t.lines[0][a.c..b.c], "ação_rápida");
        // Letra com acento solto anda inteira.
        let t = Text::new("e\u{301}x");
        assert_eq!(t.next(pos(0, 0)).c, 3);
        assert_eq!(t.prev(pos(0, 3)).c, 0);
        // Família de emoji também.
        let t = Text::new("👨\u{200d}👩\u{200d}👧!");
        let n = t.next(pos(0, 0));
        assert_eq!(&t.lines[0][n.c..], "!");
        assert_eq!(t.prev(n).c, 0);
    }

    #[test]
    fn recuo_com_tabulacao_e_espaco() {
        let mut t = Text::new("a\nb");
        t.select_all();
        t.indent();
        assert_eq!(t.text(), "    a\n    b");
        t.outdent();
        assert_eq!(t.text(), "a\nb");
        let t = Text::new("\tx");
        assert_eq!(t.cells(pos(0, 1)), 4);
        assert_eq!(t.at_cells(0, 4.2), 1);
    }

    #[test]
    fn trocar_varios_trechos_de_uma_vez() {
        let mut t = Text::new("a b a\na");
        let r = |l, c| (pos(l, c), pos(l, c + 1), "longo".to_owned());
        t.replace_many(&[r(0, 0), r(0, 4), r(1, 0)]);
        assert_eq!(t.text(), "longo b longo\nlongo");
        t.undo();
        assert_eq!(t.text(), "a b a\na");
    }

    /// Mil alterações ao acaso: desfazer tudo tem que voltar ao começo, refazer tudo ao fim.
    #[test]
    fn desfazer_e_refazer_nunca_perde_texto() {
        let start = "primeira linha\n\n\tsegunda ção\nfim";
        let mut t = Text::new(start);
        let mut seed = 42u64;
        let mut rnd = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n.max(1)
        };
        for _ in 0..1000 {
            let l = rnd(t.lines.len());
            let c = rnd(t.lines[l].len() + 1);
            t.set(pos(l, c), rnd(3) == 0);
            match rnd(11) {
                0 => t.insert("é"),
                1 => t.insert("linha\nnova\n"),
                2 => t.backspace(false),
                3 => t.backspace(true),
                4 => t.delete(false),
                5 => t.newline(),
                6 => t.indent(),
                7 => t.outdent(),
                8 => t.move_lines(rnd(2) == 0),
                9 => t.toggle_comment(("//", "")),
                _ => t.type_char('{'),
            }
        }
        let end = t.text();
        while t.undo() {}
        assert_eq!(t.text(), start);
        while t.redo() {}
        assert_eq!(t.text(), end);
    }
}
