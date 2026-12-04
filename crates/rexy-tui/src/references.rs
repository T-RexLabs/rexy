use rexy_protocol::Reference;

#[derive(PartialEq)]
pub(crate) struct Target {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) prefix: String,
}

/// Choices for the text before the cursor: workspace files after `@`, or
/// arguments a `ui.lua` command offers.
pub(crate) struct Picker {
    pub(crate) title: &'static str,
    pub(crate) target: Target,
    pub(crate) entries: Vec<Suggestion>,
    pub(crate) position: usize,
}

pub(crate) struct Suggestion {
    pub(crate) label: String,
    pub(crate) detail: String,
    /// Text that replaces the target.
    pub(crate) insertion: String,
}

impl Suggestion {
    pub(crate) fn reference(reference: &Reference) -> Self {
        Self {
            label: format!(
                "{}{}",
                reference.path,
                if reference.directory { "/" } else { "" }
            ),
            detail: String::new(),
            insertion: Target::insertion(reference),
        }
    }
}

impl Target {
    pub(crate) fn at(text: &str, cursor: usize) -> Option<Self> {
        let before = text.get(..cursor)?;
        let quoted = before
            .rmatch_indices("@\"")
            .find(|(start, _)| at_word_start(before, *start))
            .filter(|(start, _)| !before[start + 2..].contains('"'));
        let (start, prefix) = if let Some((start, _)) = quoted {
            (start, &before[start + 2..])
        } else {
            let start = before.rfind(char::is_whitespace).map_or(0, |index| {
                index + before[index..].chars().next().map_or(0, char::len_utf8)
            });
            let prefix = before[start..].strip_prefix('@')?;
            (start, prefix)
        };
        if text[cursor..]
            .chars()
            .next()
            .is_some_and(|ch| !ch.is_whitespace())
        {
            return None;
        }
        Some(Self {
            start,
            end: cursor,
            prefix: prefix.into(),
        })
    }

    pub(crate) fn insertion(reference: &Reference) -> String {
        let quoted = reference.path.contains(char::is_whitespace);
        let quote = if quoted { "\"" } else { "" };
        let suffix = if reference.directory {
            "/"
        } else if quoted {
            "\" "
        } else {
            " "
        };
        format!("@{quote}{}{suffix}", reference.path)
    }
}

fn at_word_start(text: &str, index: usize) -> bool {
    text[..index]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_quoted_relative_paths_without_consuming_other_text() -> Result<(), std::io::Error>
    {
        let text = "read @\"two words/pa next";
        let end = "read @\"two words/pa".len();
        let target =
            Target::at(text, end).ok_or_else(|| std::io::Error::other("reference unavailable"))?;
        assert_eq!(target.start, "read ".len());
        assert_eq!(target.prefix, "two words/pa");
        assert_eq!(
            Target::insertion(&Reference {
                path: "two words/page".into(),
                directory: false
            }),
            "@\"two words/page\" "
        );
        assert!(Target::at("owner@example.com", 17).is_none());
        Ok(())
    }
}
