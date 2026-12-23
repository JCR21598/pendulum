//! What a build's logs say went wrong, as a list the UI can show and link to the source.
//!
//! Reads the engine's `.log` (run with `-file-line-error`, and with lines long enough not to wrap,
//! see [`crate::build`]), BibTeX's and Biber's `.blg`, and what latexmk printed. Logs are written for
//! people, so this only takes what it is sure about: a location it can't tell is left out, and
//! messages it doesn't know are still in the full log.

use crate::toolchain::Severity;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;
use ts_rs::TS;

/// One error or warning of a build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    /// The source file it is about, project-relative. `null` when that isn't known, or it isn't in the
    /// project.
    pub file: Option<String>,
    /// 1-based line in `file`.
    pub line: Option<u32>,
}

/// The most of one build that is reported. The rest is in the log.
const MAX_DIAGNOSTICS: usize = 500;

/// Endings of the files TeX says it opens, longest first where one starts another.
const TEX_FILES: &[&str] = &[
    ".tex", ".ltx", ".sty", ".cls", ".clo", ".def", ".cfg", ".fd", ".aux", ".toc", ".lof", ".lot", ".out", ".bbl",
    ".nav", ".snm", ".bbx", ".cbx", ".lbx", ".ldf", ".tikz", ".pgf", ".mkii", ".code",
];

/// Warnings that only sum up others, or that latexmk deals with by running LaTeX again.
const SUMMARIES: &[&str] = &["There were undefined", "There were multiply-defined", "Label(s) may have changed"];

/// Extract errors and warnings. `log` is the engine's, `blg` the bibliography program's, and `output`
/// what latexmk printed, which stands in for either one that is empty. `project` is the project
/// folder, as the build saw it.
pub fn parse(log: &str, blg: &str, output: &str, project: &Path) -> Vec<Diagnostic> {
    let mut found = Found { list: Vec::new(), project };
    found.tex(if log.is_empty() { output } else { log });
    found.bibliography(if blg.is_empty() { output } else { blg });
    found.list
}

struct Found<'a> {
    list: Vec<Diagnostic>,
    project: &'a Path,
}

impl Found<'_> {
    fn push(&mut self, severity: Severity, message: &str, file: Option<String>, line: Option<u32>) {
        let line = line.filter(|_| file.is_some());
        let item = Diagnostic { severity, message: message.trim().to_string(), file, line };
        if self.list.len() < MAX_DIAGNOSTICS && !self.list.contains(&item) {
            self.list.push(item);
        }
    }

    fn tex(&mut self, text: &str) {
        let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
        let mut files = OpenFiles::default();
        // `! LaTeX Error: ...`, whose place comes with the `Emergency stop.` after it.
        let mut unplaced: Option<String> = None;
        for (i, line) in lines.iter().enumerate() {
            if let Some(message) = line.strip_prefix("! ") {
                unplaced = Some(message.to_string());
                continue;
            }
            if let Some((name, number, message)) = placed_error(line) {
                if message.starts_with("==> Fatal error occurred") {
                    continue;
                }
                let file = self.project_file(name);
                if message != "Emergency stop." {
                    unplaced = None;
                    self.push(Severity::Error, message, file, Some(number));
                } else if let Some(message) = unplaced.take() {
                    let number = file.as_deref().map_or(number, |f| self.package_line(&message, f, number));
                    self.push(Severity::Error, &message, file, Some(number));
                }
                continue;
            }
            if let Some(message) = warning(&lines[i..]) {
                if !SUMMARIES.iter().any(|s| message.contains(s)) {
                    let file = files.current().and_then(|f| self.project_file(f));
                    self.push(Severity::Warning, &message, file, input_line(&message));
                }
                continue;
            }
            files.read(line);
        }
        if let Some(message) = unplaced {
            self.push(Severity::Error, &message, None, None);
        }
    }

    fn bibliography(&mut self, text: &str) {
        for line in text.lines().map(str::trim) {
            // BibTeX: `<message>---line <N> of file <file.bib>`
            if let Some((message, place)) = line.split_once("---line ") {
                if let Some((number, file)) = place.split_once(" of file ")
                    && let Ok(number) = number.trim().parse()
                {
                    let file = self.project_file(file.trim());
                    self.push(Severity::Error, message, file, Some(number));
                }
            // Biber: `[12] Utils.pm:411> ERROR - <message>`
            } else if let Some((_, message)) = line.split_once("> ERROR - ") {
                self.push(Severity::Error, message, None, None);
            } else if let Some((_, message)) = line.split_once("> WARN - ") {
                self.push(Severity::Warning, message, None, None);
            }
        }
    }

    /// `name`, as TeX prints it, as a path in the project. `None` when it isn't in there.
    fn project_file(&self, name: &str) -> Option<String> {
        let name = name.trim_matches('"').replace('\\', "/");
        let path = Path::new(&name);
        let inner = if path.is_absolute() {
            path.strip_prefix(self.project).ok()?.to_str()?.replace('\\', "/")
        } else {
            name.strip_prefix("./").unwrap_or(&name).to_string()
        };
        (!inner.is_empty() && !inner.split('/').any(|part| part == "..")).then_some(inner)
    }

    /// The line that loads the package `message` says is missing. LaTeX looks at what follows
    /// `\usepackage{...}` before it loads the package, so it reports the line after it.
    fn package_line(&self, message: &str, file: &str, reported: u32) -> u32 {
        let find = || {
            let name = message.split_once("File `")?.1.split_once(".sty'")?.0;
            let source = std::fs::read_to_string(self.project.join(file)).ok()?;
            let lines: Vec<&str> = source.lines().take(reported as usize).collect();
            let loads = |l: &&str| (l.contains("\\usepackage") || l.contains("\\RequirePackage")) && l.contains(name);
            lines.iter().rposition(loads).map(|i| i as u32 + 1)
        };
        find().unwrap_or(reported)
    }
}

