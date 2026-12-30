//! Comments on lines of a diff, to be sent to the session as a prompt.

use super::parse::{Diff, LineKind};

/// The place a comment is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    pub path: String,
    /// `None` for a comment on the whole file.
    pub line: Option<AnchorLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorLine {
    pub number: u32,
    /// The line is gone, and `number` is where it was.
    pub removed: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub anchor: Anchor,
    pub text: String,
}

impl Anchor {
    /// The place shown at `index` in the diff, if it can have a comment.
    pub fn at(diff: &Diff, index: usize) -> Option<Self> {
        let file = diff.files.iter().rev().find(|f| f.start <= index)?;
        let line = diff.lines.get(index)?;
        let anchor_line = match line.kind {
            LineKind::File(_) => None,
            LineKind::Hunk | LineKind::Note => return None,
            LineKind::Removed => Some((line.old_number?, true)),
            LineKind::Added | LineKind::Context => Some((line.new_number?, false)),
        };
        Some(Self {
            path: file.path.clone(),
            line: anchor_line.map(|(number, removed)| AnchorLine {
                number,
                removed,
                text: line.text.clone(),
            }),
        })
    }

    /// Follow the line if edits above it moved it. A line that is not in the
    /// diff any more keeps its last known place.
    pub fn follow(&mut self, diff: &Diff) {
        let Some(old) = &self.line else { return };
        let Some(i) = diff.files.iter().position(|f| f.path == self.path) else { return };
        let end = diff.files.get(i + 1).map_or(diff.lines.len(), |f| f.start);
        let nearest = (diff.files[i].start..end)
            .filter_map(|index| Self::at(diff, index)?.line)
            .filter(|line| line.removed == old.removed && line.text == old.text)
            .min_by_key(|line| line.number.abs_diff(old.number));
        if nearest.is_some() {
            self.line = nearest;
        }
    }
}

/// The prompt that asks the session to work on the comments.
pub fn to_prompt(comments: &[Comment]) -> String {
    let mut prompt = String::from("Please address these review comments on your changes:");
    for Comment { anchor, text } in comments {
        prompt.push_str("\n\n");
        match &anchor.line {
            None => prompt.push_str(&anchor.path),
            Some(line) => {
                let removed = if line.removed { " (removed line)" } else { "" };
                prompt.push_str(&format!("{}:{}{removed}", anchor.path, line.number));
                if !line.text.trim().is_empty() {
                    prompt.push_str(&format!("\n> {}", line.text.trim()));
                }
            }
        }
        prompt.push('\n');
        prompt.push_str(text);
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::parse::parse;

    const DIFF: &str = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -5,2 +5,2 @@\n same\n-old\n+  new\n";

    #[test]
    fn places_and_prompt() {
        let diff = parse(DIFF);
        assert_eq!(Anchor::at(&diff, 1), None);
        let comments: Vec<_> = [0, 3, 4]
            .iter()
            .map(|&i| Comment { anchor: Anchor::at(&diff, i).unwrap(), text: format!("note {i}") })
            .collect();
        assert_eq!(
            to_prompt(&comments),
            "Please address these review comments on your changes:\n\n\
             x\nnote 0\n\n\
             x:6 (removed line)\n> old\nnote 3\n\n\
             x:6\n> new\nnote 4"
        );
    }

    #[test]
    fn follows_a_line_that_moved() {
        let mut anchor = Anchor::at(&parse(DIFF), 4).unwrap();
        anchor.follow(&parse(&DIFF.replace("+5,2", "+9,2")));
        assert_eq!(anchor.line.as_ref().unwrap().number, 10);
        let before = anchor.clone();
        anchor.follow(&parse(&DIFF.replace("new", "other")));
        anchor.follow(&Diff::default());
        assert_eq!(anchor, before);
    }
}
