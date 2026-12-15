/// Matches case-sensitive paths relative to the selected workspace directory.
pub(crate) struct PathPattern(Vec<String>);

impl PathPattern {
    pub(crate) fn parse(text: &str) -> Result<Self, &'static str> {
        let parts: Vec<_> = text.split('/').collect();
        if text.len() > super::MAX_PATH_BYTES
            || parts.len() > super::MAX_DEPTH
            || parts.iter().any(|part| {
                part.is_empty()
                    || matches!(*part, "." | "..")
                    || (*part != "**" && part.contains("**"))
                    || part.chars().any(|ch| {
                        ch.is_control() || matches!(ch, '\\' | ':' | '~' | '[' | ']' | '{' | '}')
                    })
            })
        {
            return Err("invalid_workspace_path_pattern");
        }
        Ok(Self(parts.into_iter().map(str::to_owned).collect()))
    }

    pub(crate) fn matches(&self, root: &str, path: &str) -> bool {
        let Some(path) = relative(root, path) else {
            return false;
        };
        let parts: Vec<_> = path.split('/').collect();
        let mut matched = vec![false; parts.len() + 1];
        matched[0] = true;
        for pattern in &self.0 {
            if pattern == "**" {
                for index in 1..matched.len() {
                    matched[index] |= matched[index - 1];
                }
            } else {
                for index in (1..matched.len()).rev() {
                    matched[index] =
                        matched[index - 1] && component_matches(pattern, parts[index - 1]);
                }
                matched[0] = false;
            }
        }
        matched[parts.len()]
    }

    pub(crate) fn may_descend(&self, root: &str, directory: &str) -> bool {
        let Some(directory) = relative(root, directory) else {
            return false;
        };
        let mut patterns = self.0.iter();
        for component in directory.split('/') {
            let Some(pattern) = patterns.next() else {
                return false;
            };
            if pattern == "**" {
                return true;
            }
            if !component_matches(pattern, component) {
                return false;
            }
        }
        patterns.next().is_some()
    }
}

fn relative<'a>(root: &str, path: &'a str) -> Option<&'a str> {
    if root == "." {
        Some(path)
    } else {
        path.strip_prefix(root)?.strip_prefix('/')
    }
}

fn component_matches(pattern: &str, name: &str) -> bool {
    if !pattern.contains(['*', '?']) {
        return pattern == name;
    }
    let name: Vec<_> = name.chars().collect();
    let mut matched = vec![false; name.len() + 1];
    matched[0] = true;
    for symbol in pattern.chars() {
        if symbol == '*' {
            for index in 1..matched.len() {
                matched[index] |= matched[index - 1];
            }
        } else {
            for index in (1..matched.len()).rev() {
                matched[index] = matched[index - 1] && (symbol == '?' || name[index - 1] == symbol);
            }
            matched[0] = false;
        }
    }
    matched[name.len()]
}
