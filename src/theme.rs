//! Workbench colours and the default text and background for terminal panes.
use crate::settings::{Preferences, TerminalColors};
use ratatui::style::Color;
use std::{cell::Cell, env, path::Path, process::Command};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub base: Color,
    pub side: Color,
    pub rule: Color,
    pub text: Color,
    pub muted: Color,
    pub mint: Color,
    pub gold: Color,
    pub blue: Color,
    pub red: Color,
    pub selected: Color,
}

const DEFAULT: Theme = Theme {
    base: Color::Rgb(16, 20, 28),
    side: Color::Rgb(23, 28, 37),
    rule: Color::Rgb(50, 60, 76),
    text: Color::Rgb(218, 225, 236),
    muted: Color::Rgb(135, 149, 171),
    mint: Color::Rgb(114, 224, 185),
    gold: Color::Rgb(251, 193, 110),
    blue: Color::Rgb(145, 180, 255),
    red: Color::Rgb(250, 135, 142),
    selected: Color::Rgb(34, 61, 61),
};

const TERMINAL: Theme = Theme {
    base: Color::Reset,
    side: Color::Reset,
    rule: Color::DarkGray,
    text: Color::Reset,
    muted: Color::Gray,
    mint: Color::Cyan,
    gold: Color::Yellow,
    blue: Color::Blue,
    red: Color::Red,
    selected: Color::Black,
};

// Surface, sidebar, dividers, selection, text, muted text, then the four accents.
const fn palette(rgb: [u32; 10]) -> Theme {
    let [
        base,
        side,
        rule,
        selected,
        text,
        muted,
        mint,
        gold,
        blue,
        red,
    ] = rgb;
    Theme {
        base: Color::from_u32(base),
        side: Color::from_u32(side),
        rule: Color::from_u32(rule),
        selected: Color::from_u32(selected),
        text: Color::from_u32(text),
        muted: Color::from_u32(muted),
        mint: Color::from_u32(mint),
        gold: Color::from_u32(gold),
        blue: Color::from_u32(blue),
        red: Color::from_u32(red),
    }
}

#[rustfmt::skip]
const BUILTINS: &[(&str, Theme)] = &[
    ("midnight", palette([0x0e152c, 0x141f3b, 0x293856, 0x193f58, 0xe1ebff, 0xa2b5d3,
                          0x60e4ef, 0xffd791, 0xa1b4ff, 0xff92a2])),
    ("glacier",  palette([0xf6fbff, 0xe8f1fa, 0xc9d9e9, 0xc4e4fa, 0x132a44, 0x425b72,
                          0x005e90, 0x824700, 0x3c4595, 0xa22249])),
    ("ember",    palette([0x201918, 0x2a211f, 0x47342d, 0x503129, 0xffecdb, 0xc5ac9c,
                          0xffb380, 0xffd66e, 0x8edede, 0xff92a0])),
    ("paper",    palette([0xfffbf0, 0xf6efdf, 0xe3d6bf, 0xf5d7b9, 0x362822, 0x655448,
                          0x943711, 0x704700, 0x17597b, 0x9f2046])),
    ("orchid",   palette([0x21192e, 0x2c223b, 0x443351, 0x4e305a, 0xf7ecff, 0xc6afda,
                          0xf4afff, 0xffd289, 0x99ceff, 0xff96a8])),
    ("sage",     palette([0xf7faf3, 0xe9f0e5, 0xd2deca, 0xc9e4ce, 0x1d3026, 0x4b6053,
                          0x005d47, 0x794500, 0x315582, 0x9f3041])),
];

#[derive(Clone, Copy, Debug)]
pub(crate) struct Palettes {
    current: Theme,
    other: Option<Theme>,
    names: [&'static str; 2],
}

const LEGACY: Palettes = Palettes {
    current: DEFAULT,
    other: Some(TERMINAL),
    names: ["default", "terminal"],
};

// Only the UI thread draws or changes colours. Keep workers and tests isolated.
thread_local! {
    static PALETTES: Cell<Palettes> = const { Cell::new(LEGACY) };
    static CUSTOM: Cell<Option<(crate::settings::Theme, Theme)>> = const { Cell::new(None) };
}

pub fn get() -> Theme {
    PALETTES.get().current
}

/// Resolve an independent preset once per change, even with several live panes.
pub fn terminal(prefs: &Preferences) -> Theme {
    match prefs.terminal_colors {
        TerminalColors::Workspace => get(),
        TerminalColors::Original => TERMINAL,
        TerminalColors::Custom => {
            let choice = prefs.terminal_theme;
            if let Some((key, theme)) = CUSTOM.get()
                && key == choice
            {
                return theme;
            }
            let theme = previews(std::iter::once(choice.preset()))
                .into_iter()
                .next()
                .and_then(Result::ok)
                .map_or(TERMINAL, Palettes::sample);
            CUSTOM.set(Some((choice, theme)));
            theme
        }
    }
}

pub fn source() -> &'static str {
    PALETTES.get().names[0]
}

