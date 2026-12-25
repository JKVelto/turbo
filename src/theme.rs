//! Cores. Base: One Dark e One Light, do Atom (GitHub Inc., licença MIT), os mesmos temas do Zed.

use crate::geom::{Color, rgb, with_alpha};

#[derive(Clone)]
pub struct Theme {
    pub dark: bool,
    /// Barra de título e rodapé.
    pub bar: Color,
    /// Painéis laterais e abas.
    pub panel: Color,
    /// Aba de painel que não está aberta.
    pub panel_dim: Color,
    /// Editor e terminal.
    pub paper: Color,
    pub popup: Color,
    pub border: Color,
    pub border_soft: Color,
    pub hover: Color,
    pub active: Color,
    /// Linha escolhida em lista.
    pub picked: Color,
    pub picked_border: Color,
    pub button: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub accent: Color,
    pub added: Color,
    pub modified: Color,
    pub deleted: Color,
    pub conflict: Color,
    pub warn: Color,
    pub error: Color,
    pub ok: Color,
    pub scroll: Color,
    pub scroll_hover: Color,
    pub selection: Color,
    pub find: Color,
    pub find_now: Color,
    pub code: Color,
    pub line_now: Color,
    pub gutter: Color,
    pub gutter_now: Color,
    pub guide: Color,
    pub diff_add: Color,
    pub diff_del: Color,
    pub diff_add_word: Color,
    pub diff_del_word: Color,
    pub diff_void: Color,
    pub shadow: u32,
    /// Cor da marca Turbo.
    pub brand: Color,
    /// Luz de largada acesa.
    pub lights: Color,
    pub syn: Syntax,
    pub term_fg: Color,
    pub term_bright: Color,
    pub ansi: [Color; 16],
    /// Branco comum e branco forte quando são fundo. No tema claro, o branco das letras é escuro para dar leitura.
    pub ansi_white: [Color; 2],
    /// Cores das linhas do histórico e das iniciais de cada pessoa.
    pub lanes: [Color; 8],
}

#[derive(Clone)]
pub struct Syntax {
    pub comment: Color,
    pub keyword: Color,
    pub string: Color,
    pub number: Color,
    pub constant: Color,
    pub function: Color,
    pub kind: Color,
    pub property: Color,
    pub operator: Color,
    pub punct: Color,
    pub tag: Color,
    pub title: Color,
    pub escape: Color,
}

