//! Colours, and their reduction for terminals without 24-bit colour.

use ratatui::buffer::Buffer;
use ratatui::style::Color;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl From<Rgb> for Color {
    fn from(c: Rgb) -> Color {
        Color::Rgb(c.0, c.1, c.2)
    }
}

pub const fn hex(v: u32) -> Rgb {
    Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl Rgb {
    /// Moves this colour towards `to` by `t`.
    pub fn mix(self, to: Rgb, t: f32) -> Rgb {
        let f = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)).round() as u8;
        Rgb(f(self.0, to.0), f(self.1, to.1), f(self.2, to.2))
    }
}

pub struct Theme {
    pub name: &'static str,
    pub bg: Rgb,
    pub panel: Rgb,
    pub raised: Rgb,
    pub line: Rgb,
    pub dim: Rgb,
    pub text: Rgb,
    pub bright: Rgb,
    pub accent: Rgb,
    pub play: Rgb,
    pub rec: Rgb,
    pub warm: Rgb,
    pub white_key: Rgb,
    pub black_key: Rgb,
    pub tracks: [Rgb; 8],
}

pub const THEMES: &[Theme] = &[
    Theme {
        name: "Harbour",
        bg: hex(0x0f1419),
        panel: hex(0x151c23),
        raised: hex(0x202a34),
        line: hex(0x32404d),
        dim: hex(0x6b7d8c),
        text: hex(0xb4c2cc),
        bright: hex(0xf0f5f7),
        accent: hex(0xffb454),
        play: hex(0x7fd962),
        rec: hex(0xf2566b),
        warm: hex(0xffd173),
        white_key: hex(0xc9d2d8),
        black_key: hex(0x232c35),
        tracks: [
            hex(0xf28c6a), hex(0x4fb8cf), hex(0xc792ea), hex(0xe9c46a),
            hex(0x7bc96f), hex(0xf27aa5), hex(0x6f9ceb), hex(0x4fc9a4),
        ],
    },
    Theme {
        name: "Ember",
        bg: hex(0x17110f),
        panel: hex(0x1f1815),
        raised: hex(0x31251f),
        line: hex(0x4c3a31),
        dim: hex(0x927b6d),
        text: hex(0xd6c3b4),
        bright: hex(0xfff4e6),
        accent: hex(0xff7a45),
        play: hex(0xb5c95a),
        rec: hex(0xff4d5e),
        warm: hex(0xffc864),
        white_key: hex(0xdccdbd),
        black_key: hex(0x33261f),
        tracks: [
            hex(0xf0764a), hex(0xf2b84b), hex(0xb7c25c), hex(0xd98a9c),
            hex(0x7fb0a2), hex(0xc99be0), hex(0xe0a071), hex(0x86a9d9),
        ],
    },
    Theme {
        name: "Paper",
        bg: hex(0xf2efe8),
        panel: hex(0xe9e5dc),
        raised: hex(0xdad5c9),
        line: hex(0xbfb8a8),
        dim: hex(0x877f70),
        text: hex(0x4a453c),
        bright: hex(0x1b1916),
        accent: hex(0xc4501b),
        play: hex(0x3f8f3a),
        rec: hex(0xc92a42),
        warm: hex(0xb87a00),
        white_key: hex(0xfffdf8),
        black_key: hex(0x5c564c),
        tracks: [
            hex(0xd9663f), hex(0x2b8fa8), hex(0x9159c1), hex(0xb98a14),
            hex(0x4c9a45), hex(0xcc4a7d), hex(0x456fc4), hex(0x2a9476),
        ],
    },
];

fn to_256(r: u8, g: u8, b: u8) -> u8 {
    const LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| (0..6).min_by_key(|i| (LEVELS[*i] - v as i32).abs()).unwrap_or(0);
    let dist = |x: [i32; 3]| {
        let d = [x[0] - r as i32, x[1] - g as i32, x[2] - b as i32];
        d.iter().map(|v| v * v).sum::<i32>()
    };
    let (i, j, k) = (near(r), near(g), near(b));
    let cube = dist([LEVELS[i], LEVELS[j], LEVELS[k]]);
    let gray = ((r as i32 + g as i32 + b as i32) / 3 - 8).clamp(0, 230) / 10;
    let level = 8 + gray * 10;
    if dist([level; 3]) < cube { 232 + gray as u8 } else { (16 + 36 * i + 6 * j + k) as u8 }
}

/// Replaces all 24-bit colours with the nearest of the 256 indexed ones.
pub fn reduce(buf: &mut Buffer) {
    let map = |c: Color| match c {
        Color::Rgb(r, g, b) => Color::Indexed(to_256(r, g, b)),
        c => c,
    };
    for c in &mut buf.content {
        c.fg = map(c.fg);
        c.bg = map(c.bg);
    }
}

/// Whether the terminal states that 24-bit colour is supported.
pub fn truecolor() -> bool {
    let var = |n| std::env::var(n).unwrap_or_default().to_lowercase();
    let (ct, term) = (var("COLORTERM"), var("TERM"));
    ct.contains("truecolor")
        || ct.contains("24bit")
        || cfg!(windows)
        || ["kitty", "ghostty", "alacritty", "direct", "foot", "wezterm"].iter().any(|t| term.contains(t))
        || std::env::var_os("KITTY_WINDOW_ID").is_some()
}
