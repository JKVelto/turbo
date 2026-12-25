//! Retângulos e cores. A tela inteira é montada "cortando" pedaços de um retângulo.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub const fn right(&self) -> i32 {
        self.x + self.w
    }
    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub const fn cx(&self) -> i32 {
        self.x + self.w / 2
    }
    pub const fn cy(&self) -> i32 {
        self.y + self.h / 2
    }
    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn intersect(&self, o: Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        Rect::new(x, y, (r - x).max(0), (b - y).max(0))
    }
    pub fn intersects(&self, o: Rect) -> bool {
        !self.intersect(o).is_empty()
    }
    pub const fn inset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w - 2 * dx, self.h - 2 * dy)
    }
    pub fn cut_top(&mut self, h: i32) -> Rect {
        let h = h.clamp(0, self.h.max(0));
        let r = Rect::new(self.x, self.y, self.w, h);
        self.y += h;
        self.h -= h;
        r
    }
    pub fn cut_bottom(&mut self, h: i32) -> Rect {
        let h = h.clamp(0, self.h.max(0));
        self.h -= h;
        Rect::new(self.x, self.y + self.h, self.w, h)
    }
    pub fn cut_left(&mut self, w: i32) -> Rect {
        let w = w.clamp(0, self.w.max(0));
        let r = Rect::new(self.x, self.y, w, self.h);
        self.x += w;
        self.w -= w;
        r
    }
    pub fn cut_right(&mut self, w: i32) -> Rect {
        let w = w.clamp(0, self.w.max(0));
        self.w -= w;
        Rect::new(self.x + self.w, self.y, w, self.h)
    }
    /// Um retângulo de `w` por `h` no centro deste.
    pub const fn centered(&self, w: i32, h: i32) -> Rect {
        Rect::new(self.x + (self.w - w) / 2, self.y + (self.h - h) / 2, w, h)
    }
}

/// Cor em `0xAARRGGBB`, sem pré-multiplicar.
pub type Color = u32;

pub const fn rgb(c: u32) -> Color {
    0xff00_0000 | c
}

/// Troca a transparência de uma cor (0 a 255).
pub const fn with_alpha(c: Color, a: u32) -> Color {
    (c & 0x00ff_ffff) | (a << 24)
}

pub const fn alpha_of(c: Color) -> u32 {
    c >> 24
}

/// Mistura `s` sobre `d` com peso `a` (0 a 255).
#[inline(always)]
pub const fn mix(d: u32, s: u32, a: u32) -> u32 {
    let ia = 255 - a;
    let rb = (s & 0x00ff_00ff) * a + (d & 0x00ff_00ff) * ia + 0x0080_0080;
    let rb = ((rb + ((rb >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff;
    let g = ((s >> 8) & 0xff) * a + ((d >> 8) & 0xff) * ia + 0x80;
    let g = ((g + (g >> 8)) >> 8) & 0xff;
    0xff00_0000 | rb | (g << 8)
}

/// Resultado de pintar `c` (com a transparência dela) sobre o fundo `bg`.
pub const fn over(bg: Color, c: Color) -> Color {
    mix(bg, c, alpha_of(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cortes_somam_o_todo() {
        let mut r = Rect::new(0, 0, 100, 50);
        let t = r.cut_top(10);
        let l = r.cut_left(30);
        let d = r.cut_right(20);
        let b = r.cut_bottom(5);
        assert_eq!(t, Rect::new(0, 0, 100, 10));
        assert_eq!(l, Rect::new(0, 10, 30, 40));
        assert_eq!(d, Rect::new(80, 10, 20, 40));
        assert_eq!(b, Rect::new(30, 45, 50, 5));
        assert_eq!(r, Rect::new(30, 10, 50, 35));
        // Pedir mais do que existe não deixa tamanho negativo.
        let x = r.cut_top(999);
        assert_eq!(x.h, 35);
        assert!(r.is_empty());
    }

    #[test]
    fn mistura_nos_extremos_e_exata() {
        assert_eq!(mix(0xff112233, 0xffaabbcc, 0), 0xff112233);
        assert_eq!(mix(0xff112233, 0xffaabbcc, 255), 0xffaabbcc);
        assert_eq!(mix(0xff000000, 0xffffffff, 128), 0xff808080);
    }
}
