//! A tiny engine: shows the lines of a document as they are, each in a line of its own, and tells where they
//! came from. It knows `\input{file}` and `\newpage`, and leaves out other lines that start with a command.
//! `\bar{300}` is a black bar over the whole width of the page, 300 points tall, at its bottom. A test can tell
//! by the pixels which version of a document was drawn.

use std::fmt::Write;
use std::path::Path;
use std::{fs, io};

const WIDTH: usize = 612;
const HEIGHT: usize = 792;
/// Where lines start, and how far apart they are.
const MARGIN: usize = 72;
const LEADING: usize = 20;
/// SyncTeX's units in a point of the PDF.
const UNITS: usize = 65_782;

struct Line {
    file: usize,
    number: usize,
    text: String,
}

#[derive(Default)]
struct Document {
    /// How tall the bar on each page is, by page number from 0.
    bars: Vec<(usize, usize)>,
    /// In the order of their SyncTeX tags, which start at 1.
    files: Vec<String>,
    pages: Vec<Vec<Line>>,
}

impl Document {
    fn read(&mut self, folder: &Path, name: &str) -> io::Result<()> {
        let source = fs::read_to_string(folder.join(name))?;
        self.files.push(format!("{}/./{name}", folder.display()));
        let file = self.files.len();
        for (i, text) in source.lines().enumerate() {
            let text = text.trim();
            if let Some((name, _)) = text.strip_prefix("\\input{").and_then(|rest| rest.split_once('}')) {
                self.read(folder, name)?;
            } else if let Some(height) =
                text.strip_prefix("\\bar{").and_then(|rest| rest.strip_suffix('}')?.parse().ok())
            {
                if self.pages.is_empty() {
                    self.pages.push(Vec::new());
                }
                self.bars.push((self.pages.len() - 1, height));
            } else if text == "\\newpage" {
                self.pages.push(Vec::new());
            } else if !text.is_empty() && !text.starts_with(['\\', '%']) {
                if self.pages.last().is_none_or(|page| page.len() == (HEIGHT - 2 * MARGIN) / LEADING) {
                    self.pages.push(Vec::new());
                }
                let line = Line { file, number: i + 1, text: text.to_string() };
                self.pages.last_mut().expect("there is a page now").push(line);
            }
        }
        Ok(())
    }

    fn pdf(&self) -> String {
        let kids: String = (0..self.pages.len()).map(|i| format!("{} 0 R ", 4 + 2 * i)).collect();
        let mut objects = vec![
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            format!("<</Type/Pages/Kids[{kids}]/Count {}>>", self.pages.len()),
            "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".to_string(),
        ];
        for (number, page) in self.pages.iter().enumerate() {
            let mut content = String::new();
            for (_, height) in self.bars.iter().filter(|(page, _)| *page == number) {
                let _ = writeln!(content, "0 0 {WIDTH} {height} re f");
            }
            for (i, line) in page.iter().enumerate() {
                let y = HEIGHT - baseline(i);
                let _ = writeln!(content, "BT /F 12 Tf {MARGIN} {y} Td ({}) Tj ET", escaped(&line.text));
            }
            objects.push(format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 {WIDTH} {HEIGHT}]/Resources<</Font<</F 3 0 R>>>>/Contents {} 0 R>>",
                objects.len() + 2
            ));
            objects.push(format!("<</Length {}>>stream\n{content}endstream", content.len()));
        }
        let mut pdf = String::from("%PDF-1.4\n");
        let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for (i, object) in objects.iter().enumerate() {
            let _ = writeln!(table, "{:010} 00000 n ", pdf.len());
            let _ = writeln!(pdf, "{} 0 obj{object}endobj", i + 1);
        }
        let start = pdf.len();
        pdf + &table + &format!("trailer<</Size {}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n", objects.len() + 1)
    }

    fn synctex(&self) -> String {
        let mut data = String::from("SyncTeX Version:1\n");
        for (i, file) in self.files.iter().enumerate() {
            let _ = writeln!(data, "Input:{}:{file}", i + 1);
        }
        let _ = writeln!(data, "Magnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:");
        let width = (WIDTH - 2 * MARGIN) * UNITS;
        for (i, page) in self.pages.iter().enumerate() {
            let _ = writeln!(data, "{{{0}\n[1,1:0,{1}:{2},{1},0", i + 1, HEIGHT * UNITS, WIDTH * UNITS);
            for (i, line) in page.iter().enumerate() {
                let at = format!("{},{}:{},{}", line.file, line.number, MARGIN * UNITS, baseline(i) * UNITS);
                let _ = writeln!(data, "({at}:{width},{},{}\nx{at}\n)", 9 * UNITS, 3 * UNITS);
            }
            let _ = writeln!(data, "]\n}}{}", i + 1);
        }
        data + "Postamble:\n"
    }
}

/// How far below the top of the page the line at `index` stands.
fn baseline(index: usize) -> usize {
    MARGIN + (index + 1) * LEADING
}

/// The inside of a PDF string. Its characters must be ones of Latin-1.
fn escaped(text: &str) -> String {
    let code = |char: char| u8::try_from(char).unwrap_or(b'?');
    text.chars().map(|char| format!("\\{:03o}", code(char))).collect()
}

/// The PDF of the document whose main file is `main` in `folder`, and its SyncTeX data.
///
/// # Errors
/// If one of its files can't be read.
pub fn typeset(folder: &Path, main: &str) -> io::Result<(String, String)> {
    let mut document = Document::default();
    document.read(folder, main)?;
    if document.pages.is_empty() {
        document.pages.push(Vec::new());
    }
    Ok((document.pdf(), document.synctex()))
}
