//! Colour themes and everything else under Settings → Personalize that
//! changes how Cairn looks.

use slint::{Color, ComponentHandle, SharedString};

use super::{vec_model, App};
use crate::*;

/// The colours of one app theme (0xRRGGBB).
pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: bool,
    pub window: u32,
    pub sidebar: u32,
    pub surface: u32,
    pub surface_alt: u32,
    pub raised: u32,
    pub border: u32,
    pub border_strong: u32,
    pub text: u32,
    pub muted: u32,
    pub faint: u32,
    pub hover: u32,
    pub pressed: u32,
    /// Accent used while the user hasn't chosen one.
    pub accent: u32,
}

macro_rules! palettes {
    ($($id:literal $name:literal $dark:literal : $w:literal $sb:literal $s:literal $sa:literal $r:literal $b:literal $bs:literal $t:literal $m:literal $f:literal $h:literal $p:literal $a:literal;)*) => {
        pub const PALETTES: &[Palette] = &[$(Palette { id: $id, name: $name, dark: $dark, window: $w, sidebar: $sb, surface: $s, surface_alt: $sa, raised: $r, border: $b, border_strong: $bs, text: $t, muted: $m, faint: $f, hover: $h, pressed: $p, accent: $a }),*];
    };
}

// id, name, dark: window sidebar surface surface-alt raised border border-strong text muted faint hover pressed accent
palettes! {
    "cairn-dark" "Cairn Dark" true: 0x141619 0x101214 0x1A1D21 0x21252A 0x23282E 0x2B3036 0x3A4048 0xE7E9EC 0x9AA3AD 0x6E7781 0x262B31 0x2E343B 0x1FA393;
    "black" "Pitch Black" true: 0x000000 0x000000 0x070707 0x101010 0x161616 0x222222 0x343434 0xF2F2F2 0xA0A0A0 0x757575 0x1A1A1A 0x262626 0x3DA5F5;
    "nord" "Nord" true: 0x2E3440 0x292E39 0x323846 0x3B4252 0x3B4252 0x434C5E 0x566178 0xECEFF4 0xB4BDCC 0x8791A5 0x3E4657 0x4A5468 0x88C0D0;
    "dracula" "Dracula" true: 0x21222C 0x1B1C25 0x282A36 0x313342 0x343746 0x3F4254 0x565A73 0xF8F8F2 0xB5B8D0 0x8186A8 0x383B4C 0x44475A 0xBD93F9;
    "ocean" "Deep Ocean" true: 0x0B1622 0x08111B 0x0F1D2C 0x15273A 0x182C42 0x1F3650 0x2E4C6E 0xE3EEF8 0x93AAC2 0x66809B 0x182D43 0x203A56 0x3DA9FC;
    "forest" "Forest" true: 0x111813 0x0D130F 0x161F19 0x1D2921 0x202E25 0x2A3B30 0x3B5243 0xE6EFE8 0x9BB0A1 0x6F8576 0x213027 0x2A3D32 0x58B368;
    "mocha" "Mocha" true: 0x1C1714 0x161210 0x231D19 0x2C2520 0x312923 0x3D332C 0x55473D 0xF1E8E0 0xB8A89B 0x8A7B6F 0x342B25 0x40352D 0xD08C4A;
    "plum" "Plum" true: 0x1A1320 0x140E19 0x211829 0x2A1F34 0x2F233A 0x3B2D48 0x534064 0xF1E9F6 0xB3A2C1 0x867596 0x322640 0x3E304E 0xD36BA6;
    "cairn-light" "Cairn Light" false: 0xF2F3F5 0xE9EBEE 0xFFFFFF 0xF6F7F9 0xFFFFFF 0xDCE0E5 0xC5CBD2 0x1B1F24 0x5A636D 0x8C949D 0xECEFF2 0xE1E5EA 0x168577;
    "paper" "Paper" false: 0xF3EDE0 0xEBE3D3 0xFBF7EE 0xF5EFE2 0xFFFCF5 0xE0D6C2 0xCBBEA5 0x35302A 0x6D6557 0x968C7B 0xEFE7D7 0xE6DCC8 0xB3661F;
    "sky" "Sky" false: 0xE8F1FA 0xDDE9F5 0xFAFDFF 0xF0F6FC 0xFFFFFF 0xCEDDEC 0xB3C8DC 0x16283A 0x4D6479 0x7F93A6 0xE3EEF8 0xD5E4F2 0x1B78C8;
    "mint" "Mint" false: 0xE9F4EE 0xDEEDE5 0xFAFEFC 0xF0F8F4 0xFFFFFF 0xCDE2D7 0xB0CDBE 0x15291F 0x4B6658 0x7C9488 0xE2F1E9 0xD4E8DD 0x1B8A5A;
    "sakura" "Sakura" false: 0xFBEEF2 0xF5E3E9 0xFFFBFC 0xFDF3F6 0xFFFFFF 0xEFD3DC 0xE0B8C5 0x34202A 0x775966 0xA38592 0xF9E7ED 0xF3D9E1 0xC84B78;
}