impl Theme {
    pub fn new(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    fn dark() -> Self {
        Self {
            dark: true,
            bar: rgb(0x3b414d),
            panel: rgb(0x2f343e),
            panel_dim: rgb(0x2b2f37),
            paper: rgb(0x282c33),
            popup: rgb(0x2f343e),
            border: rgb(0x464b57),
            border_soft: rgb(0x363c46),
            hover: rgb(0x363c46),
            active: rgb(0x454a56),
            picked: rgb(0x343d4b),
            picked_border: rgb(0x2870bd),
            button: rgb(0x3b414d),
            text: rgb(0xdce0e5),
            muted: rgb(0xa9afbc),
            faint: rgb(0x878a98),
            accent: rgb(0x74ade8),
            added: rgb(0xa1c181),
            modified: rgb(0xdec184),
            deleted: rgb(0xd07277),
            conflict: rgb(0xe88f5a),
            warn: rgb(0xdec184),
            error: rgb(0xe07b80),
            ok: rgb(0xa1c181),
            scroll: 0x4cc8_ccd4,
            scroll_hover: 0x80c8_ccd4,
            selection: 0x3d74_ade8,
            find: 0x5574_ade8,
            find_now: 0x40e8_af74,
            code: rgb(0xacb2be),
            line_now: rgb(0x2d323b),
            gutter: rgb(0x565d6b),
            gutter_now: rgb(0xd0d4da),
            guide: 0x1ac8_ccd4,
            diff_add: 0x2227_a657,
            diff_del: 0x22e0_6c76,
            diff_add_word: 0x592e_a048,
            diff_del_word: 0x59e0_6c76,
            diff_void: rgb(0x2b2f37),
            shadow: 110,
            brand: rgb(0xff6a2b),
            lights: rgb(0xff3b30),
            syn: Syntax {
                comment: rgb(0x737a88),
                keyword: rgb(0xb477cf),
                string: rgb(0xa1c181),
                number: rgb(0xbf956a),
                constant: rgb(0xdfc184),
                function: rgb(0x73ade9),
                kind: rgb(0x6eb4bf),
                property: rgb(0xd07277),
                operator: rgb(0x6eb4bf),
                punct: rgb(0xb2b9c6),
                tag: rgb(0x74ade8),
                title: rgb(0xd07277),
                escape: rgb(0x878e98),
            },
            term_fg: rgb(0xabb2bf),
            term_bright: rgb(0xdce0e5),
            ansi: [
                rgb(0x282c34),
                rgb(0xe06c75),
                rgb(0x98c379),
                rgb(0xe5c07b),
                rgb(0x61afef),
                rgb(0xc678dd),
                rgb(0x56b6c2),
                rgb(0xabb2bf),
                rgb(0x7f879b),
                rgb(0xea858b),
                rgb(0xaad581),
                rgb(0xffd885),
                rgb(0x85c1ff),
                rgb(0xd398eb),
                rgb(0x6ed5de),
                rgb(0xfafafa),
            ],
            ansi_white: [rgb(0xabb2bf), rgb(0xfafafa)],
            lanes: [rgb(0x74ade8), rgb(0xa1c181), rgb(0xdec184), rgb(0xb477cf), rgb(0x6eb4bf), rgb(0xd07277), rgb(0xe88f5a), rgb(0x8f9bb3)],
        }
    }

    fn light() -> Self {
        Self {
            dark: false,
            bar: rgb(0xdcdcdd),
            panel: rgb(0xebebec),
            panel_dim: rgb(0xe1e1e2),
            paper: rgb(0xfafafa),
            popup: rgb(0xf3f3f4),
            border: rgb(0xc9c9ca),
            border_soft: rgb(0xdfdfe0),
            hover: rgb(0xdfdfe0),
            active: rgb(0xcfcfd1),
            picked: rgb(0xd9dff3),
            picked_border: rgb(0x7d92e2),
            button: rgb(0xdcdcdd),
            text: rgb(0x242529),
            muted: rgb(0x58585a),
            faint: rgb(0x75777d),
            accent: rgb(0x4a68d8),
            added: rgb(0x3f7f35),
            modified: rgb(0x8a6d00),
            deleted: rgb(0xbf4030),
            conflict: rgb(0xb9560b),
            warn: rgb(0x8a6d00),
            error: rgb(0xbf4030),
            ok: rgb(0x3f7f35),
            scroll: 0x4c38_3a41,
            scroll_hover: 0x8038_3a41,
            selection: 0x3d5c_78e2,
            find: 0x505c_79e2,
            find_now: 0x55d0_a923,
            code: rgb(0x242529),
            line_now: rgb(0xf0f0f1),
            gutter: rgb(0xa2a2aa),
            gutter_now: rgb(0x44454b),
            guide: 0x1a38_3a41,
            diff_add: 0x2427_a657,
            diff_del: 0x20e0_4c40,
            diff_add_word: 0x4e2e_a048,
            diff_del_word: 0x48e0_4c40,
            diff_void: rgb(0xf0f0f1),
            shadow: 60,
            brand: rgb(0xe04f10),
            lights: rgb(0xe10600),
            syn: Syntax {
                comment: rgb(0x84868c),
                keyword: rgb(0xa449ab),
                string: rgb(0x4c8543),
                number: rgb(0xad6e25),
                constant: rgb(0xa87200),
                function: rgb(0x4a68d8),
                kind: rgb(0x2b76a8),
                property: rgb(0xc4513f),
                operator: rgb(0x2b76a8),
                punct: rgb(0x4d4f52),
                tag: rgb(0x4a68d8),
                title: rgb(0xc4513f),
                escape: rgb(0x7c7e86),
            },
            term_fg: rgb(0x2a2c33),
            term_bright: rgb(0x111215),
            ansi: [
                rgb(0x2a2c33),
                rgb(0xc9302a),
                rgb(0x37852f),
                rgb(0x8f6a00),
                rgb(0x2f5af3),
                rgb(0x950095),
                rgb(0x0b7a91),
                rgb(0x6a6d76),
                rgb(0x6f727a),
                rgb(0xc9302a),
                rgb(0x37852f),
                rgb(0x8f6a00),
                rgb(0x2f5af3),
                rgb(0xa00095),
                rgb(0x0b7a91),
                rgb(0x2a2c33),
            ],
            ansi_white: [rgb(0xd9dbe0), rgb(0xeceef1)],
            lanes: [rgb(0x4a68d8), rgb(0x4c8f42), rgb(0xb08800), rgb(0xa449ab), rgb(0x2b86a8), rgb(0xc4513f), rgb(0xc9651a), rgb(0x6f7a93)],
        }
    }

    pub fn soft(&self, c: Color) -> Color {
        with_alpha(c, 34)
    }

    /// Uma cor fixa para cada pessoa, tirada do nome.
    pub fn person(&self, name: &str) -> Color {
        self.tint(tint_of(name))
    }
    /// Cor número `i` da cartela de pessoas e projetos.
    pub fn tint(&self, i: u8) -> Color {
        const HUES: [f32; TINTS as usize] = [4.0, 24.0, 42.0, 72.0, 118.0, 152.0, 178.0, 200.0, 222.0, 262.0, 292.0, 332.0];
        let hue = HUES[(i % TINTS) as usize];
        if self.dark { hsl(hue, 0.56, 0.69) } else { hsl(hue, 0.62, 0.38) }
    }
}

pub const TINTS: u8 = 12;

/// Posição na cartela que um nome recebe quando ninguém escolheu outra.
pub fn tint_of(name: &str) -> u8 {
    let h = name.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    ((h ^ h >> 15) % u32::from(TINTS)) as u8
}

fn hsl(h: f32, s: f32, l: f32) -> Color {
    let f = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        let v = l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round() as u32
    };
    rgb(f(0.0) << 16 | f(8.0) << 8 | f(4.0))
}

