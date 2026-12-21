//! Turn public HTML search results into the same citation records as saved sessions.
use super::{
    http::{self, Page},
    observation, plain, selector, WebResult,
};
use scraper::Html;
use serde_json::Value;
use std::fmt::Write;
use url::Url;

pub(super) fn results(page: &Page, count: u8) -> WebResult<Value> {
    if !page.html {
        return Err("web_invalid_response");
    }
    let html = Html::parse_document(&page.body);
    if html.select(&selector("#challenge-form")?).next().is_some() {
        return Err("web_challenge");
    }
    let result = selector(".result:not(.result--ad)")?;
    let anchor = selector("a.result__a")?;
    let snippet = selector(".result__snippet")?;
    let mut urls = Vec::new();
    let mut text = String::new();
    let mut clipped = false;
    for row in html.select(&result) {
        let Some(link) = row.select(&anchor).next() else {
            continue;
        };
        let Some(url) = link
            .attr("href")
            .and_then(|href| destination(&page.url, href))
        else {
            continue;
        };
        let mut title = plain(link);
        if title.is_empty() || urls.contains(&url) {
            continue;
        }
        if title.len() > 512 {
            let end = title
                .char_indices()
                .map(|(i, _)| i)
                .take_while(|i| *i <= 512)
                .last()
                .unwrap_or(0);
            title.truncate(end);
            clipped = true;
        }
        let highlights = row.select(&snippet).next().map(plain).unwrap_or_default();
        writeln!(
            text,
            "Title: {title}\nURL: {url}\nHighlights: {highlights}\n"
        )
        .map_err(|_| "web_invalid_response")?;
        urls.push(url);
        if urls.len() == usize::from(count) {
            break;
        }
    }
    if urls.is_empty() {
        return Err(
            if html
                .select(&selector(".no-results, .result--no-result")?)
                .next()
                .is_some()
            {
                "web_no_results"
            } else {
                "web_invalid_response"
            },
        );
    }
    observation(&text, usize::MAX, clipped)
}

fn destination(base: &Url, href: &str) -> Option<Url> {
    let url = base.join(href).ok()?;
    if matches!(url.domain(), Some("duckduckgo.com" | "html.duckduckgo.com")) && url.path() == "/l/"
    {
        let (_, target) = url.query_pairs().find(|(key, _)| key == "uddg")?;
        return http::public_url(&target).ok();
    }
    http::public_url(url.as_str()).ok()
}