/// High contrast, dark and light: in place of the chosen theme while it is on.
const STRONG: [Palette; 2] = [
    Palette { id: "strong-dark", name: "High contrast", dark: true, window: 0x000000, sidebar: 0x000000, surface: 0x000000, surface_alt: 0x0C0C0C, raised: 0x0C0C0C, border: 0xA8A8A8, border_strong: 0xFFFFFF, text: 0xFFFFFF, muted: 0xF2F2F2, faint: 0xD6D6D6, hover: 0x173A63, pressed: 0x22518A, accent: 0x5CD6FF },
    Palette { id: "strong-light", name: "High contrast", dark: false, window: 0xFFFFFF, sidebar: 0xFFFFFF, surface: 0xFFFFFF, surface_alt: 0xF4F4F4, raised: 0xFFFFFF, border: 0x555555, border_strong: 0x000000, text: 0x000000, muted: 0x1C1C1C, faint: 0x3C3C3C, hover: 0xCFE2FF, pressed: 0xAFCDFA, accent: 0x0046B8 },
];

/// Accent swatches offered in Settings. 0–2 keep their numbers from earlier
/// versions (Glacier, Ember, Dusk).
pub const ACCENTS: [(&str, u32); 12] = [
    ("Glacier", 0x1FA393),
    ("Ember", 0xD9912B),
    ("Dusk", 0x6D7CF0),
    ("Azure", 0x2F8FE5),
    ("Violet", 0x9A63E0),
    ("Rose", 0xE0568C),
    ("Cherry", 0xD64545),
    ("Tangerine", 0xEE7733),
    ("Lime", 0x7FA82B),
    ("Emerald", 0x2E9E5B),
    ("Aqua", 0x1C9FC0),
    ("Graphite", 0x7A8694),
];

pub const FOLDER_COLOURS: [(&str, u32); 10] = [
    ("Amber", 0xE3B04B),
    ("Orange", 0xE98A3C),
    ("Red", 0xDE5F56),
    ("Pink", 0xE07AA8),
    ("Purple", 0xA27BE0),
    ("Blue", 0x4F97E3),
    ("Teal", 0x35AFA3),
    ("Green", 0x62B267),
    ("Brown", 0xB08D62),
    ("Grey", 0x8E99A5),
];

/// Colours of the terminal: background, text and the 16 ANSI colours.
#[derive(Clone, Copy, PartialEq)]
pub struct TermScheme {
    pub name: &'static str,
    pub bg: u32,
    pub fg: u32,
    pub ansi: [u32; 16],
}

const ONE_DARK: [u32; 16] = [0x3F4451, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xABB2BF, 0x7F848E, 0xFF7B86, 0xB5E890, 0xFFD88A, 0x8CC8FF, 0xE09CF5, 0x7FDBE6, 0xFFFFFF];
const DAYLIGHT: [u32; 16] = [0x3B3B3B, 0xC0392B, 0x2E7D32, 0x9A6700, 0x1F5FAD, 0x8E44AD, 0x00838F, 0x6B6B6B, 0x777777, 0xE53935, 0x43A047, 0xB7791F, 0x1E88E5, 0xAB47BC, 0x0097A7, 0x111111];