/// O Windows está no modo escuro?
pub fn system_is_dark() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut v = 1u32;
    let mut n = 4u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut v).cast()),
            Some(&mut n),
        );
    }
    v == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lum(c: Color) -> f64 {
        let f = |v: u32| {
            let v = f64::from(v & 0xff) / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c >> 16) + 0.7152 * f(c >> 8) + 0.0722 * f(c)
    }
    fn contrast(a: Color, b: Color) -> f64 {
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn texto_legivel_nos_dois_temas() {
        for dark in [true, false] {
            let t = Theme::new(dark);
            for bg in [t.bar, t.panel, t.paper, t.popup] {
                assert!(contrast(t.text, bg) >= 7.0, "texto, escuro={dark}");
                assert!(contrast(t.muted, bg) >= 4.4, "texto apagado, escuro={dark}: {}", contrast(t.muted, bg));
            }
            for c in [t.added, t.modified, t.deleted, t.accent, t.error, t.warn, t.conflict] {
                assert!(contrast(c, t.panel) >= 3.7, "cor de situação, escuro={dark}: {c:x} {}", contrast(c, t.panel));
            }
            for (i, c) in t.ansi.iter().enumerate() {
                if dark && i == 0 {
                    continue;
                }
                assert!(contrast(*c, t.paper) >= 3.4, "cor {i} do terminal, escuro={dark}: {}", contrast(*c, t.paper));
            }
            for c in [t.syn.comment, t.syn.keyword, t.syn.string, t.syn.number, t.syn.function, t.syn.kind, t.syn.property] {
                assert!(contrast(c, t.paper) >= 3.2, "cor de código, escuro={dark}: {c:x} {}", contrast(c, t.paper));
            }
        }
    }
}
