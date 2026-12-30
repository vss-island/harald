//! Parses the output of `git diff`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    /// The earlier path of a renamed file.
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub added: usize,
    pub removed: usize,
    /// Index of the file's heading in `Diff::lines`.
    pub start: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// Heading of the file at this index in `Diff::files`.
    File(usize),
    /// Start of a run of nearby changes.
    Hunk,
    Context,
    Added,
    Removed,
    /// Remarks, such as a binary file or a missing final line break.
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_number: Option<u32>,
    pub new_number: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    pub files: Vec<FileDiff>,
    pub lines: Vec<DiffLine>,
    /// The diff was too large and the rest is missing.
    pub truncated: bool,
}

impl Diff {
    pub fn added(&self) -> usize {
        self.files.iter().map(|f| f.added).sum()
    }

    pub fn removed(&self) -> usize {
        self.files.iter().map(|f| f.removed).sum()
    }

    fn push(&mut self, kind: LineKind, old: Option<u32>, new: Option<u32>, text: &str) {
        self.lines.push(DiffLine { kind, old_number: old, new_number: new, text: clean(text) });
    }
}

/// Expand tabs, and drop control characters that could upset the terminal.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Line numbers and line counts still to come in the current hunk.
#[derive(Default)]
struct Hunk {
    old_line: u32,
    new_line: u32,
    old_left: u32,
    new_left: u32,
}

