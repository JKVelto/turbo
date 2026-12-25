//! Cores do código. Um leitor por linha, rápido e simples: não entende a linguagem inteira,
//! mas pinta comentário, texto, palavra-chave, número, função e tipo no lugar certo.

use crate::geom::Color;
use crate::theme::Theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tok {
    #[default]
    Plain,
    Comment,
    Keyword,
    Str,
    Number,
    Constant,
    Function,
    Kind,
    Property,
    Operator,
    Punct,
    Tag,
    Title,
    Escape,
    Bold,
    Italic,
    Added,
    Removed,
}

impl Tok {
    pub fn color(self, t: &Theme) -> Color {
        let s = &t.syn;
        match self {
            Tok::Plain | Tok::Bold | Tok::Italic => t.code,
            Tok::Comment => s.comment,
            Tok::Keyword => s.keyword,
            Tok::Str => s.string,
            Tok::Number => s.number,
            Tok::Constant => s.constant,
            Tok::Function => s.function,
            Tok::Kind => s.kind,
            Tok::Property => s.property,
            Tok::Operator => s.operator,
            Tok::Punct => s.punct,
            Tok::Tag => s.tag,
            Tok::Title => s.title,
            Tok::Escape => s.escape,
            Tok::Added => t.added,
            Tok::Removed => t.deleted,
        }
    }
}

/// O que ficou aberto no fim de uma linha. Zero: nada.
/// Byte 0: modo; byte 1: profundidade ou qual texto; byte 2: linguagem de dentro (HTML e Markdown).
pub type State = u32;

const M_COMMENT: u32 = 1;
const M_STRING: u32 = 2;
const M_TAG: u32 = 3;
const M_FENCE: u32 = 4;
const M_FRONT: u32 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Family {
    Code,
    Json,
    Yaml,
    Toml,
    Css,
    Markup,
    Markdown,
    Diff,
    Plain,
}

struct Text {
    open: &'static str,
    close: &'static str,
    multi: bool,
    escape: bool,
}

pub struct Lang {
    pub name: &'static str,
    family: Family,
    /// Marcas para comentar uma linha: abre e fecha.
    pub mark: (&'static str, &'static str),
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    texts: &'static [Text],
    words: &'static str,
    constants: &'static str,
    kinds: &'static str,
    no_case: bool,
    /// Variáveis começam com cifrão.
    dollar: bool,
    jsx: bool,
    pub tab: usize,
}

const fn t(open: &'static str, close: &'static str, multi: bool, escape: bool) -> Text {
    Text { open, close, multi, escape }
}

const BASE: Lang = Lang {
    name: "Texto",
    family: Family::Plain,
    mark: ("# ", ""),
    line: &[],
    block: None,
    texts: &[],
    words: "",
    constants: "",
    kinds: "",
    no_case: false,
    dollar: false,
    jsx: false,
    tab: 4,
};
const C_LIKE: Lang = Lang { family: Family::Code, mark: ("// ", ""), line: &["//"], block: Some(("/*", "*/")), ..BASE };

const JS_WORDS: &str = "abstract as async await break case catch class const continue debugger declare default delete do else enum export extends finally for from function get if implements import in infer instanceof interface is keyof let module namespace new of override package private protected public readonly return satisfies set static super switch throw try type typeof var void while with yield";
const JS_CONST: &str = "true false null undefined NaN Infinity this globalThis";
const JS_KINDS: &str = "string number boolean any unknown never object symbol bigint";

