//! Styled text that `ui.lua` returns for panels and the status line.

use crate::theme::Theme;
use ratatui_core::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use serde::Deserialize;

pub(crate) const MAX_SPANS: usize = 32;
const MAX_LINE_BYTES: usize = 512;

/// A plain string or a list of spans.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub(crate) enum StyledLine {
    Plain(String),
    Spans(Vec<SpanSpec>),
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub(crate) enum SpanSpec {
    Plain(String),
    Styled(StyledSpan),
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct StyledSpan {
    text: String,
    role: Option<Role>,
    fg: Option<Color>,
    bg: Option<Color>,
    #[serde(default)]
    bold: bool,
    #[serde(default)]
    italic: bool,
    #[serde(default)]
    dim: bool,
}

/// A theme color that follows the user's `theme` settings.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    Working,
    Success,
    Warning,
    Error,
    Notice,
    Muted,
    Metadata,
    Heading,
    Link,
    Code,
}

impl StyledLine {
    /// Checks the span count and text size that a callback may return.
    pub(crate) fn within_limits(&self) -> bool {
        match self {
            Self::Plain(text) => text.len() <= MAX_LINE_BYTES,
            Self::Spans(spans) => {
                spans.len() <= MAX_SPANS
                    && spans.iter().map(|span| span.text().len()).sum::<usize>() <= MAX_LINE_BYTES
            }
        }
    }

    pub(crate) fn width(&self) -> usize {
        use unicode_width::UnicodeWidthStr;

        match self {
            Self::Plain(text) => one_line(text).width(),
            Self::Spans(spans) => spans.iter().map(|span| one_line(span.text()).width()).sum(),
        }
    }

    pub(crate) fn render(&self, theme: &Theme) -> Line<'static> {
        match self {
            Self::Plain(text) => Line::raw(one_line(text)),
            Self::Spans(spans) => Line::from(
                spans
                    .iter()
                    .map(|span| span.render(theme))
                    .collect::<Vec<_>>(),
            ),
        }
    }
}

impl SpanSpec {
    fn text(&self) -> &str {
        match self {
            Self::Plain(text) => text,
            Self::Styled(span) => &span.text,
        }
    }

    fn render(&self, theme: &Theme) -> Span<'static> {
        match self {
            Self::Plain(text) => Span::raw(one_line(text)),
            Self::Styled(span) => Span::styled(one_line(&span.text), span.style(theme)),
        }
    }
}

impl StyledSpan {
    /// An explicit `fg` takes precedence over the color of `role`.
    fn style(&self, theme: &Theme) -> Style {
        let mut style = Style::default();
        if let Some(color) = self.fg.or_else(|| self.role.map(|role| role.color(theme))) {
            style = style.fg(color);
        }
        if let Some(color) = self.bg {
            style = style.bg(color);
        }
        for (enabled, modifier) in [
            (self.bold, Modifier::BOLD),
            (self.italic, Modifier::ITALIC),
            (self.dim, Modifier::DIM),
        ] {
            if enabled {
                style = style.add_modifier(modifier);
            }
        }
        style
    }
}

impl Role {
    fn color(self, theme: &Theme) -> Color {
        match self {
            Self::Working => theme.activity.working,
            Self::Success => theme.activity.success,
            Self::Warning => theme.activity.warning,
            Self::Error => theme.activity.error,
            Self::Notice => theme.activity.notice,
            Self::Muted => theme.markdown.muted,
            Self::Metadata => theme.metadata,
            Self::Heading => theme.markdown.heading,
            Self::Link => theme.markdown.link,
            Self::Code => theme.markdown.inline_code,
        }
    }
}

fn one_line(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_lua::{mlua::LuaSerdeExt, Engine};
    use std::path::Path;

    fn line(source: &str) -> rexy_lua::mlua::Result<StyledLine> {
        let engine = Engine::new()?;
        let value = engine.evaluate_value(source.as_bytes(), Path::new("fixture.lua"))?;
        engine.lua().from_value(value)
    }

    #[test]
    fn renders_roles_explicit_colors_and_plain_text() -> rexy_lua::mlua::Result<()> {
        let theme = Theme::default();
        let styled = line(
            "return { 'ok ', { text = 'pass', role = 'success', bold = true }, \
             { text = '!', role = 'error', fg = '#010203' } }",
        )?;
        let rendered = styled.render(&theme);
        assert_eq!(rendered.spans[0].content, "ok ");
        assert_eq!(rendered.spans[1].style.fg, Some(theme.activity.success));
        assert!(rendered.spans[1]
            .style
            .add_modifier
            .contains(Modifier::BOLD));
        assert_eq!(rendered.spans[2].style.fg, Some(Color::Rgb(1, 2, 3)));
        assert_eq!(styled.width(), 8);

        assert_eq!(
            line("return 'a\\tb'")?.render(&theme).spans[0].content,
            "a b"
        );
        assert!(line("return { { text = 'x', role = 'loud' } }").is_err());
        assert!(line("return { { text = 'x', blink = true } }").is_err());
        assert!(!StyledLine::Plain("x".repeat(513)).within_limits());
        Ok(())
    }
}
