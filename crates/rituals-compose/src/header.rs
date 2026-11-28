//! The lines a project asks every file ritual writes for it to open with.
//!
//! A project can need each of its source files to start the same way: with
//! a license notice, most often, which some licenses ask for in every file
//! and some projects check for. Ritual writes two files in a project, the
//! command line's generated `src/main.rs`, which is never edited by hand, and
//! a task crate's `src/lib.rs`, which `create` scaffolds. So the project
//! names the lines once, in its workspace manifest, as one string, and ritual
//! writes them at the top of both:
//!
//! ```toml
//! [workspace.metadata.ritual]
//! header = """
//! SPDX-License-Identifier: MIT
//!
//! Copyright the demo authors.
//! """
//! ```
//!
//! The header's lines are the string's lines, each kept as text without a
//! comment marker: the writer of each kind of file puts its own marker in
//! front, so the same header can open a file of any language. A Rust file
//! gets `// ` and the text, or `//` alone for a blank line, one that is empty
//! or only whitespace.
//!
//! A task crate `create` makes outside any project has no workspace to read
//! the lines from, so it gets none.

use std::path::Path;

use rituals::Failure;

/// The code points rustc's `text_direction_codepoint_in_comment` lint, denied
/// by default, refuses in a comment: U+202A to U+202E and U+2066 to U+2069.
/// A header line holding one would write a file that does not compile.
const BIDIRECTIONAL_CONTROLS: [char; 9] = [
    '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}', '\u{2068}',
    '\u{2069}',
];

/// The characters other than a line feed that Unicode treats as a mandatory
/// line break: U+000B (vertical tab), U+000C (form feed), U+000D (carriage
/// return), U+0085 (next line), U+2028 (line separator) and U+2029
/// (paragraph separator). An editor may show each as the end of a line while
/// rustc reads the rest of the line as comment, so a header line holding one
/// would show text outside its comment that the file does not have there.
const LINE_BREAKS: [char; 6] = [
    '\u{000B}', '\u{000C}', '\u{000D}', '\u{0085}', '\u{2028}', '\u{2029}',
];

/// The lines a file ritual writes in a project opens with, each as text
/// without a comment marker.
///
/// [`Header::new`] is the only way to make one with lines in it, from the
/// string the workspace manifest names, and [`Header::none`] the only way to
/// make one without. A header made by `new` starts and ends with a line of
/// text, and holds no line a Rust comment can't carry as written: none with a
/// line break other than the line feed that ends it, and none with a
/// bidirectional control character.
/// A blank line inside it, one that is empty or only whitespace, stays, and
/// a Rust file gets it as `//` alone.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use rituals_compose::header::Header;
///
/// let manifest = Path::new("Cargo.toml");
/// let header = Header::new("SPDX-License-Identifier: MIT\n\nCopyright.\n", manifest)?;
/// let mut file = String::new();
/// header.push_rust_comments_onto(&mut file);
/// assert_eq!(file, "// SPDX-License-Identifier: MIT\n//\n// Copyright.\n\n");
///
/// assert!(Header::new("SPDX-License-Identifier: MIT\n\n", manifest).is_err());
/// # Ok::<(), rituals::Failure>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header(Vec<String>);

impl Header {
    /// A header with no lines: what a project that names none gets, and
    /// what a file written outside any project gets.
    #[must_use]
    pub const fn none() -> Self {
        Self(Vec::new())
    }

