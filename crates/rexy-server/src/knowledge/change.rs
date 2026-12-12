use super::{decode, validate_selector, validate_target, Operation, Save, INVALID};
use crate::workspace;
use serde::Deserialize;
use serde_json::Value;
use std::ops::Range;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    name: String,
    path: String,
    selector: String,
    revision: String,
    operation: EditOperation,
    content: Option<String>,
}

impl Edit {
    pub(super) fn validate(&self) -> Result<(), &'static str> {
        validate_target(&self.name, &self.path, Some(&self.revision))?;
        validate_selector(&self.selector)?;
        let valid = match self.operation {
            EditOperation::Remove => self.content.is_none(),
            _ => self.content.as_deref().is_some_and(workspace::valid_text),
        };
        valid.then_some(()).ok_or(INVALID)
    }
}

pub(super) struct Write {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) revision: Option<String>,
    pub(super) content: WriteContent,
}

impl Write {
    pub(super) fn decode(operation: Operation, arguments: &Value) -> Result<Self, &'static str> {
        if operation == Operation::Edit {
            let args: Edit = decode(arguments)?;
            args.validate()?;
            Ok(Self {
                name: args.name,
                path: args.path,
                revision: Some(args.revision),
                content: WriteContent::Selected {
                    selector: args.selector,
                    operation: args.operation,
                    content: args.content,
                },
            })
        } else {
            let args: Save = decode(arguments)?;
            Ok(Self {
                name: args.name,
                path: args.path,
                revision: args.revision,
                content: WriteContent::Whole(args.content),
            })
        }
    }
}

pub(super) enum WriteContent {
    Whole(String),
    Selected {
        selector: String,
        operation: EditOperation,
        content: Option<String>,
    },
}

impl WriteContent {
    pub(super) fn file_limit(&self) -> usize {
        match self {
            Self::Whole(_) => workspace::MAX_EDIT_BYTES,
            Self::Selected { .. } => workspace::MAX_REPLACEMENT_FILE_BYTES,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum EditOperation {
    Replace,
    InsertBefore,
    InsertAfter,
    Remove,
}

impl EditOperation {
    pub(super) fn splice(
        self,
        source: &str,
        range: Range<usize>,
        content: &str,
    ) -> Result<String, &'static str> {
        let range = match self {
            Self::Replace | Self::Remove => range,
            Self::InsertBefore => range.start..range.start,
            Self::InsertAfter => range.end..range.end,
        };
        let size = source.len() - range.len() + content.len();
        if size > workspace::MAX_REPLACEMENT_FILE_BYTES {
            return Err("knowledge_edit_too_large");
        }
        let mut result = String::with_capacity(size);
        result.push_str(&source[..range.start]);
        result.push_str(content);
        result.push_str(&source[range.end..]);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::EditOperation;

    #[test]
    fn insert_before_preserves_selected_and_surrounding_bytes() -> Result<(), &'static str> {
        let source = "é\r\né";
        let result = EditOperation::InsertBefore.splice(source, 4..6, "Ω\r\n")?;
        assert_eq!(result, "é\r\nΩ\r\né");
        Ok(())
    }

    #[test]
    fn insert_after_preserves_selected_and_surrounding_bytes() -> Result<(), &'static str> {
        let source = "é\r\né";
        let result = EditOperation::InsertAfter.splice(source, 0..4, "Ω\r\n")?;
        assert_eq!(result, "é\r\nΩ\r\né");
        Ok(())
    }

    #[test]
    fn remove_does_not_consume_adjacent_separator() -> Result<(), &'static str> {
        let source = "é\r\né";
        let result = EditOperation::Remove.splice(source, 4..6, "")?;
        assert_eq!(result, "é\r\n");
        Ok(())
    }
}