static LANGS: [Lang; 31] = [
    BASE,
    Lang {
        name: "TypeScript",
        words: JS_WORDS,
        constants: JS_CONST,
        kinds: JS_KINDS,
        texts: &[t("`", "`", true, true), t("\"", "\"", false, true), t("'", "'", false, true)],
        jsx: true,
        tab: 2,
        ..C_LIKE
    },
    Lang {
        name: "JavaScript",
        words: JS_WORDS,
        constants: JS_CONST,
        kinds: "",
        texts: &[t("`", "`", true, true), t("\"", "\"", false, true), t("'", "'", false, true)],
        jsx: true,
        tab: 2,
        ..C_LIKE
    },
    Lang {
        name: "Rust",
        words: "as async await break const continue crate dyn else enum extern fn for if impl in let loop match mod move mut pub ref return static struct super trait type union unsafe use where while",
        constants: "true false self Self None Some Ok Err",
        kinds: "bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize",
        texts: &[t("r##\"", "\"##", true, false), t("r#\"", "\"#", true, false), t("\"", "\"", true, true)],
        ..C_LIKE
    },
    Lang {
        name: "Python",
        family: Family::Code,
        words: "and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return try while with yield",
        constants: "True False None self cls",
        kinds: "int float str bool list dict set tuple bytes object",
        line: &["#"],
        texts: &[t("\"\"\"", "\"\"\"", true, true), t("'''", "'''", true, true), t("\"", "\"", false, true), t("'", "'", false, true)],
        ..BASE
    },
    Lang {
        name: "JSON",
        family: Family::Json,
        mark: ("// ", ""),
        line: &["//"],
        block: Some(("/*", "*/")),
        constants: "true false null",
        texts: &[t("\"", "\"", false, true)],
        tab: 2,
        ..BASE
    },
    Lang { name: "HTML", family: Family::Markup, mark: ("<!-- ", " -->"), block: Some(("<!--", "-->")), tab: 2, ..BASE },
    Lang { name: "XML", family: Family::Markup, mark: ("<!-- ", " -->"), block: Some(("<!--", "-->")), tab: 2, ..BASE },
    Lang { name: "Vue", family: Family::Markup, mark: ("<!-- ", " -->"), block: Some(("<!--", "-->")), tab: 2, ..BASE },
    Lang {
        name: "CSS",
        family: Family::Css,
        mark: ("/* ", " */"),
        block: Some(("/*", "*/")),
        texts: &[t("\"", "\"", false, true), t("'", "'", false, true)],
        tab: 2,
        ..BASE
    },
    Lang {
        name: "SCSS",
        family: Family::Css,
        mark: ("// ", ""),
        line: &["//"],
        block: Some(("/*", "*/")),
        texts: &[t("\"", "\"", false, true), t("'", "'", false, true)],
        tab: 2,
        ..BASE
    },
    Lang { name: "Markdown", family: Family::Markdown, mark: ("<!-- ", " -->"), tab: 2, ..BASE },
    Lang {
        name: "TOML",
        family: Family::Toml,
        line: &["#"],
        constants: "true false",
        texts: &[t("\"\"\"", "\"\"\"", true, true), t("'''", "'''", true, false), t("\"", "\"", false, true), t("'", "'", false, false)],
        ..BASE
    },
    Lang {
        name: "INI",
        family: Family::Toml,
        mark: ("; ", ""),
        line: &["#", ";"],
        constants: "true false yes no on off",
        texts: &[t("\"", "\"", false, true)],
        ..BASE
    },
    Lang {
        name: "YAML",
        family: Family::Yaml,
        line: &["#"],
        constants: "true false null yes no on off",
        texts: &[t("\"", "\"", false, true), t("'", "'", false, false)],
        tab: 2,
        ..BASE
    },
    Lang {
        name: "SQL",
        family: Family::Code,
        mark: ("-- ", ""),
        line: &["--"],
        block: Some(("/*", "*/")),
        words: "add all alter and any as asc auto_increment begin between by cascade case check column commit constraint create cross cursor database declare default delete desc distinct drop each else end except exec execute exists explain fetch for foreign from full function grant group having if in index inner insert intersect into is join key language left like limit natural not of offset on or order outer over partition primary procedure recursive references replace returning returns revoke right rollback row rows schema select sequence set table temporary then to transaction trigger truncate union unique update using values view when where while with",
        constants: "null true false current_date current_time current_timestamp",
        kinds: "bigint binary blob boolean char date datetime decimal double enum float int integer json jsonb money numeric real serial smallint text time timestamp timestamptz tinyint uuid varchar",
        texts: &[t("'", "'", true, false), t("\"", "\"", false, false)],
        no_case: true,
        ..BASE
    },
    Lang {
        name: "Shell",
        family: Family::Code,
        words: "alias break case cd continue declare do done echo elif else esac eval exec exit export fi for function if in local read readonly return set shift source then trap unset until while",
        constants: "true false",
        line: &["#"],
        texts: &[t("\"", "\"", true, true), t("'", "'", true, false), t("`", "`", false, true)],
        dollar: true,
        tab: 2,
        ..BASE
    },
    Lang {
        name: "PowerShell",
        family: Family::Code,
        block: Some(("<#", "#>")),
        words: "begin break catch class continue data do dynamicparam else elseif end enum exit filter finally for foreach from function hidden if in param process return static switch throw trap try until using while",
        constants: "",
        line: &["#"],
        texts: &[t("@\"", "\"@", true, false), t("@'", "'@", true, false), t("\"", "\"", true, false), t("'", "'", true, false)],
        no_case: true,
        dollar: true,
        ..BASE
    },
    Lang {
        name: "Batch",
        family: Family::Code,
        mark: ("rem ", ""),
        line: &["rem ", "REM ", "::"],
        words: "call cd cls copy defined del dir do echo else endlocal errorlevel exist exit for goto if in md mkdir move not off on pause popd pushd rd ren rmdir set setlocal shift start title type",
        texts: &[t("\"", "\"", false, false)],
        no_case: true,
        ..BASE
    },
    Lang {
        name: "Go",
        words: "break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var",
        constants: "true false nil iota",
        kinds: "any bool byte complex64 complex128 error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr",
        texts: &[t("`", "`", true, false), t("\"", "\"", false, true), t("'", "'", false, true)],
        ..C_LIKE
    },
    Lang {
        name: "C",
        words: "alignas alignof auto break case catch class concept const constexpr continue co_await co_return co_yield decltype default delete do else enum explicit export extern final for friend goto if inline mutable namespace new noexcept operator override private protected public register requires return sizeof static static_assert struct switch template this throw try typedef typename union using virtual volatile while",
        constants: "true false nullptr NULL",
        kinds: "bool char double float int long short signed size_t uint8_t uint16_t uint32_t uint64_t int8_t int16_t int32_t int64_t unsigned void wchar_t",
        texts: &[t("\"", "\"", false, true), t("'", "'", false, true)],
        ..C_LIKE
    },
    Lang {
        name: "C#",
        words: "abstract as async await base break case catch checked class const continue default delegate do else enum event explicit extern finally fixed for foreach get goto if implicit in init interface internal is lock namespace new operator out override params partial private protected public readonly record ref return sealed set sizeof stackalloc static struct switch throw try typeof unchecked unsafe using var virtual volatile when where while yield",
        constants: "true false null this",
        kinds: "bool byte char decimal double dynamic float int long nint object sbyte short string uint ulong ushort void",
        texts: &[t("\"\"\"", "\"\"\"", true, false), t("@\"", "\"", true, false), t("\"", "\"", false, true), t("'", "'", false, true)],
        ..C_LIKE
    },
    Lang {
        name: "Java",
        words: "abstract assert break case catch class companion const continue data default do else enum extends final finally for fun goto if implements import in instanceof interface internal is lateinit native new object open override package permits private protected public record return sealed static strictfp super suspend switch synchronized throw throws transient try typealias val var volatile when while yield",
        constants: "true false null this it",
        kinds: "boolean byte char double float int long short void Boolean Int Long String Unit",
        texts: &[t("\"\"\"", "\"\"\"", true, false), t("\"", "\"", false, true), t("'", "'", false, true)],
        ..C_LIKE
    },
    Lang {
        name: "PHP",
        words: "abstract and array as break callable case catch class clone const continue declare default do echo else elseif empty enddeclare endfor endforeach endif endswitch endwhile enum exit extends final finally fn for foreach function global goto if implements include include_once instanceof insteadof interface isset list match namespace new or print private protected public readonly require require_once return static switch throw trait try unset use var while xor yield",
        constants: "true false null self parent TRUE FALSE NULL",
        kinds: "bool float int iterable mixed object string void",
        line: &["//", "#"],
        texts: &[t("\"", "\"", true, true), t("'", "'", true, true)],
        dollar: true,
        ..C_LIKE
    },
    Lang {
        name: "Swift",
        words: "abstract as associatedtype async await break case catch class continue covariant default defer deinit do dynamic else enum export extends extension external factory fallthrough fileprivate final finally for func get guard hide if implements import in indirect init inout interface internal is late lazy let library mixin mutating nil on open operator override part private protocol public rethrows return required sealed self set show some static struct subscript super switch sync throw throws try typealias typedef unowned var weak when where while with yield",
        constants: "true false nil null this self",
        kinds: "Any Bool Character Double Float Int String Void bool double dynamic int num void",
        texts: &[t("\"\"\"", "\"\"\"", true, true), t("'''", "'''", true, true), t("\"", "\"", false, true), t("'", "'", false, true)],
        ..C_LIKE
    },
    Lang {
        name: "Ruby",
        family: Family::Code,
        words: "alias and begin break case class def defined do else elsif end ensure extend for if in include module next not or private protected public raise redo require require_relative rescue retry return super then undef unless until when while yield",
        constants: "true false nil self",
        line: &["#"],
        texts: &[t("\"", "\"", true, true), t("'", "'", true, true)],
        tab: 2,
        ..BASE
    },
    Lang {
        name: "Lua",
        family: Family::Code,
        mark: ("-- ", ""),
        line: &["--"],
        block: Some(("--[[", "]]")),
        words: "and break do else elseif end for function goto if in local not or repeat return then until while",
        constants: "true false nil self",
        texts: &[t("[[", "]]", true, false), t("\"", "\"", false, true), t("'", "'", false, true)],
        ..BASE
    },
    Lang {
        name: "Dockerfile",
        family: Family::Code,
        words: "add arg as cmd copy entrypoint env expose from healthcheck label maintainer onbuild run shell stopsignal user volume workdir",
        line: &["#"],
        texts: &[t("\"", "\"", false, true), t("'", "'", false, false)],
        no_case: true,
        dollar: true,
        ..BASE
    },
    Lang { name: "Env", family: Family::Toml, line: &["#"], constants: "true false", texts: &[t("\"", "\"", false, true), t("'", "'", false, false)], ..BASE },
    Lang { name: "Diff", family: Family::Diff, ..BASE },
    Lang {
        name: "GraphQL",
        family: Family::Code,
        line: &["#"],
        words: "directive enum extend fragment implements input interface mutation on query repeatable scalar schema subscription type union generator datasource model",
        constants: "true false null",
        kinds: "Boolean Float ID Int String DateTime Json Decimal BigInt",
        texts: &[t("\"\"\"", "\"\"\"", true, false), t("\"", "\"", false, true)],
        tab: 2,
        ..BASE
    },
];

