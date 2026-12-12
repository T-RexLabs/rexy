//! Built-in terminal themes and their presentation settings.

use super::{
    components::{Border, Components, ComposerFrame, HeaderStyle, PanelStyle, SpinnerStyle},
    palette, Theme,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Preset {
    #[default]
    Default,
    FlightDeck,
    MissionControl,
    Phosphor,
    Blueprint,
    Carbon,
    Nostromo,
    Expedition,
}

impl Preset {
    pub(crate) const ALL: &'static [(&'static str, Self)] = &[
        ("Default", Self::Default),
        ("Flight Deck", Self::FlightDeck),
        ("Mission Control", Self::MissionControl),
        ("Phosphor", Self::Phosphor),
        ("Blueprint", Self::Blueprint),
        ("Carbon", Self::Carbon),
        ("Nostromo", Self::Nostromo),
        ("Expedition", Self::Expedition),
    ];

    pub(crate) fn theme(self) -> Theme {
        let palette = match self {
            Self::Default => return Theme::default(),
            Self::FlightDeck => palette::flight_deck(),
            Self::MissionControl => palette::mission_control(),
            Self::Phosphor => palette::phosphor(),
            Self::Blueprint => palette::blueprint(),
            Self::Carbon => palette::carbon(),
            Self::Nostromo => palette::nostromo(),
            Self::Expedition => palette::expedition(),
        };
        palette.resolve(self, self.components())
    }

    fn components(self) -> Components {
        let mut style = Components::default();
        match self {
            Self::Default => {}
            Self::FlightDeck => style = instrument_panel(),
            Self::MissionControl => {
                style = instrument_panel();
                style.activity.spinner = SpinnerStyle::Segments;
                style.activity.interval_ms = 140;
            }
            Self::Phosphor => {
                style.menu.border = Border::Minimal;
                style.activity.spinner = SpinnerStyle::Line;
                style.activity.interval_ms = 120;
                style.footer = PanelStyle::Instrument;
            }
            Self::Blueprint => {
                style = instrument_panel();
                style.header = HeaderStyle::Ruler;
                style.activity.spinner = SpinnerStyle::Line;
            }
            Self::Carbon => style.menu.border = Border::Minimal,
            Self::Nostromo => {
                style = instrument_panel();
                style.composer.frame = ComposerFrame::Heavy;
                style.menu.border = Border::Heavy;
                style.activity.spinner = SpinnerStyle::Segments;
                style.activity.interval_ms = 180;
            }
            Self::Expedition => {
                style.footer = PanelStyle::Instrument;
                style.activity.timer = PanelStyle::Instrument;
            }
        }
        style
    }
}

fn instrument_panel() -> Components {
    let mut style = Components {
        header: HeaderStyle::Instrument,
        footer: PanelStyle::Instrument,
        ..Components::default()
    };
    style.composer.frame = ComposerFrame::Instrument;
    style.menu.border = Border::Square;
    style.activity.timer = PanelStyle::Instrument;
    style
}