/// Whether the logs blame a file the engine wrote itself in an earlier run, in the folder `output`:
/// one a build that was cut short left half written, say. Building from scratch gets rid of it.
pub fn blames_output(log: &str, output: &Path) -> bool {
    let folder = output.to_string_lossy().replace('\\', "/");
    log.lines().any(|line| {
        let line = line.replace('\\', "/");
        let Some(rest) = line.trim_start_matches('"').strip_prefix(&*folder) else { return false };
        rest.strip_prefix('/').is_some_and(|file| placed_error(file).is_some())
    })
}

/// `path/to/file.tex:12: Message`, as `-file-line-error` prints errors.
fn placed_error(line: &str) -> Option<(&str, u32, &str)> {
    let mut from = 0;
    // The path itself can have colons in it, as `C:/` does.
    while let Some(at) = line[from..].find(':').map(|i| from + i) {
        let (path, rest) = (&line[..at], &line[at + 1..]);
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with(": ") {
            let known = |ending: &&str| path.trim_end_matches('"').ends_with(*ending);
            let message = rest[digits + 2..].trim();
            // Else something other than a place, such as a time.
            return (TEX_FILES.iter().any(|e| known(&e)) && !message.is_empty())
                .then(|| Some((path, rest[..digits].parse().ok()?, message)))
                .flatten();
        }
        from = at + 1;
    }
    None
}

/// The warning that starts on the first of `lines`, with the lines it goes on for:
///
/// ```text
/// LaTeX Warning: Reference `x' on page 1 undefined on input line 4.
/// Package hyperref Warning: Token not allowed in a PDF string (Unicode):
/// (hyperref)                removing `math shift' on input line 6.
/// ```
fn warning(lines: &[&str]) -> Option<String> {
    let (from, first) = lines[0].split_once(" Warning: ")?;
    let name = match from.split_once(' ') {
        None if from == "LaTeX" => None,
        Some(("Package" | "Class", name)) if !name.contains(' ') => Some(name),
        _ => return None,
    };
    let mut message = first.trim().to_string();
    for next in &lines[1..] {
        let more = match name {
            Some(name) => next.strip_prefix('(').and_then(|n| n.strip_prefix(name)).and_then(|n| n.strip_prefix(')')),
            // LaTeX's own only go on where the engine wrapped them.
            None => (!message.ends_with('.') && !next.is_empty()).then_some(*next),
        };
        let Some(more) = more else { break };
        message.push(' ');
        message.push_str(more.trim());
        if name.is_none() {
            break;
        }
    }
    Some(match name {
        Some(name) => format!("{name}: {message}"),
        None => message,
    })
}

fn input_line(message: &str) -> Option<u32> {
    let rest = message.split_once("on input line ")?.1;
    rest[..rest.bytes().take_while(u8::is_ascii_digit).count()].parse().ok()
}

/// The files TeX is reading: it prints `(` and the name when it opens one, and `)` when it is done.
/// Parentheses in other text usually come in pairs too, and so cancel out.
#[derive(Default)]
struct OpenFiles<'a>(Vec<Option<&'a str>>);

impl<'a> OpenFiles<'a> {
    fn current(&self) -> Option<&'a str> {
        self.0.iter().rev().find_map(|file| *file)
    }

    fn read(&mut self, line: &'a str) {
        // The text of an overfull or underfull box, cut off anywhere.
        if line.trim_start().starts_with("[]") {
            return;
        }
        let mut rest = line;
        while let Some(at) = rest.find(['(', ')']) {
            let opens = rest.as_bytes()[at] == b'(';
            rest = &rest[at + 1..];
            if !opens {
                self.0.pop();
                continue;
            }
            let file = file_name(rest);
            self.0.push(file);
            rest = &rest[file.map_or(0, str::len)..];
        }
    }
}