pub fn by_name(name: &str) -> &'static Lang {
    LANGS.iter().find(|l| l.name == name).unwrap_or(&LANGS[0])
}

pub fn for_path(file: &str) -> &'static Lang {
    let low = file.to_lowercase();
    let ext = low.rsplit_once('.').map_or("", |e| e.1);
    if low.starts_with("dockerfile") || low.starts_with("containerfile") {
        return by_name("Dockerfile");
    }
    if low.starts_with(".env") || ext == "env" {
        return by_name("Env");
    }
    let n = match ext {
        "ts" | "tsx" | "mts" | "cts" => "TypeScript",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "rs" => "Rust",
        "py" | "pyw" | "pyi" => "Python",
        "json" | "jsonc" | "json5" | "webmanifest" | "map" | "ipynb" => "JSON",
        "html" | "htm" | "astro" => "HTML",
        "xml" | "svg" | "xaml" | "csproj" | "plist" | "xsd" | "xsl" => "XML",
        "vue" | "svelte" => "Vue",
        "css" => "CSS",
        "scss" | "sass" | "less" => "SCSS",
        "md" | "mdx" | "markdown" => "Markdown",
        "toml" | "lock" if low != "yarn.lock" && low != "package-lock.json" => "TOML",
        "ini" | "cfg" | "conf" | "properties" | "editorconfig" | "gitconfig" | "url" => "INI",
        "yml" | "yaml" => "YAML",
        "sql" => "SQL",
        "sh" | "bash" | "zsh" | "fish" | "bashrc" => "Shell",
        "ps1" | "psm1" | "psd1" => "PowerShell",
        "bat" | "cmd" => "Batch",
        "go" => "Go",
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "ino" | "glsl" | "hlsl" | "wgsl" => "C",
        "cs" => "C#",
        "java" | "kt" | "kts" | "scala" | "groovy" | "gradle" => "Java",
        "php" | "phtml" => "PHP",
        "swift" | "dart" => "Swift",
        "rb" | "rake" | "gemspec" => "Ruby",
        "lua" => "Lua",
        "diff" | "patch" => "Diff",
        "graphql" | "gql" | "prisma" => "GraphQL",
        "gitignore" | "gitattributes" | "dockerignore" | "npmrc" | "prettierignore" | "eslintignore" => "INI",
        _ => match low.as_str() {
            "makefile" | "justfile" => "Shell",
            "gemfile" | "rakefile" => "Ruby",
            _ => "Texto",
        },
    };
    by_name(n)
}

