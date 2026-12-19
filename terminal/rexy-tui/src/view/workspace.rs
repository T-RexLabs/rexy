//! The header row and the workspace overview.

use super::layout::{section, single_line};
use super::menu::trim_menu_text;
use super::style::{accent, activity_style, muted};
use crate::{
    activity::Tone,
    app::{clean, App, Phase},
    sessions,
    theme::HeaderStyle,
};
use ratatui_core::{
    layout::Rect,
    style::{Modifier, Style},
    terminal::Frame,
    text::{Line, Span},
};
use ratatui_widgets::paragraph::{Paragraph, Wrap};
use rexy_protocol::{ServerInfo, StartupModelSource, UserConfigSource};
use std::borrow::Cow;
use unicode_width::UnicodeWidthStr;

pub(super) fn header_view(frame: &mut Frame, app: &App, area: Rect) {
    let surface = &app.ui.theme.surface;
    let project = app.info.as_ref().and_then(|info| {
        info.workspace
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
    });
    let title = sessions::title(app.title.as_deref(), app.fallback_title.as_deref());
    if area.is_empty() {
        return;
    }
    let mut row = Rect { height: 1, ..area };
    let header = app.ui.theme.components.header;
    if header != HeaderStyle::Plain && area.width >= 32 {
        let id = Line::styled("REXY  /  ", accent(surface));
        let width = u16::try_from(id.width()).unwrap_or_default();
        frame.render_widget(id, row);
        row.x += width;
        row.width -= width;
        if area.height > 1 && (app.work_goal.is_none() || app.has_surface()) {
            let marks = (0..area.width)
                .map(|column| {
                    if header == HeaderStyle::Ruler
                        && (column % 10 == 0 || column + 1 == area.width)
                    {
                        '┼'
                    } else {
                        '─'
                    }
                })
                .collect::<String>();
            let rule = Line::styled(marks, surface.menu_border);
            frame.render_widget(rule, Rect::new(area.x, area.y + 1, area.width, 1));
        }
    }
    let project = project.map_or_else(String::new, |name| {
        trim_menu_text(&single_line(name), usize::from(area.width / 3).min(24))
    });
    let project_width = u16::try_from(project.width()).unwrap_or_default();
    let available = row
        .width
        .saturating_sub(project_width + u16::from(!project.is_empty()) * 2);
    let title = trim_menu_text(&single_line(title), usize::from(available));
    frame.render_widget(
        Paragraph::new(title).style(Style::new().add_modifier(Modifier::BOLD)),
        Rect {
            width: available,
            ..row
        },
    );
    if project_width != 0 {
        frame.render_widget(
            Paragraph::new(project).style(muted(surface)),
            Rect::new(row.right() - project_width, row.y, project_width, 1),
        );
    }
}

/// Use the header's existing second row. Keep counts readable before shortening names.
pub(super) fn goal_row(frame: &mut Frame, app: &App, header: Rect) -> Option<Rect> {
    let goal = app.work_goal.as_ref()?;
    if header.height < 2 || header.width < 18 || app.has_surface() {
        return None;
    }
    let area = Rect::new(header.x, header.y + 1, header.width, 1);
    let surface = &app.ui.theme.surface;
    let counts = if goal.proposed {
        format!("Proposed · {} tasks", goal.total)
    } else if goal.total == 0 {
        "On hold".to_owned()
    } else {
        format!("{}/{} done", goal.done, goal.total)
    };
    let mut line = Line::from(Span::styled(counts, accent(surface)));
    let width = usize::from(area.width);
    for (count, label) in [
        (goal.blocked, "blocked"),
        (goal.decisions, "need input"),
        (goal.deferred, "deferred"),
        (goal.needs_review, "to review"),
    ] {
        if count > 0 {
            let item = format!(" · {count} {label}");
            if line.width() + item.width() <= width {
                line.push_span(Span::styled(item, muted(surface)));
            }
        }
    }
    let space = width.saturating_sub(line.width() + 3);
    if space > 3 {
        let show_next = !goal.proposed && space >= 38 && goal.next.is_some();
        let limit = if show_next { space / 2 } else { space };
        let name = trim_menu_text(&single_line(&goal.objective), limit);
        line.push_span(format!("   {name}"));
        if let Some(next) = goal.next.as_ref().filter(|_| show_next) {
            let label = format!("   Next  {}", single_line(next));
            line.push_span(Span::styled(
                trim_menu_text(&label, width.saturating_sub(line.width())),
                muted(surface),
            ));
        }
    }
    frame.render_widget(line, area);
    Some(area)
}

