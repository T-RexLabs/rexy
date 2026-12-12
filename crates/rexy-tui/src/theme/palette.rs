//! Map each preset's palette to the same roles throughout the terminal.

use super::{
    components::Components, ActivityColors, DiffColors, MarkdownColors, Preset, SurfaceColors,
    Theme,
};
use ratatui_core::style::{Color, Color::Rgb};

pub(super) struct Palette {
    background: Color,
    panel: Color,
    field: Color,
    selection: Color,
    composer: Color,
    text: Color,
    muted: Color,
    line: Color,
    accent: Color,
    working: Color,
    success: Color,
    warning: Color,
    error: Color,
    emphasis: Color,
    inline_code: Color,
    added_background: Color,
    removed_background: Color,
}

impl Palette {
    pub(super) fn resolve(self, preset: Preset, components: Components) -> Theme {
        Theme {
            preset,
            components,
            metadata: self.muted,
            surface: SurfaceColors {
                background: self.background,
                foreground: self.text,
                accent: self.accent,
                muted: self.muted,
                text: self.text,
                text_muted: self.muted,
                menu_background: self.panel,
                menu_border: self.line,
                field_background: self.field,
                selection_background: self.selection,
                composer_background: self.composer,
                message_background: self.panel,
                message_border: self.line,
            },
            activity: ActivityColors {
                working: self.working,
                success: self.success,
                warning: self.warning,
                error: self.error,
                summary: self.muted,
                notice: self.muted,
            },
            markdown: MarkdownColors {
                heading: self.text,
                strong: self.text,
                emphasis: self.emphasis,
                link: self.working,
                inline_code: self.inline_code,
                code: self.text,
                code_background: self.field,
                code_language: self.muted,
                quote: self.muted,
                marker: self.line,
                table_header: self.text,
                muted: self.muted,
                diff: DiffColors {
                    added: self.success,
                    removed: self.error,
                    added_background: self.added_background,
                    removed_background: self.removed_background,
                },
            },
        }
    }
}

pub(super) fn flight_deck() -> Palette {
    Palette {
        background: Rgb(15, 20, 23),
        panel: Rgb(33, 41, 45),
        field: Rgb(23, 29, 32),
        selection: Rgb(65, 77, 81),
        composer: Rgb(48, 59, 64),
        text: Rgb(242, 237, 225),
        muted: Rgb(180, 189, 190),
        line: Rgb(117, 134, 139),
        accent: Rgb(255, 146, 83),
        working: Rgb(136, 221, 225),
        success: Rgb(154, 214, 174),
        warning: Rgb(255, 210, 117),
        error: Rgb(255, 134, 129),
        emphasis: Rgb(229, 203, 179),
        inline_code: Rgb(186, 223, 225),
        added_background: Rgb(23, 47, 41),
        removed_background: Rgb(57, 35, 38),
    }
}

pub(super) fn mission_control() -> Palette {
    Palette {
        background: Rgb(229, 225, 213),
        panel: Rgb(210, 206, 194),
        field: Rgb(244, 240, 229),
        selection: Rgb(250, 246, 236),
        composer: Rgb(219, 215, 203),
        text: Rgb(41, 45, 46),
        muted: Rgb(64, 66, 61),
        line: Rgb(117, 115, 102),
        accent: Rgb(150, 52, 22),
        working: Rgb(34, 94, 99),
        success: Rgb(35, 84, 57),
        warning: Rgb(115, 68, 0),
        error: Rgb(140, 35, 33),
        emphasis: Rgb(100, 62, 36),
        inline_code: Rgb(20, 78, 87),
        added_background: Rgb(209, 223, 204),
        removed_background: Rgb(240, 210, 199),
    }
}