/// Trechos pintados de uma linha: (byte onde começa, tipo). Vale até o começo do próximo.
pub type Spans = Vec<(u32, Tok)>;

struct Pen<'a> {
    s: &'a str,
    b: &'a [u8],
    i: usize,
    out: &'a mut Spans,
}

impl Pen<'_> {
    fn put(&mut self, at: usize, k: Tok) {
        match self.out.last_mut() {
            Some(l) if l.0 as usize == at => l.1 = k,
            Some(l) if l.1 == k => {}
            _ => self.out.push((at as u32, k)),
        }
    }
    fn at(&self, p: &str) -> bool {
        self.b[self.i..].starts_with(p.as_bytes())
    }
    fn peek(&self, n: usize) -> u8 {
        self.b.get(self.i + n).copied().unwrap_or(0)
    }
    /// Avança até depois de `end`. Devolve se achou.
    fn until(&mut self, end: &str, escape: bool) -> bool {
        while self.i < self.b.len() {
            if escape && self.b[self.i] == b'\\' {
                self.i += 1;
                // Pula a letra inteira depois da barra, mesmo com acento.
                self.i += self.s.get(self.i..).and_then(|r| r.chars().next()).map_or(1, char::len_utf8);
                continue;
            }
            if self.at(end) {
                self.i += end.len();
                return true;
            }
            self.i += 1;
        }
        self.i = self.b.len();
        false
    }
}

fn listed(list: &str, w: &str, no_case: bool) -> bool {
    !list.is_empty() && list.split(' ').any(|x| if no_case { x.eq_ignore_ascii_case(w) } else { x == w })
}

const fn word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Pinta uma linha. Recebe o que ficou aberto na anterior e devolve o que fica aberto para a próxima.
pub fn paint(l: &'static Lang, s: &str, st: State, out: &mut Spans) -> State {
    out.clear();
    // Linha gigante (arquivo compactado): pinta só o começo.
    let cut = if s.len() > 4000 { (0..=4000).rev().find(|i| s.is_char_boundary(*i)).unwrap_or(0) } else { s.len() };
    let s = &s[..cut];
    let mut p = Pen { s, b: s.as_bytes(), i: 0, out };
    match l.family {
        Family::Plain => st,
        Family::Diff => {
            let k = match p.b.first() {
                Some(b'+') => Tok::Added,
                Some(b'-') => Tok::Removed,
                Some(b'@') => Tok::Kind,
                Some(b' ') | None => Tok::Plain,
                _ => Tok::Comment,
            };
            p.put(0, k);
            0
        }
        Family::Markdown => markdown(&mut p, st),
        Family::Markup => markup(&mut p, l, st),
        _ => code(&mut p, l, st),
    }
}

/// Anda até fechar o comentário. Devolve quantos continuam abertos (em Rust um pode conter outro).
fn block_comment(p: &mut Pen, l: &Lang, mut depth: u32) -> u32 {
    let (open, close) = l.block.unwrap_or(("\0", "\0"));
    while p.i < p.b.len() && depth > 0 {
        if p.at(close) {
            p.i += close.len();
            depth -= 1;
        } else if l.name == "Rust" && p.at(open) {
            p.i += open.len();
            depth = (depth + 1).min(200);
        } else {
            p.i += 1;
        }
    }
    depth
}