    /// Makes a header of the lines of `text`, the string the workspace
    /// manifest at `manifest` names as `[workspace.metadata.ritual] header`.
    ///
    /// The lines are [`str::lines`] of `text`, so the line break after the
    /// last line is optional, and `\r\n` breaks a line exactly as `\n` does.
    ///
    /// # Errors
    ///
    /// Returns a [`Failure`] naming `manifest` and quoting what is refused:
    /// the first line that holds a line break Unicode names other than a
    /// line feed, such as a carriage return outside a `\r\n`, or a
    /// bidirectional control character, then a blank first or last line,
    /// and `text` when it has no lines at all.
    ///
    /// # Panics
    ///
    /// Never, for any `text`: the assertion checks that a header it accepts
    /// has lines, which the refusals above it guarantee.
    pub fn new(text: &str, manifest: &Path) -> Result<Self, Failure> {
        // The TOML spec lets a parser normalize a multi-line string's line
        // breaks however suits its platform, and Cargo's keeps a manifest's
        // `\r\n` as it is. `lines` splits `\r\n` and `\n` alike, so neither
        // choice can change the bytes ritual writes, and a carriage return
        // that isn't part of a `\r\n` is refused below with every other line
        // break.
        let lines: Vec<&str> = text.lines().collect();
        for line in &lines {
            ensure_a_comment_carries_the_line_as_written(line, manifest)?;
        }
        ensure_text_at_both_ends(text, &lines, manifest)?;

        let header = Self(lines.into_iter().map(String::from).collect());
        assert!(
            !header.0.is_empty(),
            "a header with no lines was refused above, so this one has some"
        );
        if let Some(first) = header.0.first() {
            assert!(!is_blank(first), "a blank first line was refused above");
        }
        if let Some(last) = header.0.last() {
            assert!(!is_blank(last), "a blank last line was refused above");
        }
        Ok(header)
    }

    /// The header's lines, in the order a file opens with them, each
    /// without a marker and as the manifest wrote it: a blank line keeps any
    /// whitespace it holds, for the writer of each kind of file to drop.
    #[must_use]
    pub fn lines(&self) -> &[String] {
        &self.0
    }

    /// Appends the header to `output`, a Rust file being written from its
    /// start: each line as a line comment, `// ` and the line, or `//` alone
    /// for a blank one, then a blank line, or nothing at all when the header
    /// has no lines.
    ///
    /// # Panics
    ///
    /// Never, for a header [`Header::new`] or [`Header::none`] made: the
    /// assertions check again, where the lines are written, what `new` held
    /// them to.
    pub fn push_rust_comments_onto(&self, output: &mut String) {
        if let Some(first) = self.0.first() {
            assert!(!is_blank(first), "Header::new refuses a blank first line");
        }
        if let Some(last) = self.0.last() {
            assert!(!is_blank(last), "Header::new refuses a blank last line");
        }
        for line in &self.0 {
            assert!(
                !line.contains('\n'),
                "Header::new keeps only lines `str::lines` split at each line feed"
            );
            assert!(
                !line.contains(LINE_BREAKS),
                "Header::new refuses a line holding any other line break"
            );
            if is_blank(line) {
                output.push_str("//\n");
            } else {
                output.push_str("// ");
                output.push_str(line);
                output.push('\n');
            }
        }
        if !self.0.is_empty() {
            output.push('\n');
        }
    }
}

/// Reads the header from `workspace_metadata`, the workspace manifest's
/// `[workspace.metadata]` as `cargo metadata` reports it, for the manifest
/// at `manifest`: its `ritual.header`, or [`Header::none`] when it names
/// none.
///
/// # Errors
///
/// Returns a [`Failure`] naming `manifest` when `header` is not one string,
/// and the one [`Header::new`] gives when the string is not a header ritual
/// can write.
pub(crate) fn read(
    workspace_metadata: &serde_json::Value,
    manifest: &Path,
) -> Result<Header, Failure> {
    let named = workspace_metadata
        .get("ritual")
        .and_then(|ritual| ritual.get("header"));
    let Some(named) = named else {
        return Ok(Header::none());
    };
    let Some(text) = named.as_str() else {
        return Err(refusal(
            manifest,
            "is not one string; it reads `header = \"\"\"`, then the lines every file opens \
             with, then `\"\"\"`",
        ));
    };
    Header::new(text, manifest)
}

