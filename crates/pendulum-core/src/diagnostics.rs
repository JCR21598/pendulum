//! What a build's logs say went wrong, as a list the UI can show and link to the source.
//!
//! Reads the engine's `.log` (run with `-file-line-error`, and with lines long enough not to wrap,
//! see [`crate::build`]), BibTeX's and Biber's `.blg`, and what latexmk printed. Logs are written for
//! people, so this only takes what it is sure about: a location it can't tell is left out, and
//! messages it doesn't know are still in the full log.
//!
//! A hostile project decides what is in its logs, and this runs outside the sandbox. So it takes time in
//! proportion to their length whatever they say, and opens nothing they name except through a [`Scope`].

use crate::files::{MAX_TEXT_BYTES, read_text};
use crate::scope::Scope;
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

/// The most of one build that is reported. The rest is in the log. Errors have room of their own, since
/// they come last.
const MAX_ERRORS: usize = 100;
const MAX_WARNINGS: usize = 400;
/// The most missing files that are named. LaTeX stops at the first.
const MAX_MISSING: usize = 20;
/// Where a longer line, or message, is cut off, in bytes. TeX's own lines are shorter.
const MAX_LINE: usize = 12_000;
const MAX_MESSAGE: usize = 2_000;
/// How deep files can be in each other for a warning to be placed. TeX itself allows far fewer.
const MAX_OPEN_FILES: usize = 1_000;

/// Endings of the files TeX says it opens, longest first where one starts another.
const TEX_FILES: &[&str] = &[
    ".tex", ".ltx", ".sty", ".cls", ".clo", ".def", ".cfg", ".fd", ".aux", ".toc", ".lof", ".lot", ".out", ".bbl",
    ".nav", ".snm", ".bbx", ".cbx", ".lbx", ".ldf", ".tikz", ".pgf", ".mkii", ".code",
];

/// Warnings that only sum up others, or that latexmk deals with by running LaTeX again.
const SUMMARIES: &[&str] = &["There were undefined", "There were multiply-defined", "Label(s) may have changed"];

/// Extract errors and warnings. `log` is the engine's, `blg` the bibliography program's, and `output`
/// what latexmk printed, which stands in for either one that is empty. `project` is the project
/// folder, as the build saw it, and `sources` is for looking something up in it.
pub fn parse(log: &str, blg: &str, output: &str, project: &Path, sources: Option<&Scope>) -> Vec<Diagnostic> {
    let mut found = Found { list: Vec::new(), project, sources };
    found.tex(if log.is_empty() { output } else { log });
    found.bibliography(if blg.is_empty() { output } else { blg });
    found.list
}

struct Found<'a> {
    list: Vec<Diagnostic>,
    project: &'a Path,
    /// Taken by the first lookup. A build stops at its first error, so there is never another.
    sources: Option<&'a Scope>,
}

impl Found<'_> {
    fn push(&mut self, severity: Severity, message: &str, file: Option<String>, line: Option<u32>) {
        let most = if severity == Severity::Error { MAX_ERRORS } else { MAX_WARNINGS };
        if self.list.iter().filter(|item| item.severity == severity).count() == most {
            return;
        }
        let line = line.filter(|_| file.is_some());
        let item = Diagnostic { severity, message: cut(message.trim(), MAX_MESSAGE).to_string(), file, line };
        if !self.list.contains(&item) {
            self.list.push(item);
        }
    }

    fn tex(&mut self, text: &str) {
        let lines: Vec<&str> = text.lines().map(|line| cut(line, MAX_LINE).trim_end()).collect();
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
        let mut before = "";
        for line in text.lines().map(|line| cut(line, MAX_LINE).trim()) {
            let before = std::mem::replace(&mut before, line);
            // BibTeX: `<message>---line <N> of file <file.bib>`, sometimes in a line of its own.
            if let Some((message, place)) = line.split_once("---line ") {
                let message = if message.is_empty() { before } else { message };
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
        // Not `is_absolute`: on Windows that needs a drive too.
        let inner = if path.has_root() {
            path.strip_prefix(self.project).ok()?.to_str()?.replace('\\', "/")
        } else {
            name.strip_prefix("./").unwrap_or(&name).to_string()
        };
        (!inner.is_empty() && !inner.split('/').any(|part| part == "..")).then_some(inner)
    }

    /// The line that loads the package `message` says is missing. LaTeX looks at what follows
    /// `\usepackage{...}` before it loads the package, so it reports the line after it.
    fn package_line(&mut self, message: &str, file: &str, reported: u32) -> u32 {
        let mut find = || {
            let name = message.split_once("File `")?.1.split_once(".sty'")?.0;
            let source = read_text(self.sources.take()?, file, MAX_TEXT_BYTES).ok()?;
            let lines: Vec<&str> = source.lines().take(reported as usize).collect();
            let loads = |l: &&str| (l.contains("\\usepackage") || l.contains("\\RequirePackage")) && l.contains(name);
            lines.iter().rposition(loads).map(|i| i as u32 + 1)
        };
        find().unwrap_or(reported)
    }
}

/// The files that errors say TeX looked for and didn't find, by the names it looks them up by: `foo.sty`.
/// They can be the author's own, or not exist at all.
pub fn missing_files(diagnostics: &[Diagnostic]) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for error in diagnostics.iter().filter(|d| d.severity == Severity::Error) {
        let Some(file) = missing_file(&error.message) else { continue };
        // One that the project itself asks for is a chapter of the author's.
        if file.ends_with(".tex") && error.file.is_some() {
            continue;
        }
        if !file.is_empty() && file.len() <= 100 && !file.contains(['/', '\\', ' ']) && !files.contains(&file) {
            files.push(file);
        }
    }
    files.truncate(MAX_MISSING);
    files
}

