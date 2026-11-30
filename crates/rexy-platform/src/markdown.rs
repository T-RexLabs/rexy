use pulldown_cmark::{html, Event, Options, Parser, Tag, TagEnd};

pub fn render(markdown: &str) -> String {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut safe_links = Vec::new();
    let events = Parser::new_ext(markdown, options).filter_map(|event| match event {
        Event::Html(text) | Event::InlineHtml(text) => Some(Event::Text(text)),
        // Keep the label of images and unsupported links without loading a resource.
        Event::Start(Tag::Image { .. }) | Event::End(TagEnd::Image) => None,
        Event::Start(Tag::Link { ref dest_url, .. }) => {
            let safe = web_link(dest_url);
            safe_links.push(safe);
            safe.then_some(event)
        }
        Event::End(TagEnd::Link) => safe_links.pop().unwrap_or(false).then_some(event),
        _ => Some(event),
    });
    let mut rendered = String::new();
    html::push_html(&mut rendered, events);
    rendered
}

fn web_link(url: &str) -> bool {
    let address = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    address.is_some_and(|address| {
        !address.is_empty()
            && !address.starts_with(['/', '\\'])
            && !address.contains(|c: char| c.is_control() || c.is_whitespace())
    })
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn formats_findings_and_displays_fixture_reference_labels() {
        let output = render("### Findings\n\n**Gateway** timed out.\n\n- [Recent logs](mock://loki/gateway)\n- [Dashboard](https://example.com/metrics)\n\n```text\n<test>\n```");
        assert!(output.contains("<h3>Findings</h3>"));
        assert!(output.contains("<strong>Gateway</strong>"));
        assert!(output.contains("<li>Recent logs</li>"));
        assert!(output.contains(r#"<a href="https://example.com/metrics">Dashboard</a>"#));
        assert!(output.contains("&lt;test&gt;"));
    }

    #[test]
    fn blocks_active_html_schemes_and_remote_images() {
        let output = render("<img src=x onerror=alert(1)>\n\n[Unsafe](javascript:alert%281%29)\n\n![Diagram](https://example.com/image.png)");
        assert!(output.contains("&lt;img"));
        assert!(output.contains("Unsafe"));
        assert!(output.contains("Diagram"));
        assert!(!output.contains("<img"));
        assert!(!output.contains("href="));
        assert!(!output.contains("example.com"));
    }
}