fn code(p: &mut Pen, l: &'static Lang, mut st: State) -> State {
    // Fecha o que veio aberto.
    match st & 0xff {
        M_COMMENT => {
            p.put(0, Tok::Comment);
            let depth = block_comment(p, l, st >> 8 & 0xff);
            if depth > 0 {
                return M_COMMENT | depth << 8;
            }
            st = 0;
        }
        M_STRING => {
            let Some(x) = l.texts.get((st >> 8 & 0xff) as usize) else { return 0 };
            p.put(0, Tok::Str);
            if !p.until(x.close, x.escape) {
                return st;
            }
            st = 0;
        }
        _ => {}
    }
    let _ = st;
    let mut prev = 0u8;
    let mut first = true;
    while p.i < p.b.len() {
        let (i, b) = (p.i, p.b[p.i]);
        if b == b' ' || b == b'\t' {
            p.i += 1;
            continue;
        }
        if let Some((open, _)) = l.block
            && p.at(open)
        {
            p.put(i, Tok::Comment);
            p.i += open.len();
            let depth = block_comment(p, l, 1);
            if depth > 0 {
                return M_COMMENT | depth << 8;
            }
            p.put(p.i, Tok::Plain);
            continue;
        }
        let comment = l.line.iter().any(|m| p.at(m));
        // "#" só é comentário no começo ou depois de espaço (senão pega cor em CSS e "$#" no shell).
        let glued = b == b'#' && i > 0 && !matches!(p.b[i - 1], b' ' | b'\t' | b';' | b')' | b'}');
        if comment && !glued {
            p.put(i, Tok::Comment);
            return 0;
        }
        if l.family == Family::Toml && first && b == b'[' {
            p.put(i, Tok::Title);
            p.i = p.b.len();
            return 0;
        }
        if let Some((n, x)) = l.texts.iter().enumerate().find(|(_, x)| p.at(x.open)) {
            // Apóstrofo em Rust também marca tempo de vida ('a); lá texto com ' nem está na lista.
            p.put(i, Tok::Str);
            p.i += x.open.len();
            if !p.until(x.close, x.escape) {
                return if x.multi { M_STRING | (n as u32) << 8 } else { 0 };
            }
            let key = l.family == Family::Json && p.s[p.i..].trim_start().starts_with(':');
            if key || l.family == Family::Yaml && p.s[p.i..].starts_with(':') {
                p.put(i, Tok::Property);
            }
            p.put(p.i, Tok::Plain);
            prev = b'"';
            first = false;
            continue;
        }
        if l.name == "Rust" && b == b'\'' {
            // 'x' ou '\n' é letra; 'nome é tempo de vida.
            let r = &p.s[i + 1..];
            let mut c = r.chars();
            let one = c.next();
            let len = if one == Some('\\') { r[1..].find('\'').map(|e| e + 3) } else { one.filter(|_| c.next() == Some('\'')).map(|o| o.len_utf8() + 2) };
            if let Some(n) = len {
                p.put(i, Tok::Str);
                p.i += n;
            } else {
                p.put(i, Tok::Kind);
                p.i += 1;
                while p.i < p.b.len() && word_byte(p.b[p.i]) {
                    p.i += 1;
                }
            }
            p.put(p.i, Tok::Plain);
            prev = b'"';
            continue;
        }
        if b.is_ascii_digit() || b == b'.' && p.peek(1).is_ascii_digit() && !word_byte(prev) {
            p.put(i, Tok::Number);
            while p.i < p.b.len() && (word_byte(p.b[p.i]) || p.b[p.i] == b'.' && p.peek(1) != b'.' && !p.peek(1).is_ascii_alphabetic()) {
                p.i += 1;
            }
            if l.family == Family::Css && p.peek(0) == b'%' {
                p.i += 1;
            }
            p.put(p.i, Tok::Plain);
            prev = b'0';
            first = false;
            continue;
        }
        if l.family == Family::Css && b == b'#' && p.peek(1).is_ascii_hexdigit() && prev != 0 {
            p.put(i, Tok::Number);
            p.i += 1;
            while p.i < p.b.len() && word_byte(p.b[p.i]) {
                p.i += 1;
            }
            p.put(p.i, Tok::Plain);
            continue;
        }
        if b == b'$' && l.dollar && (word_byte(p.peek(1)) || p.peek(1) == b'{') {
            p.put(i, Tok::Property);
            p.i += 1;
            if p.peek(0) == b'{' {
                p.until("}", false);
            }
            while p.i < p.b.len() && (word_byte(p.b[p.i]) || p.b[p.i] == b':' && word_byte(p.peek(1)) && l.name == "PowerShell") {
                p.i += 1;
            }
            p.put(p.i, Tok::Plain);
            prev = b'a';
            first = false;
            continue;
        }
        if (b == b'@' || b == b'#') && (p.peek(1).is_ascii_alphabetic() || p.peek(1) == b'[') && l.family == Family::Code {
            // Anotações: @Component, #[derive], #include.
            p.put(i, Tok::Constant);
            p.i += 1;
            if p.peek(0) == b'[' {
                p.i += 1;
            }
            while p.i < p.b.len() && (word_byte(p.b[p.i]) || p.b[p.i] == b'.') {
                p.i += 1;
            }
            p.put(p.i, Tok::Plain);
            first = false;
            continue;
        }
        let dash = matches!(l.family, Family::Css | Family::Yaml | Family::Toml) || l.name == "PowerShell";
        if word_byte(b) || b == b'-' && l.family == Family::Css && (p.peek(1) == b'-' || word_byte(p.peek(1))) {
            while p.i < p.b.len() && (word_byte(p.b[p.i]) || p.b[p.i] == b'-' && dash) {
                p.i += 1;
            }
            let w = &p.s[i..p.i];
            let k = word_kind(p, l, w, prev, first);
            p.put(i, k);
            p.put(p.i, Tok::Plain);
            prev = b'a';
            first = false;
            continue;
        }
        if l.jsx && b == b'<' && (p.peek(1).is_ascii_alphabetic() || matches!(p.peek(1), b'/' | b'>')) && jsx_ok(p, prev) {
            p.put(i, Tok::Punct);
            p.i += 1;
            if p.peek(0) == b'/' {
                p.i += 1;
            }
            let from = p.i;
            while p.i < p.b.len() && (word_byte(p.b[p.i]) || matches!(p.b[p.i], b'.' | b'-' | b':')) {
                p.i += 1;
            }
            if p.i > from {
                p.put(from, Tok::Tag);
            }
            p.put(p.i, Tok::Plain);
            prev = b'<';
            first = false;
            continue;
        }
        if l.jsx && b == b'/' && !word_byte(prev) && !matches!(prev, b')' | b']' | b'"' | b'0' | b'<') && p.peek(1) != b'>' {
            // Expressão regular: só se fechar na mesma linha.
            let keep = p.i;
            p.i += 1;
            if p.until("/", true) {
                p.put(keep, Tok::Escape);
                while p.i < p.b.len() && p.b[p.i].is_ascii_lowercase() {
                    p.i += 1;
                }
                p.put(p.i, Tok::Plain);
                prev = b'"';
                continue;
            }
            p.i = keep;
        }
        let k = match b {
            b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b'.' => Tok::Punct,
            _ => Tok::Operator,
        };
        p.put(i, k);
        p.i += 1;
        p.put(p.i, Tok::Plain);
        prev = b;
        first = false;
    }
    0
}

