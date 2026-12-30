//! Extract readable sections and public link targets without executing page code.
use super::{
    http::{self, Page},
    observation, plain, selector, WebResult, MAX_TEXT_BYTES,
};
use ego_tree::iter::Edge;
use scraper::{ElementRef, Html, Node};
use serde_json::Value;
use url::Url;

pub(super) fn extract(page: &Page, limit: usize) -> WebResult<Value> {
    let (title, body) = if page.html {
        html_text(page)?
    } else {
        (String::new(), page.body.clone())
    };
    if body.trim().is_empty() {
        return Err("web_no_content");
    }
    let heading = if title.is_empty() {
        String::new()
    } else {
        format!("# {title}\n")
    };
    let text = format!("{heading}URL: {}\n\n{}", page.url, body.trim());
    // Rendering stops once the byte budget is exhausted. Trimming trailing
    // whitespace must not make an incomplete result appear complete.
    observation(&text, limit, body.len() > MAX_TEXT_BYTES)
}

fn html_text(page: &Page) -> WebResult<(String, String)> {
    let document = Html::parse_document(&page.body);
    let title = document
        .select(&selector("title")?)
        .next()
        .map(plain)
        .unwrap_or_default();
    let body = selector("body")?;
    let root = document
        .select(&selector("main, [role=main]")?)
        .next()
        .or_else(|| document.select(&body).next())
        .ok_or("web_no_content")?;
    Ok((title.chars().take(300).collect(), render(root, &page.url)))
}

fn render(root: ElementRef<'_>, base: &Url) -> String {
    let mut text = String::new();
    let mut hidden = None;
    let mut pre = false;
    let mut images = 0;
    // Iterative traversal bounds stack use even for deeply nested markup.
    for edge in root.traverse() {
        if text.len() > MAX_TEXT_BYTES {
            break;
        }
        if let Some(id) = hidden {
            if matches!(edge, Edge::Close(node) if node.id() == id) {
                hidden = None;
            }
            continue;
        }
        match edge {
            Edge::Open(node) => match node.value() {
                Node::Text(value) if pre => text.push_str(value),
                Node::Text(value) => append_words(&mut text, value),
                Node::Element(tag) => {
                    let name = tag.name();
                    if matches!(
                        name,
                        "script" | "style" | "noscript" | "template" | "svg" | "nav" | "iframe"
                    ) || tag.attr("hidden").is_some()
                        || tag.attr("aria-hidden") == Some("true")
                    {
                        hidden = Some(node.id());
                        continue;
                    }
                    if block(name) {
                        newline(&mut text);
                    }
                    match name {
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                            text.push_str(&"#".repeat(usize::from(name.as_bytes()[1] - b'0')));
                            text.push(' ');
                        }
                        "img" if images < 4 => {
                            if let Some(image) = image_reference(tag, base) {
                                text.push_str(&image);
                                images += 1;
                            }
                        }
                        "li" => text.push_str("- "),
                        "pre" => pre = true,
                        _ => {}
                    }
                }
                _ => {}
            },
            Edge::Close(node) => {
                if let Some(tag) = node.value().as_element() {
                    if tag.name() == "pre" {
                        pre = false;
                    }
                    if tag.name() == "a" {
                        if let Some(url) = tag.attr("href").and_then(|href| link(base, href)) {
                            text.push_str(" (");
                            text.push_str(url.as_str());
                            text.push(')');
                        }
                    }
                    if block(tag.name()) {
                        newline(&mut text);
                    }
                }
            }
        }
    }
    text
}

fn block(name: &str) -> bool {
    matches!(
        name,
        "br" | "p"
            | "div"
            | "section"
            | "article"
            | "li"
            | "tr"
            | "td"
            | "th"
            | "pre"
            | "blockquote"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
    )
}

fn newline(text: &mut String) {
    if !text.ends_with('\n') {
        text.push('\n');
    }
}

fn append_words(text: &mut String, value: &str) {
    for ch in value.chars() {
        if ch.is_whitespace() {
            if !text.ends_with([' ', '\n']) {
                text.push(' ');
            }
        } else {
            text.push(ch);
        }
    }
}

fn link(base: &Url, href: &str) -> Option<Url> {
    if href.starts_with('#') || href.trim().is_empty() {
        return None;
    }
    http::public_url(base.join(href).ok()?.as_str()).ok()
}

// Surface an editorial image as a reference only. Fetching the document
// never requests a subresource or forwards a signed image query.
fn image_reference(tag: &scraper::node::Element, base: &Url) -> Option<String> {
    let alt = tag
        .attr("alt")?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let url = link(base, tag.attr("src")?)?;
    if alt.is_empty()
        || alt.len() > 200
        || url.scheme() != "https"
        || url.query().is_some()
        || url.fragment().is_some()
        || url.as_str().len() > 512
        || ![".jpg", ".jpeg", ".gif", ".png", ".webp"]
            .iter()
            .any(|ext| url.path().to_ascii_lowercase().ends_with(ext))
    {
        return None;
    }
    Some(format!("\nImage: {alt} ({url})\n"))
}