/// Parse `-12,3` or `+12` from a hunk heading.
fn range(text: &str) -> Option<(u32, u32)> {
    let text = text.get(1..)?;
    match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

fn parse_hunk(line: &str) -> Option<Hunk> {
    let mut parts = line.strip_prefix("@@ ")?.split(' ');
    let (old_line, old_left) = range(parts.next()?)?;
    let (new_line, new_left) = range(parts.next()?)?;
    Some(Hunk { old_line, new_line, old_left, new_left })
}

/// Undo git's quoting of unusual file names.
fn unquote(path: &str) -> String {
    let Some(inner) = path.strip_prefix('"').and_then(|p| p.strip_suffix('"')) else {
        // git ends an unquoted name that has spaces with a tab.
        return path.trim_end_matches('\t').to_string();
    };
    let mut bytes = Vec::new();
    let mut rest = inner.bytes().peekable();
    while let Some(b) = rest.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        match rest.next() {
            Some(d @ b'0'..=b'7') => {
                let mut value = (d - b'0') as u32;
                for _ in 0..2 {
                    if let Some(d) = rest.next_if(|d| (b'0'..=b'7').contains(d)) {
                        value = value * 8 + (d - b'0') as u32;
                    }
                }
                bytes.push(value as u8);
            }
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            Some(other) => bytes.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A path from a `---` or `+++` line, without git's `a/` or `b/`.
fn side_path(text: &str) -> Option<String> {
    let path = unquote(text);
    if path == "/dev/null" {
        return None;
    }
    Some(path.get(2..).unwrap_or_default().to_string())
}

/// The path from `diff --git a/x b/x`. Only used for files without other
/// path lines, where both sides have the same name.
fn heading_path(rest: &str) -> String {
    if rest.starts_with('"') {
        // The two quoted names are the same length.
        return side_path(&rest[..rest.len() / 2]).unwrap_or_default();
    }
    rest.get(2..rest.len() / 2).unwrap_or(rest).to_string()
}

pub fn parse(text: &str) -> Diff {
    let mut diff = Diff::default();
    let mut hunk = Hunk::default();
    for line in text.split_terminator('\n') {
        // The counts tell content from headings: a removed line can start
        // with `---`, for example.
        if hunk.old_left > 0 || hunk.new_left > 0 {
            let (marker, content) = match line.chars().next() {
                Some(c) => (c, &line[c.len_utf8()..]),
                None => (' ', ""),
            };
            let (old, new) = (Some(hunk.old_line), Some(hunk.new_line));
            let (kind, old, new) = match marker {
                '+' => (LineKind::Added, None, new),
                '-' => (LineKind::Removed, old, None),
                ' ' => (LineKind::Context, old, new),
                _ => {
                    diff.push(LineKind::Note, None, None, line);
                    continue;
                }
            };
            if old.is_some() {
                hunk.old_line += 1;
                hunk.old_left = hunk.old_left.saturating_sub(1);
            }
            if new.is_some() {
                hunk.new_line += 1;
                hunk.new_left = hunk.new_left.saturating_sub(1);
            }
            if let Some(file) = diff.files.last_mut() {
                file.added += (kind == LineKind::Added) as usize;
                file.removed += (kind == LineKind::Removed) as usize;
            }
            diff.push(kind, old, new, content);
            continue;
        }

        if let Some(rest) = line.strip_prefix("diff --git ") {
            let start = diff.lines.len();
            diff.push(LineKind::File(diff.files.len()), None, None, "");
            diff.files.push(FileDiff {
                path: heading_path(rest),
                old_path: None,
                status: FileStatus::Modified,
                added: 0,
                removed: 0,
                start,
            });
            continue;
        }
        if let Some(next) = parse_hunk(line) {
            hunk = next;
            diff.push(LineKind::Hunk, None, None, line);
            continue;
        }
        if line.starts_with("Binary files ") {
            diff.push(LineKind::Note, None, None, "Binary file");
            continue;
        }
        if line.starts_with('\\') {
            diff.push(LineKind::Note, None, None, line);
            continue;
        }
        let Some(file) = diff.files.last_mut() else { continue };
        if line.starts_with("new file mode ") {
            file.status = FileStatus::Added;
        } else if line.starts_with("deleted file mode ") {
            file.status = FileStatus::Deleted;
        } else if let Some(path) = line.strip_prefix("rename from ") {
            file.status = FileStatus::Renamed;
            file.old_path = Some(unquote(path));
        } else if let Some(path) = line.strip_prefix("rename to ") {
            file.path = unquote(path);
        } else if let Some(path) = line.strip_prefix("--- ").and_then(side_path) {
            // Replaced by the `+++` path, unless the file was deleted.
            file.path = path;
        } else if let Some(path) = line.strip_prefix("+++ ").and_then(side_path) {
            file.path = path;
        } else if let Some(mode) = line.strip_prefix("new mode ") {
            let note = format!("Mode changed to {mode}");
            diff.push(LineKind::Note, None, None, &note);
        }
    }
    diff
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_counts() {
        let d = parse(
            "diff --git a/x.rs b/x.rs\nindex 1..2 100644\n--- a/x.rs\n+++ b/x.rs\n\
             @@ -10,3 +10,4 @@ fn main() {\n a\n-b\n+B\n+C\n d\n",
        );
        assert_eq!((d.added(), d.removed()), (2, 1));
        let got: Vec<_> = d.lines[2..]
            .iter()
            .map(|l| (l.kind, l.old_number, l.new_number, l.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (LineKind::Context, Some(10), Some(10), "a"),
                (LineKind::Removed, Some(11), None, "b"),
                (LineKind::Added, None, Some(11), "B"),
                (LineKind::Added, None, Some(12), "C"),
                (LineKind::Context, Some(12), Some(13), "d"),
            ]
        );
    }

    #[test]
    fn content_that_looks_like_headings() {
        let d = parse(
            "diff --git a/q.sql b/q.sql\n--- a/q.sql\n+++ b/q.sql\n@@ -1,2 +1,2 @@\n\
             --- old comment\n-diff --git a/z b/z\n+++ plus\n+@@ -1 +1 @@\n",
        );
        assert_eq!(d.files.len(), 1);
        assert_eq!(d.files[0].path, "q.sql");
        assert_eq!((d.added(), d.removed()), (2, 2));
        assert_eq!(d.lines[2].text, "-- old comment");
    }

    #[test]
    fn added_deleted_renamed_and_binary_files() {
        let d = parse(
            "diff --git a/new b/new\nnew file mode 100644\n--- /dev/null\n+++ b/new\n@@ -0,0 +1 @@\n+x\n\
             \\ No newline at end of file\n\
             diff --git a/gone b/gone\ndeleted file mode 100644\n--- a/gone\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n\
             diff --git a/old b/moved\nsimilarity index 100%\nrename from old\nrename to moved\n\
             diff --git a/my img.png b/my img.png\nnew file mode 100644\nBinary files /dev/null and b/my img.png differ\n\
             diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n",
        );
        let got: Vec<_> = d.files.iter().map(|f| (f.path.as_str(), f.status)).collect();
        assert_eq!(
            got,
            [
                ("new", FileStatus::Added),
                ("gone", FileStatus::Deleted),
                ("moved", FileStatus::Renamed),
                ("my img.png", FileStatus::Added),
                ("run.sh", FileStatus::Modified),
            ]
        );
        assert_eq!(d.files[2].old_path.as_deref(), Some("old"));
        for f in &d.files {
            assert!(matches!(d.lines[f.start].kind, LineKind::File(_)));
        }
        assert_eq!(d.lines.last().unwrap().text, "Mode changed to 100755");
    }

    #[test]
    fn unusual_names_and_control_characters() {
        let d = parse(
            "diff --git \"a/q\\\"\\303\\251\" \"b/q\\\"\\303\\251\"\n--- \"a/q\\\"\\303\\251\"\n+++ \"b/q\\\"\\303\\251\"\n\
             @@ -1 +1 @@\n-\tx\x1b[31m\n+with space\r\n\
             diff --git a/a b b/a b\n--- a/a b\t\n+++ b/a b\t\n@@ -1 +1 @@\n-1\n+2\n",
        );
        assert_eq!(d.files[0].path, "q\"é");
        assert_eq!(d.files[1].path, "a b");
        assert_eq!(d.lines[2].text, "    x[31m");
        assert_eq!(d.lines[3].text, "with space");
        assert_eq!(heading_path("\"a/\\303\" \"b/\\303\""), "\u{fffd}");
    }

    #[test]
    fn empty_and_cut_off_input() {
        assert_eq!(parse(""), Diff::default());
        let d = parse("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,5 +1,5 @@\n a\n-b");
        assert_eq!(d.removed(), 1);
    }
}