/// Refuses `line` when a Rust line comment can't carry it as written: when
/// it holds one of [`LINE_BREAKS`], which rustc reads as part of the comment
/// but an editor may show as the end of a line, so the rest of it would read
/// as a line with no marker; or when it holds a bidirectional control
/// character, which rustc refuses in a comment.
fn ensure_a_comment_carries_the_line_as_written(
    line: &str,
    manifest: &Path,
) -> Result<(), Failure> {
    assert!(
        !line.contains('\n'),
        "the line is one of `str::lines`, which splits at every line feed"
    );
    if let Some(line_break) = line
        .chars()
        .find(|character| LINE_BREAKS.contains(character))
    {
        return Err(refusal(
            manifest,
            &format!(
                "holds the line {line:?}, with the line break U+{:04X} in it; an editor may \
                 show it as the end of a line while rustc reads the rest as comment, so a line \
                 of the header ends only at a line feed",
                u32::from(line_break)
            ),
        ));
    }
    if let Some(control) = line
        .chars()
        .find(|character| BIDIRECTIONAL_CONTROLS.contains(character))
    {
        return Err(refusal(
            manifest,
            &format!(
                "holds the line {line:?}, with the bidirectional control character U+{:04X} in \
                 it; rustc refuses one in a comment, so the file would not compile",
                u32::from(control)
            ),
        ));
    }
    Ok(())
}

/// Refuses `lines`, the lines of `text`, unless they start and end with a
/// line of text. Ritual writes the blank line after the header itself, so a
/// blank line at either end would only ever be a slip, and a header with no
/// lines is said by leaving `header` out.
fn ensure_text_at_both_ends(text: &str, lines: &[&str], manifest: &Path) -> Result<(), Failure> {
    assert_eq!(
        lines.is_empty(),
        text.is_empty(),
        "`str::lines` gives no line only for the empty string, so the refusal of no lines \
         quotes `\"\"`"
    );
    match lines {
        [] => Err(refusal(
            manifest,
            &format!(
                "is {text:?}, with no lines in it; leave `header` out for files that open with \
                 no header"
            ),
        )),
        [first, ..] if is_blank(first) => Err(refusal(
            manifest,
            &format!(
                "has a blank first line, {first:?}; a header starts and ends with a line of \
                 text, and ritual writes the blank line after it"
            ),
        )),
        [.., last] if is_blank(last) => Err(refusal(
            manifest,
            &format!(
                "has a blank last line, {last:?}; a header starts and ends with a line of \
                 text, and ritual writes the blank line after it"
            ),
        )),
        [_, ..] => Ok(()),
    }
}

