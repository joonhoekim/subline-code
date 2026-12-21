//! Colours for workbench controls. Terminal content keeps its own colours.
use ratatui::style::Color;
use std::{cell::Cell, env, fs, io, path::PathBuf};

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

// Only the UI thread draws or changes colours. Keep workers and tests isolated.
thread_local! {
    static PALETTES: Cell<[Theme; 2]> = const { Cell::new([DEFAULT, TERMINAL]) };
}

pub fn get() -> Theme {
    PALETTES.get()[0]
}

pub fn toggle() {
    let [current, other] = PALETTES.get();
    PALETTES.set([other, current]);
}

pub fn init() -> Result<(), String> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| env::var_os("HOME").map(|dir| PathBuf::from(dir).join(".config")));
    let mut config = String::new();
    if let Some(dir) = base {
        match fs::read_to_string(dir.join("slc/theme.conf")) {
            Ok(text) => config = text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("Cannot read slc/theme.conf · {e}")),
        }
    }
    let preset = env::var("SLC_THEME").ok();
    PALETTES.set(parse(&config, preset.as_deref())?);
    Ok(())
}

fn parse(config: &str, preset: Option<&str>) -> Result<[Theme; 2], String> {
    let mut selected = "default";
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
    let [mut current, other] = match preset.unwrap_or(selected) {
        "default" => [DEFAULT, TERMINAL],
        "terminal" => [TERMINAL, DEFAULT],
        _ => return Err("Theme preset must be default or terminal".into()),
    };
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
    Ok([current, other])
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
    fn overrides_follow_preset_selection_and_survive_toggle() {
        let config = "# toolbar\nmint = #18ABff\npreset = terminal\nrule=91\nbase=reset";
        let [custom, alternate] = parse(config, None).unwrap();
        assert_eq!(custom.blue, TERMINAL.blue);
        assert_eq!(custom.mint, Color::Rgb(24, 171, 255));
        assert_eq!(custom.rule, Color::Indexed(91));
        assert_eq!(alternate, DEFAULT);
        PALETTES.set(parse(config, Some("default")).unwrap());
        let first = get();
        assert_eq!(first.base, Color::Reset);
        assert_eq!(first.blue, DEFAULT.blue);
        toggle();
        assert_eq!(get(), TERMINAL);
        toggle();
        assert_eq!(get(), first);
        PALETTES.set([DEFAULT, TERMINAL]);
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
            let error = parse(input, None).unwrap_err();
            assert!(!error.contains(char::is_control));
        }
    }
}
