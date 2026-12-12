//! Built-in terminal themes.

use super::{
    components::{
        ActivityStyle, Border, Components, ComposerFrame, ComposerStyle, MenuStyle, PanelStyle,
    },
    ActivityColors, DiffColors, MarkdownColors, SurfaceColors, Theme,
};
use ratatui_core::style::Color::Rgb;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Preset {
    #[default]
    Default,
    FlightDeck,
}

impl Preset {
    pub(crate) fn theme(self) -> Theme {
        match self {
            Self::Default => Theme::default(),
            Self::FlightDeck => flight_deck(),
        }
    }
}

fn flight_deck() -> Theme {
    let enamel = Rgb(242, 237, 225);
    let stencil = Rgb(180, 189, 190);
    let graphite = Rgb(33, 41, 45);
    let steel = Rgb(48, 59, 64);
    let recess = Rgb(23, 29, 32);
    let line = Rgb(117, 134, 139);
    let orange = Rgb(255, 146, 83);
    let cyan = Rgb(136, 221, 225);
    let green = Rgb(154, 214, 174);
    let red = Rgb(255, 134, 129);

    Theme {
        preset: Preset::FlightDeck,
        metadata: stencil,
        surface: SurfaceColors {
            background: Rgb(15, 20, 23),
            foreground: enamel,
            accent: orange,
            muted: stencil,
            text: enamel,
            text_muted: stencil,
            menu_background: graphite,
            menu_border: line,
            field_background: recess,
            selection_background: Rgb(65, 77, 81),
            composer_background: steel,
            message_background: graphite,
            message_border: line,
        },
        activity: ActivityColors {
            working: cyan,
            success: green,
            warning: Rgb(255, 210, 117),
            error: red,
            summary: stencil,
            notice: stencil,
        },
        markdown: MarkdownColors {
            heading: enamel,
            strong: enamel,
            emphasis: Rgb(229, 203, 179),
            link: cyan,
            inline_code: Rgb(186, 223, 225),
            code: enamel,
            code_background: recess,
            code_language: stencil,
            quote: stencil,
            marker: line,
            table_header: enamel,
            muted: stencil,
            diff: DiffColors {
                added: green,
                removed: red,
                added_background: Rgb(23, 47, 41),
                removed_background: Rgb(57, 35, 38),
            },
        },
        components: Components {
            menu: MenuStyle {
                border: Border::Square,
            },
            composer: ComposerStyle {
                frame: ComposerFrame::Instrument,
            },
            activity: ActivityStyle {
                timer: PanelStyle::Instrument,
                ..ActivityStyle::default()
            },
            header: PanelStyle::Instrument,
            footer: PanelStyle::Instrument,
        },
    }
}