fn jsx_ok(p: &Pen, prev: u8) -> bool {
    // Depois de nome ou fechamento é comparação ou tipo genérico, menos quando logo antes veio "return".
    matches!(prev, 0 | b'(' | b'>' | b'{' | b'}' | b',' | b'=' | b'?' | b':' | b'&' | b'|' | b'[' | b';')
        || p.s[..p.i].trim_end().ends_with("return")
        || p.peek(1) == b'/'
}

fn word_kind(p: &Pen, l: &Lang, w: &str, prev: u8, first: bool) -> Tok {
    let after = p.s[p.i..].trim_start().as_bytes().first().copied().unwrap_or(0);
    let glued = p.peek(0);
    match l.family {
        Family::Json => return if listed(l.constants, w, false) { Tok::Constant } else { Tok::Plain },
        Family::Yaml => {
            if glued == b':' && (first || prev == b'-' || prev == b'{' || prev == b',') {
                return Tok::Property;
            }
            return if listed(l.constants, w, true) { Tok::Constant } else { Tok::Str };
        }
        Family::Toml => {
            if first || after == b'=' || after == b'.' {
                return Tok::Property;
            }
            return if listed(l.constants, w, true) { Tok::Constant } else { Tok::Str };
        }
        Family::Css => {
            if prev == b'@' {
                return Tok::Keyword;
            }
            if glued == b'(' {
                return Tok::Function;
            }
            if w.starts_with("--") || prev == b'$' {
                return Tok::Property;
            }
            if after == b':' && (first || prev == b';' || prev == b'{') {
                return Tok::Property;
            }
            if prev == b'.' || prev == b'#' {
                return Tok::Kind;
            }
            return if p.s.trim_end().ends_with(['{', ',']) && !p.s[..p.i].contains(':') { Tok::Tag } else { Tok::Constant };
        }
        _ => {}
    }
    let member = prev == b'.' && !matches!(l.name, "Shell" | "PowerShell" | "Batch");
    if !member {
        if listed(l.words, w, l.no_case) {
            return Tok::Keyword;
        }
        if listed(l.constants, w, l.no_case) {
            return Tok::Constant;
        }
        if listed(l.kinds, w, l.no_case) {
            return Tok::Kind;
        }
    }
    if glued == b'(' || glued == b'!' && p.peek(1) != b'=' && l.name == "Rust" {
        return Tok::Function;
    }
    if l.name == "PowerShell" && w.contains('-') && w.as_bytes()[0].is_ascii_alphabetic() {
        return Tok::Function;
    }
    if l.jsx && glued == b'=' && matches!(p.peek(1), b'"' | b'{' | b'\'') {
        return Tok::Constant;
    }
    let mut cs = w.chars();
    let upper = cs.next().is_some_and(char::is_uppercase);
    if upper && w.len() > 1 && w.chars().all(|c| c.is_uppercase() || c == '_' || c.is_ascii_digit()) {
        return Tok::Constant;
    }
    if upper {
        return Tok::Kind;
    }
    if member || l.jsx && glued == b':' {
        return Tok::Property;
    }
    Tok::Plain
}

fn inner(code_: u32) -> &'static Lang {
    LANGS.get(code_ as usize).unwrap_or(&LANGS[0])
}
fn index_of(name: &str) -> u32 {
    LANGS.iter().position(|l| l.name == name).unwrap_or(0) as u32
}

