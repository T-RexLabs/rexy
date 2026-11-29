const MAX_TITLE_CHARS: usize = 56;

pub(crate) fn fallback(inputs: &[Vec<u8>]) -> Option<String> {
    inputs
        .iter()
        .find_map(|input| from_prompt(&String::from_utf8_lossy(input)))
}

fn from_prompt(prompt: &str) -> Option<String> {
    let mut fence = None;
    for line in prompt.lines() {
        let trimmed = line.trim();
        if let Some(marker) = fence {
            if trimmed.starts_with(marker) {
                fence = None;
            }
            continue;
        }
        if let Some(marker) = ["```", "~~~"]
            .into_iter()
            .find(|marker| trimmed.starts_with(marker))
        {
            fence = Some(marker);
        } else if !line.starts_with("    ") && !line.starts_with('\t') && !trimmed.starts_with('>')
        {
            if let Some(title) = from_line(trimmed) {
                return Some(title);
            }
        }
    }
    None
}

fn from_line(line: &str) -> Option<String> {
    let clean: String = line.chars().filter(|ch| !ch.is_control()).collect();
    let line = clean.trim_start_matches('#').trim();
    let line = [
        "could you please ",
        "can you please ",
        "could you ",
        "can you ",
        "please ",
    ]
    .into_iter()
    .find_map(|prefix| {
        line.get(..prefix.len())
            .filter(|start| start.eq_ignore_ascii_case(prefix))
            .map(|_| &line[prefix.len()..])
    })
    .unwrap_or(line);
    let sentence_end = line.match_indices(['.', '?', '!']).find_map(|(index, _)| {
        line[index + 1..]
            .starts_with(char::is_whitespace)
            .then_some(index)
    });
    let line = line[..sentence_end.unwrap_or(line.len())]
        .trim_end_matches(['.', '?', '!'])
        .trim();
    let title = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if !title.chars().any(char::is_alphabetic)
        || matches!(
            title.to_ascii_lowercase().as_str(),
            "hi" | "hello"
                | "hey"
                | "good morning"
                | "good afternoon"
                | "thanks"
                | "thank you"
                | "continue"
                | "go ahead"
                | "ok"
                | "okay"
        )
    {
        return None;
    }
    if title.chars().count() > MAX_TITLE_CHARS {
        let (end, _) = title.char_indices().nth(MAX_TITLE_CHARS - 1)?;
        let boundary = title[..end].rfind(' ')?;
        return Some(format!("{}…", &title[..boundary]));
    }
    Some(title)
}