/// Whether `line` is blank: empty, or nothing but whitespace.
fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// The refusal of the header the manifest at `manifest` names, for the
/// reason `says`, which reads on from the header's name and the manifest's.
fn refusal(manifest: &Path, says: &str) -> Failure {
    Failure::new(format!(
        "[workspace.metadata.ritual] header in {} {says}",
        manifest.display()
    ))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{BIDIRECTIONAL_CONTROLS, Header, LINE_BREAKS, read};

    const MANIFEST: &str = "/workspace/Cargo.toml";

    /// What every refusal opens with.
    const REFUSED: &str = "[workspace.metadata.ritual] header in /workspace/Cargo.toml";

    /// The Rust comments `text` makes, or the refusal as text.
    fn as_rust(text: &str) -> Result<String, String> {
        let header =
            Header::new(text, Path::new(MANIFEST)).map_err(|failure| failure.to_string())?;
        let mut file = String::new();
        header.push_rust_comments_onto(&mut file);
        Ok(file)
    }

    #[test]
    fn each_line_is_a_rust_line_comment_in_its_order_then_a_blank_line() {
        // Text gets `// ` in front and keeps every byte, a blank line inside
        // the header is `//` alone, the break after the last line is
        // optional, and text that already looks like a marker, or like code,
        // is only text behind one.
        assert_eq!(
            as_rust("one\n\ntwo\n"),
            Ok(String::from("// one\n//\n// two\n\n"))
        );
        assert_eq!(as_rust("one"), Ok(String::from("// one\n\n")));
        assert_eq!(
            as_rust("one\n  \t\ntwo  \n"),
            Ok(String::from("// one\n//\n// two  \n\n"))
        );
        assert_eq!(
            as_rust("C:\\path \\o/\n"),
            Ok(String::from("// C:\\path \\o/\n\n"))
        );
        assert_eq!(
            as_rust("// already marked\nfn main() {}\n#![allow(unsafe_code)]\n"),
            Ok(String::from(
                "// // already marked\n// fn main() {}\n// #![allow(unsafe_code)]\n\n"
            ))
        );
    }

    #[test]
    fn a_manifest_saved_with_crlf_gives_the_same_header_byte_for_byte() {
        // `cargo metadata` reported these two strings for one header in a
        // manifest saved with `\n` and then with `\r\n` line endings: Cargo's
        // TOML parser keeps the `\r\n`. Both make the same header.
        let with_lf = "SPDX-License-Identifier: MIT\n\nCopyright the demo authors.\n";
        let with_crlf = "SPDX-License-Identifier: MIT\r\n\r\nCopyright the demo authors.\r\n";
        let expected = "// SPDX-License-Identifier: MIT\n//\n// Copyright the demo authors.\n\n";
        assert_eq!(as_rust(with_lf), Ok(String::from(expected)));
        assert_eq!(as_rust(with_crlf), Ok(String::from(expected)));
    }

    #[test]
    fn no_header_writes_nothing() {
        let mut file = String::from("fn main() {}\n");
        Header::none().push_rust_comments_onto(&mut file);
        assert_eq!(file, "fn main() {}\n");
        assert!(Header::none().lines().is_empty());
    }

    #[test]
    fn a_header_with_no_lines_is_refused() {
        assert_eq!(
            as_rust(""),
            Err(format!(
                "{REFUSED} is \"\", with no lines in it; leave `header` out for files that open \
                 with no header"
            ))
        );
    }

    #[test]
    fn a_blank_first_or_last_line_is_refused_quoting_it() {
        // A line of nothing but whitespace is as blank as an empty one, and a
        // lone line break is one blank line.
        for (text, first) in [("\nfine", ""), ("  \nfine", "  "), ("\n", ""), ("\r\n", "")] {
            assert_eq!(
                as_rust(text),
                Err(format!(
                    "{REFUSED} has a blank first line, {first:?}; a header starts and ends with \
                     a line of text, and ritual writes the blank line after it"
                )),
                "for {text:?}"
            );
        }
        for (text, last) in [("fine\n\n", ""), ("fine\n \t", " \t"), ("fine\r\n\r\n", "")] {
            assert_eq!(
                as_rust(text),
                Err(format!(
                    "{REFUSED} has a blank last line, {last:?}; a header starts and ends with a \
                     line of text, and ritual writes the blank line after it"
                )),
                "for {text:?}"
            );
        }
    }

    /// The refusal of `escaped`, a quoted line, for the line break at
    /// `code_point` in it.
    fn line_break_refusal(escaped: &str, code_point: u32) -> String {
        format!(
            "{REFUSED} holds the line {escaped}, with the line break U+{code_point:04X} in it; an \
             editor may show it as the end of a line while rustc reads the rest as comment, so a \
             line of the header ends only at a line feed"
        )
    }

    #[test]
    fn a_line_break_other_than_a_line_feed_is_refused_quoting_the_line_escaped() {
        // Each of the six characters other than a line feed that Unicode
        // treats as a mandatory line break is refused, and the quote escapes
        // it, so the refusal itself can't break the line it is printed on.
        // The escapes are spelt out rather than taken from `{:?}`, so the test
        // shows what a person reads.
        for (line_break, escaped) in [
            ('\u{000B}', "\"a \\u{b} b\""),
            ('\u{000C}', "\"a \\u{c} b\""),
            ('\u{000D}', "\"a \\r b\""),
            ('\u{0085}', "\"a \\u{85} b\""),
            ('\u{2028}', "\"a \\u{2028} b\""),
            ('\u{2029}', "\"a \\u{2029} b\""),
        ] {
            assert!(
                LINE_BREAKS.contains(&line_break),
                "for U+{:04X}",
                u32::from(line_break)
            );
            assert_eq!(
                as_rust(&format!("fine\na {line_break} b\n")),
                Err(line_break_refusal(escaped, u32::from(line_break))),
                "for U+{:04X}",
                u32::from(line_break)
            );
        }
        assert_eq!(LINE_BREAKS.len(), 6, "the set is exactly the six above");
    }

    #[test]
    fn a_carriage_return_outside_a_crlf_stays_in_its_line_and_is_refused() {
        // `lines` splits only at `\n` and `\r\n`, so a carriage return anywhere
        // else stays in its line, even at the very end of the string and even
        // in a line that is otherwise blank, where it is refused before the
        // line could count as blank.
        for (text, line) in [
            ("a\rb", "a\rb"),
            ("fine\na\rb\nfine", "a\rb"),
            ("fine\nends\r", "ends\r"),
            ("fine\n\r\r\nfine", "\r"),
            ("\r", "\r"),
        ] {
            assert_eq!(
                as_rust(text),
                Err(line_break_refusal(&format!("{line:?}"), 0x0D)),
                "for {text:?}"
            );
        }
    }

    #[test]
    fn a_bidirectional_control_character_is_refused_quoting_the_line_escaped() {
        // Each of the nine code points rustc refuses in a comment is refused,
        // and the quote escapes it, so the refusal can't reorder the
        // terminal it is printed to. The code points either side of each
        // range, which rustc accepts in a comment, are accepted, except
        // U+2029 just below the first, which is a line break and refused as
        // one.
        assert!(
            BIDIRECTIONAL_CONTROLS
                .into_iter()
                .eq(('\u{202A}'..='\u{202E}').chain('\u{2066}'..='\u{2069}')),
            "the refused code points are U+202A to U+202E and U+2066 to U+2069"
        );
        for control in BIDIRECTIONAL_CONTROLS {
            let line = format!("a {control} b");
            let escaped = format!("\"a \\u{{{:x}}} b\"", u32::from(control));
            assert_eq!(
                as_rust(&format!("fine\n{line}\n")),
                Err(format!(
                    "{REFUSED} holds the line {escaped}, with the bidirectional control \
                     character U+{:04X} in it; rustc refuses one in a comment, so the file would \
                     not compile",
                    u32::from(control)
                )),
                "for {line:?}"
            );
        }
        for neighbour in ['\u{202F}', '\u{2065}', '\u{206A}'] {
            let text = format!("a {neighbour} b");
            assert_eq!(as_rust(&text), Ok(format!("// {text}\n\n")), "for {text:?}");
        }
    }

    #[test]
    fn the_header_is_read_from_workspace_metadata_and_is_none_when_absent() {
        let manifest = Path::new(MANIFEST);
        for absent in [
            serde_json::Value::Null,
            serde_json::json!({}),
            serde_json::json!({ "ritual": {} }),
            serde_json::json!({ "other-tool": { "header": "not ours" } }),
        ] {
            let read_back = read(&absent, manifest).map_err(|failure| failure.to_string());
            assert_eq!(read_back, Ok(Header::none()), "for {absent}");
        }
        // What `cargo metadata` reported for the readme's header, written
        // with `"""`.
        let named = serde_json::json!({
            "ritual": { "header": "SPDX-License-Identifier: MIT\n\nCopyright the demo authors.\n" }
        });
        let header = read(&named, manifest).map_err(|failure| failure.to_string());
        assert_eq!(
            header.as_ref().map(Header::lines),
            Ok([
                String::from("SPDX-License-Identifier: MIT"),
                String::new(),
                String::from("Copyright the demo authors."),
            ]
            .as_slice())
        );
    }

    #[test]
    fn a_header_that_is_not_one_string_is_refused_with_the_shape_it_takes() {
        // The list form included: a header is one string, so the notice reads
        // in the manifest the way it reads in the file.
        for header in [
            serde_json::json!(["SPDX-License-Identifier: MIT", ""]),
            serde_json::json!([]),
            serde_json::json!(7),
            serde_json::json!(true),
            serde_json::json!({ "text": "SPDX-License-Identifier: MIT" }),
        ] {
            let metadata = serde_json::json!({ "ritual": { "header": header } });
            let refused =
                read(&metadata, Path::new(MANIFEST)).map_err(|failure| failure.to_string());
            assert_eq!(
                refused,
                Err(format!(
                    "{REFUSED} is not one string; it reads `header = \"\"\"`, then the lines \
                     every file opens with, then `\"\"\"`"
                )),
                "for {header}"
            );
        }
    }
}