fn markup(p: &mut Pen, l: &'static Lang, mut st: State) -> State {
    // Dentro de <script> ou <style>: usa a linguagem de lá até a etiqueta fechar.
    let lang = st >> 24;
    if lang != 0 && st & 0xff != M_TAG {
        let end = if inner(lang).family == Family::Css { "</style" } else { "</script" };
        let at = p.s.to_ascii_lowercase().find(end);
        if let Some(e) = at {
            let full = p.b;
            p.b = &full[..e];
            let s = p.s;
            p.s = &s[..e];
            code(p, inner(lang), st & 0x00ff_ffff);
            p.s = s;
            p.b = full;
            p.i = e;
            st = 0;
        } else {
            let r = code(p, inner(lang), st & 0x00ff_ffff);
            return r | lang << 24;
        }
    }
    let mut mode = st & 0xff;
    let mut enter = if mode == M_TAG { st >> 24 } else { 0 };
    if mode == M_COMMENT {
        p.put(0, Tok::Comment);
        if !p.until("-->", false) {
            return M_COMMENT;
        }
        mode = 0;
    }
    if mode == M_STRING {
        p.put(0, Tok::Str);
        let q = if st >> 8 & 0xff == 0 { "\"" } else { "'" };
        if !p.until(q, false) {
            return st;
        }
        mode = M_TAG;
    }
    p.put(p.i, Tok::Plain);
    while p.i < p.b.len() {
        let (i, b) = (p.i, p.b[p.i]);
        if mode == M_TAG {
            match b {
                b'>' => {
                    p.put(i, Tok::Punct);
                    // "<script src=... />" não abre nada.
                    if i > 0 && p.b[i - 1] == b'/' {
                        enter = 0;
                    }
                    p.i += 1;
                    p.put(p.i, Tok::Plain);
                    mode = 0;
                    if enter != 0 {
                        let end = if inner(enter).family == Family::Css { "</style" } else { "</script" };
                        let rest = p.s[p.i..].to_ascii_lowercase();
                        match rest.find(end) {
                            Some(e) => p.i += e,
                            None => {
                                let r = code(p, inner(enter), 0);
                                return r | enter << 24;
                            }
                        }
                        enter = 0;
                    }
                }
                b'"' | b'\'' => {
                    p.put(i, Tok::Str);
                    p.i += 1;
                    if !p.until(if b == b'"' { "\"" } else { "'" }, false) {
                        return M_STRING | u32::from(b == b'\'') << 8 | enter << 24;
                    }
                    p.put(p.i, Tok::Plain);
                }
                _ if word_byte(b) || matches!(b, b':' | b'@' | b'-' | b'*' | b'#') => {
                    p.put(i, Tok::Constant);
                    while p.i < p.b.len() && (word_byte(p.b[p.i]) || matches!(p.b[p.i], b':' | b'@' | b'-' | b'.' | b'*' | b'#')) {
                        p.i += 1;
                    }
                    p.put(p.i, Tok::Plain);
                }
                _ => {
                    p.put(i, Tok::Punct);
                    p.i += 1;
                    p.put(p.i, Tok::Plain);
                }
            }
            continue;
        }
        if p.at("<!--") {
            p.put(i, Tok::Comment);
            if !p.until("-->", false) {
                return M_COMMENT;
            }
            p.put(p.i, Tok::Plain);
        } else if b == b'<' && (p.peek(1).is_ascii_alphabetic() || matches!(p.peek(1), b'/' | b'!' | b'?')) {
            p.put(i, Tok::Punct);
            p.i += if p.peek(1).is_ascii_alphabetic() { 1 } else { 2 };
            let from = p.i;
            while p.i < p.b.len() && (word_byte(p.b[p.i]) || matches!(p.b[p.i], b'-' | b':' | b'.')) {
                p.i += 1;
            }
            p.put(from, Tok::Tag);
            let name = p.s[from..p.i].to_ascii_lowercase();
            p.put(p.i, Tok::Plain);
            mode = M_TAG;
            enter = match name.as_str() {
                _ if p.b[from - 1] == b'/' || l.name == "XML" => 0,
                "script" => index_of("TypeScript"),
                "style" => index_of("SCSS"),
                _ => 0,
            };
        } else if b == b'&' && p.s[i..].find(';').is_some_and(|n| n < 10) {
            p.put(i, Tok::Escape);
            p.until(";", false);
            p.put(p.i, Tok::Plain);
        } else {
            p.i += 1;
        }
    }
    if mode == M_TAG { M_TAG | enter << 24 } else { 0 }
}