pub(super) fn workspace_view(
    frame: &mut Frame,
    app: &App,
    area: Rect,
) -> Option<super::WorkspaceViewport> {
    let info = app.info.as_ref()?;
    let surface = &app.ui.theme.surface;
    let body = section(frame, area, "Workspace details", surface);
    let model = app.current_model.as_deref();
    let backend = clean(&info.sandbox.backend);
    let starting = info.sandbox.startup == rexy_protocol::SandboxStartup::Starting;
    let sandbox_status = if starting {
        "starting"
    } else if info.sandbox.unavailable.is_some() {
        "unavailable"
    } else {
        "ready"
    };
    let mut lines = vec![
        Line::styled(
            clean(&workspace_label(&info.workspace)),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Line::raw(format!("Model  {}", clean(model.unwrap_or(&info.model)))),
    ];
    if let Some(tokens) = app.context_window_tokens {
        lines.push(Line::raw(format!("Context window  {tokens} tokens")));
    }
    lines.extend(config_lines(info));
    if let Some(id) = &app.session {
        lines.push(Line::styled(
            format!("Session  {}", clean(id)),
            muted(surface),
        ));
    }
    if let Some(provider) = app.provider_label() {
        lines.push(Line::styled(
            format!("Connection  {}", clean(provider)),
            muted(surface),
        ));
    }
    if model.is_some_and(|model| model != info.model) {
        lines.push(Line::styled(
            format!("Provider default  {}", clean(&info.model)),
            muted(surface),
        ));
    }
    if let Phase::Stopped(reason) = &app.phase {
        if let Some(problem) = sign_in_problem(app.provider_label(), reason) {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                format!("Sign-in  {problem}"),
                activity_style(Tone::Error, &app.ui.theme.activity),
            ));
        }
    }
    lines.extend([
        Line::raw(""),
        Line::raw(format!("Sandbox  {backend} {sandbox_status}")),
    ]);
    if let Some(reason) = info.sandbox.unavailable.as_ref().filter(|_| !starting) {
        lines.push(Line::styled(clean(reason), muted(surface)));
    }
    if let Some(guest) = &info.sandbox.development {
        let status = if guest.starting {
            "starting"
        } else if guest.unavailable.is_some() {
            "unavailable"
        } else {
            "ready"
        };
        lines.push(Line::raw(format!("Development guest  {status}")));
        if let Some(reason) = &guest.unavailable {
            lines.push(Line::styled(clean(reason), muted(surface)));
        }
    }
    if info.sandbox.unavailable != info.commands_unavailable {
        if let Some(reason) = &info.commands_unavailable {
            lines.push(Line::raw(""));
            lines.push(Line::raw(format!("Commands  {}", clean(reason))));
        }
    }
    if body.is_empty() {
        return None;
    }
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: true });
    let max_scroll = paragraph
        .line_count(body.width)
        .saturating_sub(usize::from(body.height));
    let scroll = app
        .workspace_scroll
        .min(u16::try_from(max_scroll).unwrap_or(u16::MAX));
    frame.render_widget(paragraph.scroll((scroll, 0)), body);
    Some(super::WorkspaceViewport {
        scroll,
        page_height: body.height,
    })
}

fn config_lines(info: &ServerInfo) -> impl Iterator<Item = Line<'static>> {
    let project = match (info.project_config, info.config_sources) {
        (_, Some(sources)) if sources.project => "Project settings  loaded .rexy/config.lua",
        (Some(true), Some(_)) => "Project settings  enabled; no .rexy/config.lua loaded",
        (Some(true), None) => "Project settings  enabled; loaded files not reported",
        (Some(false), _) => {
            "Project settings  disabled (use --workspace-config or --trust-workspace)"
        }
        (None, _) => "Project settings  not reported by server",
    };
    let user = info.config_sources.map(|sources| match sources.user {
        UserConfigSource::None => "User Lua  no file loaded",
        UserConfigSource::DefaultFile => "User Lua  loaded default init.lua",
        UserConfigSource::ExplicitFile => "User Lua  loaded --config file",
    });
    let saved_provider = info
        .config_sources
        .is_some_and(|sources| sources.saved_provider)
        .then_some("Provider setup  loaded saved choice from provider.json");
    let startup_model = info
        .config_sources
        .and_then(|sources| sources.startup_model)
        .map(startup_model_source_line);
    [Some(project), user, saved_provider, startup_model]
        .into_iter()
        .flatten()
        .map(Line::raw)
}

fn startup_model_source_line(source: StartupModelSource) -> &'static str {
    match source {
        StartupModelSource::Offline => "Startup model source  offline provider",
        StartupModelSource::CommandLine => "Startup model source  --model",
        StartupModelSource::ProjectFile => "Startup model source  .rexy/config.lua",
        StartupModelSource::ExplicitFile => "Startup model source  --config file",
        StartupModelSource::DefaultFile => "Startup model source  default init.lua",
        StartupModelSource::SavedProvider => "Startup model source  saved provider choice",
        StartupModelSource::Environment => "Startup model source  REXY_OPENAI_MODEL",
    }
}

/// Explains a sign-in stop using the provider the server reported.
pub(super) fn sign_in_problem(provider: Option<&str>, reason: &str) -> Option<String> {
    if !matches!(
        reason,
        "provider_unauthorized" | "chatgpt_account_needs_attention"
    ) {
        return None;
    }
    let provider = provider.map(clean);
    let text = match provider
        .as_deref()
        .map(|label| label.split_once(" · ").map_or(label, |(name, _)| name))
    {
        Some("ChatGPT") => {
            "ChatGPT sign-in was rejected or has expired. Run `rexy login`, then press Ctrl+R."
                .to_owned()
        }
        Some("Anthropic" | "Anthropic API") => {
            "Anthropic rejected the API key (401). Check ANTHROPIC_API_KEY, then press Ctrl+R."
                .to_owned()
        }
        Some("OpenAI" | "OpenAI API") => {
            "OpenAI rejected the API key (401). Check OPENAI_API_KEY, then press Ctrl+R.".to_owned()
        }
        Some(other) => {
            format!("{other} rejected the credentials (401). Check them, then press Ctrl+R.")
        }
        None => {
            "The provider rejected the credentials (401). Check them, then press Ctrl+R.".to_owned()
        }
    };
    Some(text)
}

pub(super) fn workspace_label(path: &str) -> Cow<'_, str> {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return Cow::Owned(format!(r"\\{share}"));
    }
    if let Some(drive_path) = path.strip_prefix(r"\\?\") {
        if matches!(drive_path.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic())
        {
            return Cow::Borrowed(drive_path);
        }
    }
    Cow::Borrowed(path)
}