pub fn toggle() {
    let mut palettes = PALETTES.get();
    let next = palettes.other.unwrap_or_else(slt_palette);
    palettes.other = Some(palettes.current);
    palettes.current = next;
    palettes.names.swap(0, 1);
    PALETTES.set(palettes);
}

fn slt_palette() -> Theme {
    let bin = env::var_os("SUBLINE_TERMINAL_BIN")
        .filter(|name| Path::new(name).is_absolute())
        .unwrap_or_else(|| "subline-terminal".into());
    let read = |key| {
        let output = Command::new(&bin)
            .args(["config", "get", key])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
    };
    let load = || {
        let text = colour(&read("colors.foreground")?)?;
        let base = colour(&read("colors.background")?)?;
        let names: [String; 16] = serde_json::from_str(&read("colors.palette")?).ok()?;
        let mut palette = [Color::Reset; 16];
        for (c, name) in palette.iter_mut().zip(names) {
            *c = colour(&name)?;
        }
        Some(from_palette(base, text, palette))
    };
    load().unwrap_or_else(|| {
        let c = subline_terminal_proto::Colors::default();
        let rgb = |[r, g, b]: [u8; 3]| Color::Rgb(r, g, b);
        from_palette(rgb(c.background), rgb(c.foreground), c.named.map(rgb))
    })
}

fn from_palette(base: Color, text: Color, names: [Color; 16]) -> Theme {
    let mix = |percent: u16| {
        let (Color::Rgb(r, g, b), Color::Rgb(x, y, z)) = (base, text) else {
            return base;
        };
        let channel =
            |a: u8, b: u8| ((u16::from(a) * (100 - percent) + u16::from(b) * percent) / 100) as u8;
        Color::Rgb(channel(r, x), channel(g, y), channel(b, z))
    };
    Theme {
        base,
        text,
        side: mix(5),
        rule: mix(20),
        muted: mix(65),
        selected: mix(16),
        red: names[1],
        gold: names[3],
        blue: names[4],
        mint: names[6],
    }
}

pub fn snapshot() -> Palettes {
    PALETTES.get()
}

pub fn restore(palettes: Palettes) {
    PALETTES.set(palettes)
}

impl Palettes {
    pub fn sample(self) -> Theme {
        self.current
    }
}

/// Resolve the swatches once when the chooser opens. Reading slt starts a process.
pub fn previews(
    presets: impl Iterator<Item = Option<&'static str>>,
) -> Vec<Result<Palettes, String>> {
    let config = crate::setting("theme.conf").map(Option::unwrap_or_default);
    let mut slt = None;
    presets
        .map(|preset| {
            parse(config.as_deref().map_err(Clone::clone)?, preset, || {
                *slt.get_or_insert_with(slt_palette)
            })
        })
        .collect()
}

pub fn init(preference: Option<&str>) -> Result<(), String> {
    let config = crate::setting("theme.conf")?.unwrap_or_default();
    let preset = env::var("SLC_THEME").ok();
    PALETTES.set(parse(
        &config,
        preset.as_deref().or(preference),
        slt_palette,
    )?);
    Ok(())
}

fn parse(
    config: &str,
    preset: Option<&str>,
    slt: impl FnOnce() -> Theme,
) -> Result<Palettes, String> {
    let mut selected = "slt";
    let mut overrides = Vec::new();
    for (i, line) in config.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let number = i + 1;
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| format!("theme.conf line {number} · expected key=value"))?;
        let (key, value) = (key.trim(), value.trim());
        if key == "preset" {
            selected = value;
        } else {
            overrides.push((number, key, value));
        }
    }
    let mut palettes = match preset.unwrap_or(selected) {
        "slt" => Palettes {
            current: slt(),
            other: Some(TERMINAL),
            names: ["slt", "terminal"],
        },
        "default" => LEGACY,
        "terminal" => Palettes {
            current: TERMINAL,
            other: None,
            names: ["terminal", "slt"],
        },
        key => {
            let &(name, current) = BUILTINS
                .iter()
                .find(|(name, _)| *name == key)
                .ok_or("Unknown theme preset. See Settings for available themes.")?;
            Palettes {
                current,
                names: [name, "terminal"],
                ..LEGACY
            }
        }
    };
    let current = &mut palettes.current;
    for (number, key, value) in overrides {
        let target = match key {
            "base" => &mut current.base,
            "side" => &mut current.side,
            "rule" => &mut current.rule,
            "text" => &mut current.text,
            "muted" => &mut current.muted,
            "mint" => &mut current.mint,
            "gold" => &mut current.gold,
            "blue" => &mut current.blue,
            "red" => &mut current.red,
            "selected" => &mut current.selected,
            _ => return Err(format!("theme.conf line {number} · unknown colour name")),
        };
        *target = colour(value).ok_or_else(|| {
            format!("theme.conf line {number} · expected #RRGGBB, 0–255 or reset")
        })?;
    }
    Ok(palettes)
}

