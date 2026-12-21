//! Shared display rules for Workspace, Files and Changes.
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Each level records whether another sibling follows. Keep the nearest
/// ancestors when the tree is deeper than the available space.
pub fn guides(levels: &[bool], width: u16) -> String {
    let visible = &levels[levels.len().saturating_sub(width as usize)..];
    let Some((&more, ancestors)) = visible.split_last() else {
        return String::new();
    };
    ancestors
        .iter()
        .map(|&continues| if continues { '│' } else { ' ' })
        .chain(std::iter::once(if more { '├' } else { '└' }))
        .collect()
}

/// Preserve both the identifying prefix and the suffix (often an extension).
pub fn fit(name: &str, width: u16) -> String {
    let width = usize::from(width);
    if name.width() <= width {
        return name.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut end = name.len();
    let mut remaining = (width - 1) / 2;
    for (i, glyph) in name.grapheme_indices(true).rev() {
        let Some(room) = remaining.checked_sub(glyph.width()) else {
            break;
        };
        remaining = room;
        end = i;
    }
    let mut start = 0;
    remaining += width / 2;
    for glyph in name[..end].graphemes(true) {
        let Some(room) = remaining.checked_sub(glyph.width()) else {
            break;
        };
        remaining = room;
        start += glyph.len();
    }
    format!("{}…{}", &name[..start], &name[end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deeper_trees_keep_the_nearest_connectors() {
        let levels = [true, false, true, false];
        assert_eq!(guides(&levels, 4), "│ │└");
        assert_eq!(guides(&levels, 2), "│└");
        assert_eq!(guides(&levels, 0), "");
    }

    #[test]
    fn compact_names_keep_extensions_and_whole_graphemes() {
        assert_eq!(fit("window_coordinates.rs", 15), "window_…ates.rs");
        assert_eq!(fit("e\u{301}abcdef.rs", 7), "e\u{301}ab….rs");
        for width in 0..24 {
            let name = fit("설정👩‍💻테스트입니다.rs", width);
            assert!(name.width() <= usize::from(width), "{name}");
            assert_eq!(name.contains('👩'), name.contains("👩‍💻"));
        }
    }
}