fn markdown(p: &mut Pen, st: State) -> State {
    let s = p.s.trim_start();
    let pad = p.s.len() - s.len();
    match st & 0xff {
        M_FENCE => {
            let lang = st >> 24;
            if s.starts_with("```") || s.starts_with("~~~") {
                p.put(0, Tok::Escape);
                return 0;
            }
            let l = inner(lang);
            if matches!(l.family, Family::Plain | Family::Markdown | Family::Markup | Family::Diff) {
                p.put(0, Tok::Str);
                return st;
            }
            let r = code(p, l, st >> 8 & 0xffff);
            return M_FENCE | (r & 0xffff) << 8 | lang << 24;
        }
        M_FRONT => {
            if s == "---" {
                p.put(0, Tok::Escape);
                return 0;
            }
            code(p, by_name("YAML"), 0);
            return M_FRONT;
        }
        _ => {}
    }
    if s.starts_with("```") || s.starts_with("~~~") {
        p.put(0, Tok::Escape);
        let tag = s[3..].trim().split([' ', '{', ',']).next().unwrap_or("").to_lowercase();
        let l = match tag.as_str() {
            "typescript" => "TypeScript",
            "javascript" => "JavaScript",
            "rust" => "Rust",
            "python" => "Python",
            "shell" | "console" => "Shell",
            "powershell" => "PowerShell",
            "" => "Texto",
            t => for_path(&format!("x.{t}")).name,
        };
        return M_FENCE | index_of(l) << 24;
    }
    let hashes = s.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) && s.as_bytes().get(hashes) == Some(&b' ') {
        p.put(0, Tok::Title);
        return 0;
    }
    if s.starts_with('>') {
        p.put(0, Tok::Comment);
        return 0;
    }
    if s.len() >= 3 && (s.bytes().all(|b| b == b'-') || s.bytes().all(|b| b == b'*') || s.bytes().all(|b| b == b'_')) {
        p.put(0, Tok::Escape);
        return 0;
    }
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    let mark = if s.starts_with("- ") || s.starts_with("* ") || s.starts_with("+ ") {
        1
    } else if digits > 0 && s[digits..].starts_with(". ") {
        digits + 1
    } else {
        0
    };
    if mark > 0 {
        p.put(pad, Tok::Property);
        p.i = pad + mark;
        p.put(p.i, Tok::Plain);
    }
    while p.i < p.b.len() {
        let (i, b) = (p.i, p.b[p.i]);
        match b {
            b'`' => {
                p.put(i, Tok::Str);
                p.i += 1;
                p.until("`", false);
                p.put(p.i, Tok::Plain);
            }
            b'*' | b'_' if p.peek(1) == b && p.s[i + 2..].contains(if b == b'*' { "**" } else { "__" }) => {
                p.put(i, Tok::Bold);
                p.i += 2;
                p.until(if b == b'*' { "**" } else { "__" }, false);
                p.put(p.i, Tok::Plain);
            }
            b'*' if word_byte(p.peek(1)) && p.s[i + 1..].contains('*') => {
                p.put(i, Tok::Italic);
                p.i += 1;
                p.until("*", false);
                p.put(p.i, Tok::Plain);
            }
            b'[' if p.s[i..].contains("](") => {
                p.put(i, Tok::Function);
                p.until("](", false);
                p.put(p.i, Tok::Escape);
                p.until(")", false);
                p.put(p.i, Tok::Plain);
            }
            b'h' if p.at("https://") || p.at("http://") => {
                p.put(i, Tok::Function);
                while p.i < p.b.len() && !matches!(p.b[p.i], b' ' | b')' | b'>' | b'"') {
                    p.i += 1;
                }
                p.put(p.i, Tok::Plain);
            }
            _ => p.i += 1,
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lang: &str, src: &str) -> Vec<Vec<(String, Tok)>> {
        let l = by_name(lang);
        assert_eq!(l.name, lang, "linguagem existe");
        let mut st = 0;
        let mut sp = Vec::new();
        src.lines()
            .map(|line| {
                st = paint(l, line, st, &mut sp);
                sp.iter()
                    .enumerate()
                    .map(|(i, x)| {
                        let end = sp.get(i + 1).map_or(line.len(), |n| n.0 as usize);
                        (line[x.0 as usize..end].trim().to_owned(), x.1)
                    })
                    .filter(|x| !x.0.is_empty())
                    .collect()
            })
            .collect()
    }
    fn has(v: &[(String, Tok)], s: &str, k: Tok) {
        assert!(v.iter().any(|x| x.0 == s && x.1 == k), "faltou {s:?} como {k:?} em {v:?}");
    }

    #[test]
    fn typescript_e_jsx() {
        let r = run("TypeScript", "const total: number = soma(1.5, 'a\\'b') // fim\nreturn <Botao cor=\"azul\">oi</Botao>\nconst x = `um\ndois ${a}` + 3");
        has(&r[0], "const", Tok::Keyword);
        has(&r[0], "number", Tok::Kind);
        has(&r[0], "soma", Tok::Function);
        has(&r[0], "1.5", Tok::Number);
        has(&r[0], "'a\\'b'", Tok::Str);
        has(&r[0], "// fim", Tok::Comment);
        has(&r[1], "Botao", Tok::Tag);
        has(&r[1], "\"azul\"", Tok::Str);
        has(&r[2], "`um", Tok::Str);
        has(&r[3], "dois ${a}`", Tok::Str);
        has(&r[3], "3", Tok::Number);
    }

    #[test]
    fn rust_com_tempo_de_vida_e_comentario_aninhado() {
        let r = run("Rust", "fn ler<'a>(c: char) -> &'a str { 'x' }\n/* um /* dois */ ainda\nfim */ let y = r#\"a\"b\"#;");
        has(&r[0], "fn", Tok::Keyword);
        has(&r[0], "'a", Tok::Kind);
        has(&r[0], "'x'", Tok::Str);
        assert!(r[1].iter().all(|x| x.1 == Tok::Comment));
        has(&r[2], "let", Tok::Keyword);
        has(&r[2], "r#\"a\"b\"#", Tok::Str);
    }

    #[test]
    fn json_yaml_css_html_markdown() {
        let r = run("JSON", "{ \"nome\": \"x\", \"ok\": true }");
        has(&r[0], "\"nome\"", Tok::Property);
        has(&r[0], "\"x\"", Tok::Str);
        has(&r[0], "true", Tok::Constant);
        let r = run("YAML", "porta: 80 # aqui");
        has(&r[0], "porta", Tok::Property);
        has(&r[0], "80", Tok::Number);
        let r = run("CSS", ".a { color: #fff; width: 10px }");
        has(&r[0], "color", Tok::Property);
        has(&r[0], "#fff", Tok::Number);
        let r = run("HTML", "<div class=\"a\"><!-- x\ny --></div>\n<script>\nconst a = 1\n</script><b>");
        has(&r[0], "div", Tok::Tag);
        has(&r[1], "div", Tok::Tag);
        has(&r[3], "const", Tok::Keyword);
        has(&r[4], "b", Tok::Tag);
        let r = run("Markdown", "# Título\ntexto **forte** e `código`\n```ts\nconst a = 1\n```\nfim");
        has(&r[0], "# Título", Tok::Title);
        has(&r[1], "**forte**", Tok::Bold);
        has(&r[3], "const", Tok::Keyword);
        assert!(r[5].is_empty() || r[5][0].1 == Tok::Plain);
    }

    /// Nenhuma linha estranha pode derrubar o programa.
    #[test]
    fn lixo_nao_derruba() {
        let bits = [
            "\"", "'", "`", "/*", "*/", "<", ">", "</script", "<script>", "ção", "😀", "\\", "#", "```", "[", "](", "${", "}", " ", "\t", "0x", ".", "-", "@",
            "&;", "r#\"",
        ];
        let mut seed = 7u64;
        let mut sp = Vec::new();
        for l in &LANGS {
            let mut st = 0;
            for _ in 0..400 {
                let mut s = String::new();
                for _ in 0..12 {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                    s.push_str(bits[(seed >> 33) as usize % bits.len()]);
                }
                st = paint(l, &s, st, &mut sp);
                for x in &sp {
                    assert!(s.is_char_boundary(x.0 as usize), "{} em {s:?}: {sp:?}", l.name);
                }
                assert!(sp.windows(2).all(|w| w[0].0 < w[1].0), "fora de ordem em {s:?}");
            }
        }
    }

    #[test]
    fn linguagem_pelo_nome() {
        assert_eq!(for_path("App.tsx").name, "TypeScript");
        assert_eq!(for_path("Dockerfile").name, "Dockerfile");
        assert_eq!(for_path(".env.local").name, "Env");
        assert_eq!(for_path("notas.txt").name, "Texto");
        assert_eq!(for_path("Cargo.lock").name, "TOML");
    }
}
