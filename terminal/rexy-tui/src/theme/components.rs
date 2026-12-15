//! Presentation choices that preserve the terminal's input and layout rules.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Components {
    pub(crate) menu: MenuStyle,
    pub(crate) composer: ComposerStyle,
    pub(crate) activity: ActivityStyle,
    pub(crate) header: HeaderStyle,
    pub(crate) footer: PanelStyle,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum HeaderStyle {
    #[default]
    Plain,
    Instrument,
    Ruler,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum PanelStyle {
    #[default]
    Plain,
    Instrument,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct MenuStyle {
    pub(crate) border: Border,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Border {
    #[default]
    Rounded,
    Square,
    Heavy,
    Minimal,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ComposerStyle {
    pub(crate) frame: ComposerFrame,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ComposerFrame {
    #[default]
    Rail,
    Instrument,
    Heavy,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum SpinnerStyle {
    #[default]
    Braille,
    Line,
    Segments,
    None,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ActivityStyle {
    pub(crate) spinner: SpinnerStyle,
    pub(crate) interval_ms: u64,
    pub(crate) timer: PanelStyle,
}

impl Default for ActivityStyle {
    fn default() -> Self {
        Self {
            spinner: SpinnerStyle::Braille,
            interval_ms: 80,
            timer: PanelStyle::Plain,
        }
    }
}
