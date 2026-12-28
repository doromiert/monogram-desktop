//! How a chat-group tab is drawn: icon and text, icon only, or text only.
//!
//! The choice is stored once per profile under `PREF_KEY`. Pure logic only: it decides which parts
//! of a tab to draw, and the GTK layer draws them.
//!
//! Icon-only tabs fall back to text for groups without an icon of their own, so a tab is never
//! empty.

/// Preference key under which the chosen style is stored.
pub const PREF_KEY: &str = "folder_tab_style";

/// How a chat-group tab is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabStyle {
    /// The group icon followed by its name. This is the default.
    #[default]
    IconAndText,
    /// The group icon only, or the name when the group has no icon.
    IconOnly,
    /// The group name only.
    TextOnly,
}

/// Which parts of a tab to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts {
    /// Draw the group icon.
    pub icon: bool,
    /// Draw the group name.
    pub text: bool,
}

impl TabStyle {
    /// Every style, in the order they are listed in Preferences.
    pub const ALL: [TabStyle; 3] = [TabStyle::IconAndText, TabStyle::IconOnly, TabStyle::TextOnly];

    /// Stored value: "both", "icon", "text".
    pub fn key(self) -> &'static str {
        match self {
            TabStyle::IconAndText => "both",
            TabStyle::IconOnly => "icon",
            TabStyle::TextOnly => "text",
        }
    }

    /// Unknown or empty text gives the default (IconAndText); never panics.
    pub fn from_key(key: &str) -> Self {
        match key {
            "both" => TabStyle::IconAndText,
            "icon" => TabStyle::IconOnly,
            "text" => TabStyle::TextOnly,
            _ => TabStyle::default(),
        }
    }

    /// Title for the preferences list, title case per the GNOME HIG: "Icons and Text", "Icons Only", "Text Only".
    pub fn title(self) -> &'static str {
        match self {
            TabStyle::IconAndText => "Icons and Text",
            TabStyle::IconOnly => "Icons Only",
            TabStyle::TextOnly => "Text Only",
        }
    }

    /// Position in ALL.
    pub fn index(self) -> u32 {
        match self {
            TabStyle::IconAndText => 0,
            TabStyle::IconOnly => 1,
            TabStyle::TextOnly => 2,
        }
    }

    /// Out-of-range gives the default.
    pub fn from_index(index: u32) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or_default()
    }

    /// What to draw for a tab. `has_icon`: the group has an icon of its own.
    /// IconAndText: icon if has_icon, always text.
    /// IconOnly: icon if has_icon; text only when there is no icon (a tab must never be empty).
    /// TextOnly: text only.
    pub fn parts(self, has_icon: bool) -> Parts {
        match self {
            TabStyle::IconAndText => Parts { icon: has_icon, text: true },
            TabStyle::IconOnly => Parts { icon: has_icon, text: !has_icon },
            TabStyle::TextOnly => Parts { icon: false, text: true },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        for style in TabStyle::ALL {
            assert_eq!(TabStyle::from_key(style.key()), style);
        }
    }

    #[test]
    fn stored_keys_are_the_documented_values() {
        assert_eq!(TabStyle::IconAndText.key(), "both");
        assert_eq!(TabStyle::IconOnly.key(), "icon");
        assert_eq!(TabStyle::TextOnly.key(), "text");
    }

    #[test]
    fn unknown_keys_give_the_default() {
        assert_eq!(TabStyle::from_key(""), TabStyle::IconAndText);
        assert_eq!(TabStyle::from_key("nonsense"), TabStyle::IconAndText);
        // Stored keys are lowercase, so this is not recognised.
        assert_eq!(TabStyle::from_key("BOTH"), TabStyle::IconAndText);
    }

    #[test]
    fn titles_are_distinct_and_non_empty() {
        let titles: Vec<&str> = TabStyle::ALL.iter().map(|s| s.title()).collect();
        assert!(titles.iter().all(|t| !t.is_empty()));
        for (i, a) in titles.iter().enumerate() {
            for b in &titles[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn index_round_trips() {
        for style in TabStyle::ALL {
            assert_eq!(TabStyle::from_index(style.index()), style);
        }
        for (i, style) in TabStyle::ALL.iter().enumerate() {
            assert_eq!(style.index(), i as u32);
        }
    }

    #[test]
    fn out_of_range_index_gives_the_default() {
        assert_eq!(TabStyle::from_index(3), TabStyle::IconAndText);
        assert_eq!(TabStyle::from_index(u32::MAX), TabStyle::IconAndText);
    }

    #[test]
    fn parts_truth_table() {
        assert_eq!(TabStyle::IconAndText.parts(true), Parts { icon: true, text: true });
        assert_eq!(TabStyle::IconAndText.parts(false), Parts { icon: false, text: true });
        assert_eq!(TabStyle::IconOnly.parts(true), Parts { icon: true, text: false });
        assert_eq!(TabStyle::IconOnly.parts(false), Parts { icon: false, text: true });
        assert_eq!(TabStyle::TextOnly.parts(true), Parts { icon: false, text: true });
        assert_eq!(TabStyle::TextOnly.parts(false), Parts { icon: false, text: true });
    }

    #[test]
    fn a_tab_is_never_empty() {
        for style in TabStyle::ALL {
            for has_icon in [true, false] {
                let parts = style.parts(has_icon);
                assert!(parts.icon || parts.text, "{style:?} with has_icon={has_icon} is empty");
            }
        }
    }

    #[test]
    fn all_has_no_duplicates() {
        for (i, a) in TabStyle::ALL.iter().enumerate() {
            for b in &TabStyle::ALL[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn default_is_icon_and_text() {
        assert_eq!(TabStyle::default(), TabStyle::IconAndText);
    }
}