/// The first entry follows the app theme.
pub const TERM_SCHEMES: [TermScheme; 8] = [
    TermScheme { name: "Match the app", bg: 0x0F1214, fg: 0xE7E9EC, ansi: ONE_DARK },
    TermScheme { name: "One Dark", bg: 0x1E2127, fg: 0xABB2BF, ansi: ONE_DARK },
    TermScheme {
        name: "Campbell (Windows)",
        bg: 0x0C0C0C,
        fg: 0xCCCCCC,
        ansi: [0x0C0C0C, 0xC50F1F, 0x13A10E, 0xC19C00, 0x3B78FF, 0x881798, 0x3A96DD, 0xCCCCCC, 0x767676, 0xE74856, 0x16C60C, 0xF9F1A5, 0x6F9BFF, 0xB4009E, 0x61D6D6, 0xF2F2F2],
    },
    TermScheme {
        name: "Ubuntu",
        bg: 0x300A24,
        fg: 0xEEEEEC,
        ansi: [0x2E3436, 0xCC0000, 0x4E9A06, 0xC4A000, 0x5C8FD6, 0x9A6FA0, 0x06989A, 0xD3D7CF, 0x7D807B, 0xEF2929, 0x8AE234, 0xFCE94F, 0x729FCF, 0xAD7FA8, 0x34E2E2, 0xEEEEEC],
    },
    TermScheme {
        name: "Kali",
        bg: 0x171421,
        fg: 0xFFFFFF,
        ansi: [0x1F2229, 0xD41919, 0x5EBDAB, 0xFEA44C, 0x367BF0, 0x9755B3, 0x49AEE6, 0xE6E6E6, 0x7A828C, 0xEC0101, 0x47D4B9, 0xFF8A18, 0x277FFF, 0x962AC3, 0x05A1F7, 0xFFFFFF],
    },
    TermScheme {
        name: "Dracula",
        bg: 0x282A36,
        fg: 0xF8F8F2,
        ansi: [0x44475A, 0xFF5555, 0x50FA7B, 0xF1FA8C, 0xBD93F9, 0xFF79C6, 0x8BE9FD, 0xF8F8F2, 0x7C86B2, 0xFF6E6E, 0x69FF94, 0xFFFFA5, 0xD6ACFF, 0xFF92DF, 0xA4FFFF, 0xFFFFFF],
    },
    TermScheme {
        name: "Solarized Dark",
        bg: 0x002B36,
        fg: 0x93A1A1,
        ansi: [0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5, 0x657B83, 0xCB4B16, 0x9FB300, 0xD9A400, 0x4AA8EA, 0x8A8FE0, 0x3DC4B9, 0xFDF6E3],
    },
    TermScheme { name: "Daylight", bg: 0xFBFBFA, fg: 0x24292E, ansi: DAYLIGHT },
];

pub fn colour(c: u32) -> Color {
    Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// `a` moved `t` (0–1) of the way towards `b`.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32);
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

fn luminance(c: u32) -> f32 {
    let f = |s: u32| {
        let v = (c >> s & 255) as f32 / 255.0;
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0)
}

pub fn contrast(a: u32, b: u32) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// "#1FA393", "1fa393" or "#1a3" → colour value.
pub fn parse_hex(s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#');
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match h.len() {
        6 => u32::from_str_radix(h, 16).ok(),
        3 => {
            let v = u32::from_str_radix(h, 16).ok()?;
            Some(((v >> 8 & 15) * 17) << 16 | ((v >> 4 & 15) * 17) << 8 | (v & 15) * 17)
        }
        _ => None,
    }
}

pub fn palette(id: &str, dark: bool) -> &'static Palette {
    PALETTES.iter().find(|p| p.id == id && p.dark == dark).unwrap_or_else(|| PALETTES.iter().find(|p| p.dark == dark).expect("built-in palettes"))
}

impl App {
    pub fn is_dark(&self) -> bool {
        match self.settings.theme {
            1 => false,
            2 => true,
            _ => cairn::platform::shell::system_prefers_dark(),
        }
    }

