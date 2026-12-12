use ratatui_core::style::Color;
use serde::{Deserialize, Serialize};

mod components;
mod palette;
mod preference;
mod preset;

pub(crate) use components::{
    ActivityStyle, Border, ComposerFrame, HeaderStyle, PanelStyle, SpinnerStyle,
};
pub(crate) use preference::Preference;
pub(crate) use preset::Preset;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Theme {
    pub(crate) preset: Preset,
    pub(crate) components: components::Components,
    pub(crate) metadata: Color,
    pub(crate) surface: SurfaceColors,
    pub(crate) markdown: MarkdownColors,
    pub(crate) activity: ActivityColors,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            preset: Preset::Default,
            components: components::Components::default(),
            metadata: Color::Rgb(151, 164, 182),
            surface: SurfaceColors::default(),
            markdown: MarkdownColors::default(),
            activity: ActivityColors::default(),
        }
    }
}

/// Colors of the client's own chrome: menus, dialogs, the composer, sent
/// messages, and shortcut hints.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct SurfaceColors {
    pub(crate) background: Color,
    pub(crate) foreground: Color,
    /// Keys, markers, focused frames, and titles.
    pub(crate) accent: Color,
    /// Hints and secondary labels.
    pub(crate) muted: Color,
    /// Text on menus, dialogs, and the composer.
    pub(crate) text: Color,
    /// Secondary text on menus, dialogs, and the composer.
    pub(crate) text_muted: Color,
    pub(crate) menu_background: Color,
    pub(crate) menu_border: Color,
    /// Search and input fields.
    pub(crate) field_background: Color,
    /// The selected row in lists.
    pub(crate) selection_background: Color,
    pub(crate) composer_background: Color,
    /// Background of sent messages.
    pub(crate) message_background: Color,
    /// Rail beside sent messages.
    pub(crate) message_border: Color,
}

impl Default for SurfaceColors {
    fn default() -> Self {
        Self {
            background: Color::Reset,
            foreground: Color::Reset,
            accent: Color::LightCyan,
            muted: Color::Gray,
            text: Color::Rgb(227, 232, 240),
            text_muted: Color::Rgb(168, 177, 190),
            menu_background: Color::Rgb(24, 30, 38),
            menu_border: Color::Rgb(64, 81, 94),
            field_background: Color::Rgb(36, 45, 56),
            selection_background: Color::Rgb(60, 73, 88),
            composer_background: Color::Rgb(28, 37, 44),
            message_background: Color::Rgb(32, 40, 49),
            message_border: Color::Rgb(102, 141, 150),
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct MarkdownColors {
    pub(crate) heading: Color,
    pub(crate) strong: Color,
    pub(crate) emphasis: Color,
    pub(crate) link: Color,
    pub(crate) inline_code: Color,
    pub(crate) code: Color,
    pub(crate) code_background: Color,
    pub(crate) code_language: Color,
    pub(crate) quote: Color,
    pub(crate) marker: Color,
    pub(crate) table_header: Color,
    pub(crate) muted: Color,
    pub(crate) diff: DiffColors,
}

impl Default for MarkdownColors {
    fn default() -> Self {
        Self {
            heading: Color::LightCyan,
            strong: Color::Rgb(214, 203, 245),
            emphasis: Color::Rgb(234, 204, 159),
            link: Color::Rgb(151, 187, 237),
            inline_code: Color::Rgb(166, 213, 174),
            code: Color::Rgb(211, 224, 238),
            code_background: Color::Rgb(28, 34, 43),
            code_language: Color::Rgb(183, 163, 220),
            quote: Color::Rgb(173, 185, 206),
            marker: Color::Rgb(125, 170, 188),
            table_header: Color::Rgb(163, 188, 236),
            muted: Color::Gray,
            diff: DiffColors::default(),
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct DiffColors {
    pub(crate) added: Color,
    pub(crate) removed: Color,
    pub(crate) added_background: Color,
    pub(crate) removed_background: Color,
}

impl Default for DiffColors {
    fn default() -> Self {
        Self {
            added: Color::Rgb(184, 226, 197),
            removed: Color::Rgb(244, 187, 188),
            added_background: Color::Rgb(28, 48, 42),
            removed_background: Color::Rgb(56, 38, 45),
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ActivityColors {
    pub(crate) working: Color,
    pub(crate) success: Color,
    pub(crate) warning: Color,
    pub(crate) error: Color,
    pub(crate) summary: Color,
    pub(crate) notice: Color,
}

impl Default for ActivityColors {
    fn default() -> Self {
        Self {
            working: Color::LightCyan,
            success: Color::Rgb(165, 201, 181),
            warning: Color::Rgb(234, 193, 126),
            error: Color::Rgb(249, 157, 160),
            summary: Color::Rgb(155, 182, 213),
            notice: Color::Gray,
        }
    }
}