fn missing_file(message: &str) -> Option<String> {
    let between = |start: &str, end: &str| Some(message.split_once(start)?.1.split_once(end)?.0.to_string());
    // LaTeX Error: File `siunitx.sty' not found.
    between("File `", "' not found")
        // I can't find file `simplekv.tex'.
        .or_else(|| {
            let name = between("I can't find file `", "'")?;
            Some(if name.contains('.') { name } else { name + ".tex" })
        })
        // Package biblatex Error: Style 'apa' not found.
        .or_else(|| between("Package biblatex Error: Style '", "' not found").map(|style| style + ".bbx"))
        // Font T1/ptm/m/n/10=ptmr8t at 10.0pt not loadable: Metric (TFM) file not found.
        .or_else(|| {
            let font = message.contains("not loadable: Metric (TFM) file").then_some(message)?;
            Some(format!("{}.tfm", font.split_once('=')?.1.split(' ').next()?))
        })
        // BibTeX: I couldn't open style file plainurl.bst
        .or_else(|| Some(message.strip_prefix("I couldn't open style file ")?.to_string()))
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
            return (TEX_FILES.iter().any(known) && !message.is_empty())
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
        if name.is_none() || message.len() > MAX_MESSAGE {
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
struct OpenFiles<'a> {
    /// For each parenthesis that is open, the innermost file there.
    open: Vec<Option<&'a str>>,
    /// Those beyond the most that are followed.
    deeper: usize,
}

impl<'a> OpenFiles<'a> {
    fn current(&self) -> Option<&'a str> {
        self.open.last().copied().flatten()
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
                if self.deeper > 0 {
                    self.deeper -= 1;
                } else {
                    self.open.pop();
                }
                continue;
            }
            let file = file_name(rest);
            if self.open.len() < MAX_OPEN_FILES {
                self.open.push(file.or(self.current()));
            } else {
                self.deeper += 1;
            }
            rest = &rest[file.map_or(0, str::len)..];
        }
    }
}

/// The file name `text` starts with. Names can have spaces in them, so only its ending tells where
/// one stops.
fn file_name(text: &str) -> Option<&str> {
    // The names of files with parentheses in them can't be told from what is around them.
    let text = &text[..text.find(['(', ')']).unwrap_or(text.len())];
    let end = TEX_FILES
        .iter()
        .flat_map(|ending| text.match_indices(ending).map(move |(at, _)| at + ending.len()))
        .filter(|&end| text[end..].chars().next().is_none_or(|c| matches!(c, '"' | ' ')))
        .min()?;
    Some(&text[..end])
}