fn colour(value: &str) -> Option<Color> {
    if value == "reset" {
        return Some(Color::Reset);
    }
    if let Some(hex) = value.strip_prefix('#') {
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        return Some(Color::Rgb(r, g, b));
    }
    value.parse::<u8>().ok().map(Color::Indexed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_modes_match_the_workspace_host_or_independent_choice() {
        let mut prefs = Preferences::default();
        let paper = parse("", Some("paper"), || unreachable!()).unwrap();
        let previous = snapshot();
        restore(paper);
        assert_eq!(terminal(&prefs), paper.sample());
        prefs.terminal_colors = TerminalColors::Original;
        assert_eq!(terminal(&prefs), TERMINAL);
        prefs.terminal_colors = TerminalColors::Custom;
        prefs.terminal_theme = crate::settings::Theme::Ember;
        let separate = terminal(&prefs);
        toggle();
        assert_eq!(terminal(&prefs), separate);
        restore(previous);
    }

    #[test]
    fn builtins_keep_labels_readable_on_all_control_backgrounds() {
        fn luminance(color: Color) -> f64 {
            let Color::Rgb(r, g, b) = color else {
                panic!("Expected an RGB preset")
            };
            let channel = |x| {
                let x = f64::from(x) / 255.;
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
        }
        for &(name, p) in BUILTINS {
            let resolved = parse("", Some(name), || unreachable!()).unwrap();
            assert_eq!(resolved.current, p);
            for bg in [p.base, p.side, p.rule, p.selected] {
                for fg in [p.text, p.muted, p.mint, p.blue, p.red, p.gold] {
                    let (a, b) = (luminance(fg), luminance(bg));
                    let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                    assert!(contrast >= 4.5, "{name} · {fg:?} on {bg:?}");
                }
            }
        }
    }

    #[test]
    fn overrides_follow_preset_selection_and_survive_toggle() {
        let config = "# toolbar\nmint = #18ABff\npreset = terminal\nrule=91\nbase=reset";
        let custom = parse(config, None, || panic!("terminal mode must not start slt"))
            .unwrap()
            .current;
        assert_eq!(custom.blue, TERMINAL.blue);
        assert_eq!(custom.mint, Color::Rgb(24, 171, 255));
        assert_eq!(custom.rule, Color::Indexed(91));
        PALETTES.set(parse(config, Some("default"), || DEFAULT).unwrap());
        let first = get();
        assert_eq!(first.base, Color::Reset);
        assert_eq!(first.blue, DEFAULT.blue);
        toggle();
        assert_eq!(get(), TERMINAL);
        toggle();
        assert_eq!(get(), first);
        PALETTES.set(LEGACY);
    }

    #[test]
    fn slt_uses_the_configured_colours_even_with_a_light_background() {
        let fg = Color::Rgb(0, 0, 0);
        let bg = Color::Rgb(250, 250, 250);
        let slt = from_palette(bg, fg, [Color::Cyan; 16]);
        let palettes = parse("preset=slt", None, || slt).unwrap();
        let current = palettes.current;
        assert_eq!(
            (current.base, current.text, current.blue),
            (bg, fg, Color::Cyan)
        );
        assert_eq!(current.side, Color::Rgb(237, 237, 237));
        assert_eq!(palettes.other, Some(TERMINAL));
        assert_eq!(
            parse("", Some("terminal"), || slt).unwrap().current,
            TERMINAL
        );
    }

    #[test]
    fn invalid_config_does_not_echo_control_characters() {
        for input in [
            "side=256",
            "text=#00",
            "base=#💙12",
            "blue=\x1b[1m",
            "red",
            "\x1b=reset",
            "preset=other",
        ] {
            let error = parse(input, None, || DEFAULT).unwrap_err();
            assert!(!error.contains(char::is_control));
        }
    }
}