    fn current_palette(&self) -> &'static Palette {
        let dark = self.is_dark();
        if self.high_contrast() {
            return &STRONG[if dark { 0 } else { 1 }];
        }
        let id = self.db.get(if dark { "theme-dark" } else { "theme-light" }).unwrap_or_default();
        palette(&id, dark)
    }

    /// The accent the user chose: a custom hex colour, a swatch, or the theme's.
    fn accent_colour(&self, p: &Palette) -> u32 {
        if p.id.starts_with("strong") {
            return p.accent;
        }
        match self.db.get("accent").as_deref() {
            Some(v) if v.starts_with('#') => parse_hex(v).unwrap_or(p.accent),
            Some("theme") | None => p.accent,
            Some(v) => v.parse::<usize>().ok().and_then(|i| ACCENTS.get(i)).map(|a| a.1).unwrap_or(p.accent),
        }
    }

    pub fn term_scheme(&self) -> TermScheme {
        let i = self.db.get_i32("terminal-colours", 0).clamp(0, TERM_SCHEMES.len() as i32 - 1) as usize;
        if i > 0 {
            return TERM_SCHEMES[i];
        }
        let p = self.current_palette();
        if p.dark {
            TermScheme { bg: mix(p.surface, 0x000000, 0.35), fg: p.text, ..TERM_SCHEMES[0] }
        } else {
            TermScheme { bg: p.surface, fg: p.text, ansi: DAYLIGHT, ..TERM_SCHEMES[0] }
        }
    }

    pub fn apply_theme(&self) {
        let ui = self.ui();
        let t = ui.global::<Theme>();
        let p = self.current_palette();
        let accent = self.accent_colour(p);
        t.set_dark(p.dark);
        let prefs = ui.global::<Prefs>();
        t.set_strong(p.id.starts_with("strong"));
        t.set_bold(prefs.get_bold_text());
        t.set_roomy(prefs.get_roomy());
        t.set_safe_colours(prefs.get_safe_colours());
        // With a background picture the large areas let it shine through.
        let alpha = if prefs.get_has_wallpaper() && !p.id.starts_with("strong") { 1.0 - ui.global::<Prefs>().get_wallpaper_strength().clamp(0.05, 0.6) } else { 1.0 };
        let glass = |c: u32| colour(c).with_alpha(alpha);
        t.set_window(colour(p.window));
        t.set_sidebar(glass(p.sidebar));
        t.set_surface(glass(p.surface));
        t.set_surface_alt(glass(p.surface_alt));
        t.set_raised(colour(p.raised));
        t.set_border(colour(p.border));
        t.set_border_strong(colour(p.border_strong));
        t.set_text(colour(p.text));
        t.set_text_muted(colour(p.muted));
        t.set_text_faint(colour(p.faint));
        t.set_hover(colour(p.hover));
        t.set_pressed(colour(p.pressed));
        t.set_accent(colour(accent));
        t.set_accent_strong(colour(mix(accent, 0x000000, 0.2)));
        // Text on the accent colour stays readable for light accents too.
        t.set_on_accent(colour(if contrast(accent, 0xFFFFFF) >= 2.6 { 0xFFFFFF } else { 0x15181B }));
        t.set_folder(colour(self.db.get_i32("folder-colour", 0).try_into().ok().and_then(|i: usize| FOLDER_COLOURS.get(i)).map(|c| if p.dark { c.1 } else { mix(c.1, 0x000000, 0.08) }).unwrap_or(0xE3B04B)));
        t.set_compact(ui.global::<Prefs>().get_compact());
        let system = if prefs.get_system_text() { cairn::platform::shell::text_scale() } else { 1.0 };
        let roomy = if prefs.get_roomy() { 1.22 } else { 1.0 };
        let most = cairn::platform::shell::work_area().map_or(2.4, |(_, _, w, h)| super::zoom::most_text(w, h - 32.0, roomy));
        t.set_text_scale((prefs.get_text_size() as f32 / 13.0 * system).min(most));
        t.set_corner_scale(match ui.global::<Prefs>().get_corners() {
            0 => 0.0,
            2 => 1.7,
            _ => 1.0,
        });
        let font = ui.global::<Prefs>().get_ui_font();
        t.set_font_family(if font.is_empty() { SharedString::from(cairn::platform::shell::DEFAULT_FONT) } else { font });
        self.refresh_theme_cards();
        self.refresh_terminal_colours();
        self.fit_zoom();
    }

    /// Theme gallery and swatches in Settings.
    fn refresh_theme_cards(&self) {
        let ui = self.ui();
        let prefs = ui.global::<Prefs>();
        let dark_id = palette(&self.db.get("theme-dark").unwrap_or_default(), true).id;
        let light_id = palette(&self.db.get("theme-light").unwrap_or_default(), false).id;
        let cards = |dark: bool| {
            vec_model(
                PALETTES
                    .iter()
                    .filter(|p| p.dark == dark)
                    .map(|p| ThemeCard {
                        id: p.id.into(),
                        name: p.name.into(),
                        window: colour(p.sidebar),
                        surface: colour(p.surface),
                        text: colour(p.text),
                        muted: colour(p.muted),
                        accent: colour(p.accent),
                        selected: p.id == if dark { dark_id } else { light_id },
                    })
                    .collect(),
            )
        };
        prefs.set_dark_themes(cards(true));
        prefs.set_light_themes(cards(false));
        let accent = self.db.get("accent").unwrap_or_else(|| "theme".into());
        prefs.set_accent_choice(accent.as_str().into());
        prefs.set_theme_accent(colour(self.current_palette().accent));
        prefs.set_accents(vec_model(ACCENTS.iter().map(|(n, c)| Swatch { name: (*n).into(), value: colour(*c) }).collect()));
        prefs.set_folder_colours(vec_model(FOLDER_COLOURS.iter().map(|(n, c)| Swatch { name: (*n).into(), value: colour(*c) }).collect()));
        prefs.set_term_schemes(vec_model(TERM_SCHEMES.iter().map(|s| s.name.into()).collect()));
    }

    /// A theme card was clicked.
    pub fn choose_theme(&mut self, id: &str) {
        let Some(p) = PALETTES.iter().find(|p| p.id == id) else { return };
        self.db.set(if p.dark { "theme-dark" } else { "theme-light" }, id);
        // Show the chosen theme right away even if the other mode is active.
        if self.is_dark() != p.dark {
            self.settings.theme = if p.dark { 2 } else { 1 };
            self.db.set("theme", &self.settings.theme.to_string());
            self.ui().global::<Prefs>().set_theme(self.settings.theme);
        }
        self.apply_theme();
    }

    /// `choice`: "theme", a swatch number, or a "#rrggbb" colour.
    pub fn choose_accent(&mut self, choice: &str) {
        let value = match parse_hex(choice) {
            Some(c) if choice.starts_with('#') => format!("#{c:06X}"),
            _ if choice.starts_with('#') => return self.error("Type a colour like #3DA5F5."),
            _ => choice.to_string(),
        };
        self.db.set("accent", &value);
        self.apply_theme();
    }

    // ---- background picture ---------------------------------------------------

    /// Loads the chosen picture in the background, scaled to the screen so
    /// drawing it stays cheap.
    pub fn load_wallpaper(&mut self) {
        let ui = self.ui();
        let prefs = ui.global::<Prefs>();
        let path = prefs.get_wallpaper().to_string();
        if path.is_empty() {
            prefs.set_has_wallpaper(false);
            prefs.set_wallpaper_image(Default::default());
            self.apply_theme();
            return;
        }
        std::thread::spawn(move || {
            let img = cairn::preview::decode_image(std::path::Path::new(&path), 1920);
            super::post(move |app| {
                let ui = app.ui();
                let prefs = ui.global::<Prefs>();
                if prefs.get_wallpaper() != path.as_str() {
                    return;
                }
                match img {
                    Some(i) => {
                        prefs.set_wallpaper_image(super::model::rgba_to_image(&i));
                        prefs.set_has_wallpaper(true);
                    }
                    None => {
                        prefs.set_has_wallpaper(false);
                        app.error("That picture couldn't be opened.");
                    }
                }
                app.apply_theme();
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_is_readable() {
        let mut ids = std::collections::HashSet::new();
        for p in PALETTES.iter().chain(&STRONG) {
            assert!(ids.insert(p.id), "duplicate {}", p.id);
            for (what, c, min) in [("text", p.text, 7.0), ("muted text", p.muted, 4.2)] {
                assert!(c <= 0xFF_FFFF, "{} {what} is not a colour", p.name);
                for bg in [p.window, p.sidebar, p.surface, p.surface_alt, p.raised] {
                    assert!(contrast(c, bg) >= min, "{}: {what} on {bg:06X} is {:.2}", p.name, contrast(c, bg));
                }
            }
            assert_eq!(luminance(p.window) < 0.2, p.dark, "{}", p.name);
            if p.id.starts_with("strong") {
                for c in [p.text, p.muted, p.faint] {
                    assert!([p.window, p.surface_alt, p.hover].iter().all(|bg| contrast(c, *bg) >= 7.0), "{} {c:06X}", p.id);
                }
                assert!(contrast(p.accent, p.window) >= 7.0 && contrast(p.border, p.window) >= 4.5);
            }
            assert!(contrast(p.accent, p.surface) >= 3.0, "{} accent {:.2}", p.name, contrast(p.accent, p.surface));
        }
    }

    #[test]
    fn terminal_schemes_are_readable() {
        for s in TERM_SCHEMES {
            assert!(contrast(s.fg, s.bg) >= 4.5, "{}", s.name);
            for (i, c) in s.ansi.iter().enumerate().skip(1) {
                assert!(contrast(*c, s.bg) >= 1.8, "{} colour {i}: {:.2}", s.name, contrast(*c, s.bg));
            }
        }
    }

    #[test]
    fn hex_colours() {
        assert_eq!(parse_hex("#1FA393"), Some(0x1FA393));
        assert_eq!(parse_hex("1a3"), Some(0x11AA33));
        assert_eq!(parse_hex("teal"), None);
        assert_eq!(mix(0x000000, 0xFFFFFF, 0.5), 0x808080);
    }
}
