//! Lightweight diagnostic parser for TeX (`-file-line-error`) and BibTeX logs.
//!
//! Used by the test-project verification harness and fast fake-compiler tests to assert that
//! compilation errors and warnings point to the expected file, line, severity, and message.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub file: String,
    pub line: Option<u32>,
    pub message: String,
}

/// Extract errors and warnings from TeX `.log` text, BibTeX `.blg` text, and combined stdout.
///
/// When `project_root` is provided, LaTeX's `\usepackage` lookahead (which reports `Emergency stop`
/// on the line *after* `\usepackage{missing}`) is resolved back to the `\usepackage` line.
pub fn parse_diagnostics(
    log_text: &str,
    blg_text: &str,
    stdout_text: &str,
    main_file: &str,
    project_root: Option<&Path>,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let tex_source = if !log_text.is_empty() { log_text } else { stdout_text };
    parse_tex_log(tex_source, main_file, project_root, &mut out);

    let bib_source = if !blg_text.is_empty() { blg_text } else { stdout_text };
    parse_bibtex_log(bib_source, &mut out);

    out
}

fn parse_tex_log(text: &str, main_file: &str, project_root: Option<&Path>, out: &mut Vec<Diagnostic>) {
    let lines: Vec<&str> = text.lines().collect();
    let mut pending_bang_error: Option<String> = None;

    for (idx, raw) in lines.iter().enumerate() {
        let line = raw.trim_end();

        // 1. `! LaTeX Error: ...` (for errors like missing .sty where TeX prints `!` before `file:line: Emergency stop.`)
        if let Some(msg) = line.strip_prefix("! ") {
            pending_bang_error = Some(msg.trim().to_string());
            continue;
        }

        // 2. `-file-line-error` format: `./path/to/file.tex:12: Message`
        if let Some((file, line_no, msg)) = parse_file_line_error(line) {
            if msg.starts_with("==> Fatal error occurred") {
                continue;
            }
            if msg == "Emergency stop." {
                if let Some(bang_msg) = pending_bang_error.take() {
                    let resolved_line = resolve_missing_package_line(&bang_msg, &file, line_no, project_root);
                    push_unique(
                        out,
                        Diagnostic { severity: Severity::Error, file, line: Some(resolved_line), message: bang_msg },
                    );
                }
                continue;
            }
            pending_bang_error = None;
            push_unique(
                out,
                Diagnostic { severity: Severity::Error, file, line: Some(line_no), message: msg.to_string() },
            );
            continue;
        }

        // 3. `LaTeX Warning: ... on input line N.` (may wrap across 2 lines in TeX logs)
        if line.starts_with("LaTeX Warning:") {
            let mut combined = line.to_string();
            if !combined.contains("on input line ")
                && let Some(next) = lines.get(idx + 1)
                && next.contains("on input line ")
            {
                combined.push(' ');
                combined.push_str(next.trim());
            }
            if let Some(line_no) = extract_input_line(&combined) {
                let msg = combined.strip_prefix("LaTeX Warning:").unwrap_or(&combined).trim().to_string();
                push_unique(
                    out,
                    Diagnostic {
                        severity: Severity::Warning,
                        file: normalize_rel_path(main_file),
                        line: Some(line_no),
                        message: msg,
                    },
                );
            }
        }
    }

    if let Some(bang_msg) = pending_bang_error {
        push_unique(
            out,
            Diagnostic {
                severity: Severity::Error,
                file: normalize_rel_path(main_file),
                line: None,
                message: bang_msg,
            },
        );
    }
}

fn parse_bibtex_log(text: &str, out: &mut Vec<Diagnostic>) {
    // BibTeX format: `<message>---line <N> of file <file.bib>`
    for raw in text.lines() {
        let line = raw.trim();
        let Some((msg, rest)) = line.split_once("---line ") else { continue };
        let Some((num_str, file_part)) = rest.split_once(" of file ") else { continue };
        let Ok(line_no) = num_str.trim().parse::<u32>() else { continue };
        let file = normalize_rel_path(file_part.trim());
        push_unique(
            out,
            Diagnostic { severity: Severity::Error, file, line: Some(line_no), message: msg.trim().to_string() },
        );
    }
}

fn parse_file_line_error(line: &str) -> Option<(String, u32, &str)> {
    // Only match paths that look like `./file.tex:12: msg` or `sub/file.tex:12: msg`.
    let first_colon = line.find(':')?;
    let file_part = &line[..first_colon];
    if file_part.is_empty()
        || file_part.contains(' ')
        || !(file_part.ends_with(".tex") || file_part.ends_with(".sty") || file_part.ends_with(".cls"))
    {
        return None;
    }
    let after_first = &line[first_colon + 1..];
    let second_colon = after_first.find(':')?;
    let line_no: u32 = after_first[..second_colon].parse().ok()?;
    let msg = after_first[second_colon + 1..].trim();
    if msg.is_empty() {
        return None;
    }
    Some((normalize_rel_path(file_part), line_no, msg))
}

fn extract_input_line(text: &str) -> Option<u32> {
    let rest = text.split("on input line ").nth(1)?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// When LaTeX errors on `\usepackage{foo}`, `\@ifnextchar[` peeks onto the next line before
/// failing, so `Emergency stop.` reports the line *after* `\usepackage{foo}`. Look upward in
/// the source file for the matching `\usepackage` or `\RequirePackage` line.
fn resolve_missing_package_line(
    bang_msg: &str,
    rel_file: &str,
    reported_line: u32,
    project_root: Option<&Path>,
) -> u32 {
    let Some(root) = project_root else { return reported_line };
    let Some(pkg) = extract_missing_sty_name(bang_msg) else { return reported_line };
    let Ok(src) = std::fs::read_to_string(root.join(rel_file)) else { return reported_line };
    let max_idx = (reported_line as usize).min(src.lines().count());
    let src_lines: Vec<&str> = src.lines().collect();
    for idx in (0..max_idx).rev() {
        let l = src_lines[idx];
        if (l.contains("\\usepackage") || l.contains("\\RequirePackage")) && l.contains(pkg) {
            return (idx + 1) as u32;
        }
    }
    reported_line
}

fn extract_missing_sty_name(msg: &str) -> Option<&str> {
    let start = msg.find("File `")? + "File `".len();
    let end = msg[start..].find(".sty'")?;
    Some(&msg[start..start + end])
}

fn normalize_rel_path(path: &str) -> String {
    let p = path.replace('\\', "/");
    p.strip_prefix("./").unwrap_or(&p).to_string()
}

fn push_unique(out: &mut Vec<Diagnostic>, item: Diagnostic) {
    if !out.contains(&item) {
        out.push(item);
    }
}