/// The start of `text`, at most `most` bytes of it.
fn cut(text: &str, most: usize) -> &str {
    &text[..text.floor_char_boundary(most)]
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
        parse(log, "", "", Path::new("/work/my paper"), None)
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
            parse("", bibtex, "", Path::new("/p"), None),
            [at(Severity::Error, "I was expecting a `,' or a `}'", "bib/refs.bib", 3)]
        );
        let biber = "[0] Config.pm:307> INFO - This is Biber 2.21\n\
                     [81] Biber.pm:131> WARN - I didn't find a database entry for 'nope' (section 0)\n\
                     [99] Utils.pm:411> ERROR - Cannot find 'refs.bib'!\n";
        assert_eq!(
            parse("", biber, "", Path::new("/p"), None),
            [
                nowhere(Severity::Warning, "I didn't find a database entry for 'nope' (section 0)"),
                nowhere(Severity::Error, "Cannot find 'refs.bib'!"),
            ]
        );
    }

    #[test]
    fn missing_files_are_named_as_tex_looks_for_them() {
        let missing = |log: &str, blg: &str| missing_files(&parse(log, blg, "", Path::new("/p"), None));
        assert_eq!(
            missing("! LaTeX Error: File `siunitx.sty' not found.\n\n./a.tex:4: Emergency stop.\n", ""),
            ["siunitx.sty"]
        );
        assert_eq!(missing("./a.tex:9: Package biblatex Error: Style 'apa' not found.\n", ""), ["apa.bbx"]);
        let font = "./a.tex:9: Font T1/zz/m/n/10=zzr8t at 10.0pt not loadable: Metric (TFM) file not found.\n";
        assert_eq!(missing(font, ""), ["zzr8t.tfm"]);
        let bibtex = "I couldn't open style file nope.bst\n---line 2 of file a.aux\n";
        assert_eq!(missing("", bibtex), ["nope.bst"]);
        let generic = "/tex/generic/chemfig/chemfig.tex:89: I can't find file `simplekv.tex'.\n";
        assert_eq!(missing(generic, ""), ["simplekv.tex"]);
        for other in [
            "./a.tex:9: LaTeX Error: File `chapter.tex' not found.\n",
            "./a.tex:9: I can't find file `chapter'.\n",
            "./a.tex:9: Undefined control sequence.\n",
            "./a.tex:9: LaTeX Error: File `figures/plot.pdf' not found.\n",
            "LaTeX Warning: File `units.sty' not found on input line 3.\n",
        ] {
            assert_eq!(missing(other, ""), [""; 0], "{other}");
        }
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
    fn a_flood_of_messages_is_cut_off_but_the_error_at_the_end_is_not() {
        let warning = |n| format!("LaTeX Warning: Reference `{n}' undefined on input line 4.\n");
        let log: String = (1..2000).map(warning).chain(["./a.tex:3: Bad.\n".to_string()]).collect();
        let found = tex(&log);
        assert_eq!(found.len(), MAX_WARNINGS + 1);
        assert_eq!(found.last().unwrap(), &at(Severity::Error, "Bad.", "a.tex", 3));
        let log: String = (1..2000).map(|n| format!("./a.tex:{n}: Bad.\n")).collect();
        assert_eq!(tex(&log).len(), MAX_ERRORS);
    }

    #[test]
    fn a_log_made_to_be_slow_to_read_is_read_in_time() {
        const SIZE: usize = 1024 * 1024;
        let started = std::time::Instant::now();
        let [parentheses, names, lines, warnings] = [
            "(".repeat(SIZE),
            "(.tex".repeat(SIZE / 5),
            "(\n".repeat(SIZE / 2),
            format!("{}{}", "((((((((a.tex\n".repeat(1000), "LaTeX Warning: x.\n".repeat(SIZE / 18)),
        ];
        for log in [parentheses, names, lines, warnings] {
            assert!(tex(&log).len() < 2);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
    }

    #[test]
    fn a_missing_package_is_looked_up_only_inside_the_project() {
        let (project, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let source = "\\documentclass{a}\n\\usepackage{nope}\n\nmore\n";
        std::fs::write(project.path().join("main.tex"), source).unwrap();
        std::fs::write(outside.path().join("other.tex"), source).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path().join("other.tex"), project.path().join("link.tex")).unwrap();
        let sources = Scope::new(project.path()).unwrap();
        let line = |file: &str| {
            let log = format!("! LaTeX Error: File `nope.sty' not found.\n\n./{file}:4: Emergency stop.\n");
            parse(&log, "", "", project.path(), Some(&sources))[0].line
        };
        assert_eq!(line("main.tex"), Some(2));
        assert_eq!(line("link.tex"), Some(4), "the file outside was read");
    }
}