/// The file name `text` starts with. Names can have spaces in them, so only its ending tells where
/// one stops.
fn file_name(text: &str) -> Option<&str> {
    let end = TEX_FILES
        .iter()
        .flat_map(|ending| text.match_indices(ending).map(move |(at, _)| at + ending.len()))
        .filter(|&end| text[end..].chars().next().is_none_or(|c| matches!(c, ')' | '(' | '"' | ' ')))
        .min()?;
    let name = &text[..end];
    (!name.contains(['(', ')'])).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(severity: Severity, message: &str, file: &str, line: u32) -> Diagnostic {
        Diagnostic { severity, message: message.into(), file: Some(file.into()), line: Some(line) }
    }

    fn nowhere(severity: Severity, message: &str) -> Diagnostic {
        Diagnostic { severity, message: message.into(), file: None, line: None }
    }

    fn tex(log: &str) -> Vec<Diagnostic> {
        parse(log, "", "", Path::new("/work/my paper"))
    }

    #[test]
    fn errors_name_files_with_spaces_accents_and_absolute_paths() {
        let log = "./chapters/capítulo 1.tex:12: Undefined control sequence.\n\
                   /work/my paper/a.tex:3: Missing $ inserted.\n\
                   /tex/texmf/tex/latex/x.sty:9: Broken package.\n\
                   12:30:15: not a place\n";
        assert_eq!(
            tex(log),
            [
                at(Severity::Error, "Undefined control sequence.", "chapters/capítulo 1.tex", 12),
                at(Severity::Error, "Missing $ inserted.", "a.tex", 3),
                nowhere(Severity::Error, "Broken package."),
            ]
        );
    }

    #[test]
    fn a_warning_belongs_to_the_file_being_read() {
        let log = "(./main.tex (/tex/article.cls (a remark))\n\
                   (./chapters/one two.tex\n\
                   LaTeX Warning: Reference `x' on page 1 undefined on input line 4.\n\
                   Overfull \\hbox (3.0pt too wide) in paragraph at lines 5--6\n\
                   []\\OT1/cmr/m/n/10 cut off (here\n\
                   [1])\n\
                   Package hyperref Warning: Token not allowed in a PDF string (Unicode):\n\
                   (hyperref)                removing `math shift' on input line 6.\n\
                   LaTeX Warning: There were undefined references.\n)";
        assert_eq!(
            tex(log),
            [
                at(Severity::Warning, "Reference `x' on page 1 undefined on input line 4.", "chapters/one two.tex", 4),
                at(
                    Severity::Warning,
                    "hyperref: Token not allowed in a PDF string (Unicode): removing `math shift' on input line 6.",
                    "main.tex",
                    6
                ),
            ]
        );
    }

    #[test]
    fn an_error_without_a_place_is_still_reported() {
        let log = "! TeX capacity exceeded, sorry [input stack size=10000].\nmore\n";
        assert_eq!(tex(log), [nowhere(Severity::Error, "TeX capacity exceeded, sorry [input stack size=10000].")]);
    }

    #[test]
    fn bibliography_problems_come_from_bibtex_and_biber() {
        let bibtex = "I was expecting a `,' or a `}'---line 3 of file bib/refs.bib\n : bad\n";
        assert_eq!(
            parse("", bibtex, "", Path::new("/p")),
            [at(Severity::Error, "I was expecting a `,' or a `}'", "bib/refs.bib", 3)]
        );
        let biber = "[0] Config.pm:307> INFO - This is Biber 2.21\n\
                     [81] Biber.pm:131> WARN - I didn't find a database entry for 'nope' (section 0)\n\
                     [99] Utils.pm:411> ERROR - Cannot find 'refs.bib'!\n";
        assert_eq!(
            parse("", biber, "", Path::new("/p")),
            [
                nowhere(Severity::Warning, "I didn't find a database entry for 'nope' (section 0)"),
                nowhere(Severity::Error, "Cannot find 'refs.bib'!"),
            ]
        );
    }

    #[test]
    fn only_errors_in_the_engines_own_files_blame_the_output() {
        let output = Path::new("/data/builds/a b/out");
        assert!(blames_output("x\n/data/builds/a b/out/main.aux:3: File ended while scanning.\n", output));
        for log in ["./main.tex:3: Undefined.", "(/data/builds/a b/out/main.aux)", "/data/builds/a b/outer.aux:1: No."]
        {
            assert!(!blames_output(log, output), "{log}");
        }
    }

    #[test]
    fn a_flood_of_messages_is_cut_off() {
        let log: String = (1..2000).map(|n| format!("./a.tex:{n}: Bad.\n")).collect();
        assert_eq!(tex(&log).len(), MAX_DIAGNOSTICS);
    }
}