pub(super) fn phosphor() -> Palette {
    Palette {
        background: Rgb(11, 17, 13),
        panel: Rgb(16, 27, 19),
        field: Rgb(8, 15, 10),
        selection: Rgb(32, 58, 40),
        composer: Rgb(20, 35, 25),
        text: Rgb(164, 219, 160),
        muted: Rgb(131, 185, 136),
        line: Rgb(82, 121, 87),
        accent: Rgb(184, 245, 169),
        working: Rgb(117, 203, 131),
        success: Rgb(179, 243, 157),
        warning: Rgb(228, 217, 141),
        error: Rgb(241, 168, 147),
        emphasis: Rgb(153, 217, 148),
        inline_code: Rgb(182, 244, 189),
        added_background: Rgb(25, 54, 32),
        removed_background: Rgb(56, 36, 34),
    }
}

pub(super) fn blueprint() -> Palette {
    Palette {
        background: Rgb(16, 38, 61),
        panel: Rgb(23, 53, 80),
        field: Rgb(12, 32, 54),
        selection: Rgb(37, 75, 104),
        composer: Rgb(21, 49, 75),
        text: Rgb(217, 233, 243),
        muted: Rgb(169, 200, 223),
        line: Rgb(113, 155, 184),
        accent: Rgb(142, 212, 240),
        working: Rgb(242, 200, 121),
        success: Rgb(152, 228, 193),
        warning: Rgb(255, 197, 138),
        error: Rgb(255, 165, 162),
        emphasis: Rgb(242, 213, 160),
        inline_code: Rgb(157, 225, 250),
        added_background: Rgb(19, 61, 68),
        removed_background: Rgb(66, 46, 65),
    }
}

pub(super) fn carbon() -> Palette {
    Palette {
        background: Rgb(17, 18, 20),
        panel: Rgb(27, 29, 32),
        field: Rgb(21, 22, 25),
        selection: Rgb(51, 55, 60),
        composer: Rgb(30, 32, 36),
        text: Rgb(228, 228, 231),
        muted: Rgb(166, 170, 176),
        line: Rgb(103, 111, 120),
        accent: Rgb(181, 187, 197),
        working: Rgb(141, 182, 217),
        success: Rgb(151, 201, 169),
        warning: Rgb(229, 196, 141),
        error: Rgb(231, 155, 155),
        emphasis: Rgb(210, 210, 215),
        inline_code: Rgb(195, 207, 223),
        added_background: Rgb(27, 44, 38),
        removed_background: Rgb(53, 36, 38),
    }
}

pub(super) fn nostromo() -> Palette {
    Palette {
        background: Rgb(21, 23, 19),
        panel: Rgb(36, 39, 31),
        field: Rgb(16, 18, 15),
        selection: Rgb(55, 58, 47),
        composer: Rgb(43, 46, 36),
        text: Rgb(216, 214, 184),
        muted: Rgb(179, 179, 154),
        line: Rgb(129, 131, 110),
        accent: Rgb(214, 163, 82),
        working: Rgb(166, 184, 135),
        success: Rgb(193, 213, 151),
        warning: Rgb(238, 199, 119),
        error: Rgb(243, 154, 125),
        emphasis: Rgb(224, 189, 133),
        inline_code: Rgb(205, 222, 171),
        added_background: Rgb(40, 53, 33),
        removed_background: Rgb(61, 39, 33),
    }
}

pub(super) fn expedition() -> Palette {
    Palette {
        background: Rgb(28, 33, 30),
        panel: Rgb(40, 47, 42),
        field: Rgb(21, 27, 24),
        selection: Rgb(56, 69, 60),
        composer: Rgb(48, 56, 50),
        text: Rgb(226, 221, 201),
        muted: Rgb(185, 190, 173),
        line: Rgb(132, 146, 131),
        accent: Rgb(214, 169, 106),
        working: Rgb(144, 182, 161),
        success: Rgb(169, 213, 163),
        warning: Rgb(236, 201, 133),
        error: Rgb(242, 159, 139),
        emphasis: Rgb(232, 196, 149),
        inline_code: Rgb(182, 218, 202),
        added_background: Rgb(37, 61, 49),
        removed_background: Rgb(67, 43, 40),
    }
}
