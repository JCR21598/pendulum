//! SyncTeX: which line of the source made which place in the PDF.
//!
//! The engine writes a `.synctex.gz` file next to the PDF. For each page it has the tree of boxes TeX put
//! on it, and in the boxes the spaces, kerns and so on between the words, each with the file and line it
//! came from. This reads that file itself rather than run TeX Live's `synctex`. That way it needs no
//! sandboxed process for each click, paths with any characters work on every platform, and it finds
//! the right line more often: in paragraphs that are several source lines long, `synctex` takes whatever
//! record is nearest, which is often the one before the word.
//!
//! A hostile project can write anything into the file, so sizes are limited and nothing in it is
//! trusted: names of files are only ever compared with those in the project.

use crate::error::{CoreError, ErrorCode};
use crate::sandbox::plain_path;
use crate::scope::Scope;
use flate2::read::GzDecoder;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use ts_rs::TS;

/// The most that is unpacked. A 177-page thesis has about 5 MB.
const MAX_BYTES: u64 = 128 * 1024 * 1024;
/// TeX's scaled points in one PDF point (1/72 inch).
const SP_PER_POINT: f64 = 65_781.76;
const GZIP: &[u8] = &[0x1f, 0x8b];

/// A place in a PDF, in points (1/72 inch) from the top left corner of the page as TeX made it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
pub struct PdfPlace {
    /// 1-based.
    pub page: u32,
    /// The line of text, formula or the like that the source line made (the first one, if several).
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A line of a source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct SourcePlace {
    /// Project-relative and canonical, as `file.readText` names it.
    pub path: String,
    /// 1-based. The file can have become shorter since the PDF was made.
    pub line: u32,
}

/// The file of the project in `sources` that TeX calls `name`, as the UI names it. TeX joins the folder it
/// runs in, which is the project's, and the name as the document has it: `/paper/./chapters/one.tex`.
/// `None` for a file that is somewhere else. One that is gone by now keeps the name it had.
pub fn project_file(sources: &Scope, name: &str) -> Option<String> {
    let segments = |path: &str| -> Vec<String> {
        let path = if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() };
        let mut segments: Vec<String> = Vec::new();
        for segment in path.split('/') {
            match segment {
                "" | "." => {}
                ".." => drop(segments.pop()),
                _ => segments.push(segment.to_string()),
            }
        }
        segments
    };
    // Around names with spaces, or a part of them.
    let name = name.replace('"', "");
    let root = segments(plain_path(sources.root()).to_str()?);
    let mut file = segments(&name);
    if Path::new(&name).is_absolute() {
        let same = |(a, b): (&String, &String)| a == b || cfg!(windows) && a.eq_ignore_ascii_case(b);
        if file.len() <= root.len() || !root.iter().zip(&file).all(same) {
            return None;
        }
        file.drain(..root.len());
    }
    let file = file.join("/");
    match sources.canonical_path(&file) {
        Ok(path) => Some(path),
        Err(e) => (e.code == ErrorCode::NotFound).then_some(file),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A box of things above each other.
    Vertical,
    /// A box of things next to each other, such as a line of text.
    Horizontal,
    /// Where one word ends and the next begins: glue, a kern, or the edge of a formula. TeX notes where
    /// its right end is, with the line it had read up to, which is the line of the word before.
    Gap,
    /// Any other record. Its line can be the one where the paragraph ended.
    Other,
}

#[derive(Debug)]
struct Node {
    kind: Kind,
    file: u32,
    line: u32,
    /// Left edge and baseline.
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    depth: i32,
    /// The box it is in, by index. Always earlier in the page.
    parent: Option<usize>,
}

impl Node {
    fn is_box(&self) -> bool {
        matches!(self.kind, Kind::Vertical | Kind::Horizontal)
    }

    fn tall(&self) -> i64 {
        i64::from(self.height) + i64::from(self.depth)
    }

    /// Left, top, right and bottom. Boxes can have negative sizes.
    fn edges(&self) -> [i64; 4] {
        let [x, y, w, h, d] = [self.x, self.y, self.width, self.height, self.depth].map(i64::from);
        [x.min(x + w), (y - h).min(y + d), x.max(x + w), (y - h).max(y + d)]
    }
}

struct Page {
    number: u32,
    nodes: Vec<Node>,
}

/// What a SyncTeX file says.
pub struct SyncTex {
    /// The files read, by their number in it.
    files: HashMap<u32, String>,
    pages: Vec<Page>,
    /// Points in one of its units, and how far its origin is from the page's corner, in its units.
    scale: f64,
    offset: [f64; 2],
}

impl SyncTex {
    /// Read the contents of a `.synctex.gz` file, or an unpacked one.
    pub fn read(bytes: &[u8]) -> Result<Self, CoreError> {
        Self::read_up_to(bytes, MAX_BYTES)
    }

    fn read_up_to(bytes: &[u8], limit: u64) -> Result<Self, CoreError> {
        let bad = || CoreError::new(ErrorCode::Io, "the PDF's SyncTeX data could not be read. Compile again");
        let mut text = Vec::new();
        if bytes.starts_with(GZIP) {
            GzDecoder::new(bytes).take(limit + 1).read_to_end(&mut text).map_err(|_| bad())?;
        } else {
            bytes.take(limit + 1).read_to_end(&mut text).map_err(|_| bad())?;
        }
        if text.len() as u64 > limit {
            return Err(CoreError::new(ErrorCode::FileTooLarge, "the PDF's SyncTeX data is too large to use"));
        }
        if !text.starts_with(b"SyncTeX Version:") {
            return Err(bad());
        }
        Ok(Self::parse(&text))
    }

    fn parse(text: &[u8]) -> Self {
        let mut read = Self { files: HashMap::new(), pages: Vec::new(), scale: 1.0, offset: [0.0; 2] };
        let (mut unit, mut magnification) = (1.0, 1000.0);
        let mut page: Option<Page> = None;
        let mut open: Vec<usize> = Vec::new();
        // Inside a form, which has coordinates of its own.
        let mut forms = 0_usize;
        let mut baseline = 0;
        for line in text.split(|&b| b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let Some((&mark, rest)) = line.split_first() else { continue };
            let Some(current) = &mut page else {
                let line = String::from_utf8_lossy(line);
                if mark == b'{' {
                    page = line[1..].parse().ok().map(|number| Page { number, nodes: Vec::new() });
                    (forms, baseline) = (0, 0);
                    open.clear();
                } else {
                    read.header(&line, &mut unit, &mut magnification);
                }
                continue;
            };
            match mark {
                b'}' => read.pages.extend(page.take()),
                b'<' => forms += 1,
                b'>' => forms = forms.saturating_sub(1),
                _ if forms > 0 => {}
                b']' | b')' => {
                    open.pop();
                }
                b'I' => read.header(&String::from_utf8_lossy(line), &mut unit, &mut magnification),
                _ => {
                    let kind = match mark {
                        b'[' => Kind::Vertical,
                        b'(' => Kind::Horizontal,
                        b'g' | b'k' | b'$' => Kind::Gap,
                        b'x' | b'h' | b'v' | b'r' => Kind::Other,
                        _ => continue,
                    };
                    let node = std::str::from_utf8(rest).ok().and_then(|rest| node(kind, rest, &mut baseline));
                    let Some(mut node) = node else {
                        // Its end is still to come.
                        if matches!(kind, Kind::Vertical | Kind::Horizontal) {
                            open.extend(open.last().copied());
                        }
                        continue;
                    };
                    node.parent = open.last().copied();
                    if node.is_box() {
                        open.push(current.nodes.len());
                    }
                    current.nodes.push(node);
                }
            }
        }
        read.scale = unit * magnification / 1000.0 / SP_PER_POINT;
        read
    }

    /// Take in a line that isn't about a page. Those after the last page replace those at the start.
    fn header(&mut self, line: &str, unit: &mut f64, magnification: &mut f64) {
        let Some((name, value)) = line.split_once(':') else { return };
        if name == "Input" {
            if let Some((file, path)) = value.split_once(':')
                && let Ok(file) = file.parse()
            {
                self.files.insert(file, path.to_string());
            }
            return;
        }
        let Ok(value) = value.trim().parse::<i32>().map(f64::from) else { return };
        match name {
            "Unit" if value > 0.0 => *unit = value,
            "Magnification" if value > 0.0 => *magnification = value,
            "X Offset" => self.offset[0] = value,
            "Y Offset" => self.offset[1] = value,
            _ => {}
        }
    }

    /// Where the PDF shows line `line` of the file that `is_file` recognizes, by the name TeX has for it. A
    /// line that made nothing, such as a comment, counts as the closest one that did. `None` when nothing
    /// in the PDF comes from that file.
    pub fn find_source(&self, is_file: impl Fn(&str) -> bool, line: u32) -> Option<PdfPlace> {
        let files: Vec<u32> = self.files.iter().filter(|(_, name)| is_file(name)).map(|(&file, _)| file).collect();
        if files.is_empty() {
            return None;
        }
        let mut best: Option<((bool, u32, bool, bool), PdfPlace)> = None;
        for page in &self.pages {
            let body = page.body();
            for (i, node) in page.nodes.iter().enumerate() {
                if !files.contains(&node.file) || node.kind == Kind::Vertical {
                    continue;
                }
                // A header or page number has the line TeX had read up to when the page was full.
                let rank = (
                    !body.is_none_or(|body| page.is_in(i, body)),
                    node.line.abs_diff(line),
                    node.line < line,
                    node.kind != Kind::Gap,
                );
                if best.as_ref().is_none_or(|(best, _)| rank < *best) {
                    best = Some((rank, self.place(page, page.line_of_text(i))));
                }
            }
        }
        best.map(|(_, place)| place)
    }

    /// The source of what is at `x`, `y` on page `page`, in points from its top left corner, or of what is
    /// closest to that. `source` says what file of the project a name of TeX's stands for. Things from
    /// other files, such as a bibliography that BibTeX made, count as what is before them on the page.
    pub fn find_place(
        &self,
        page: u32,
        x: f64,
        y: f64,
        source: impl Fn(&str) -> Option<String>,
    ) -> Option<SourcePlace> {
        let page = self.pages.iter().find(|p| p.number == page)?;
        let [x, y] = [x / self.scale - self.offset[0], y / self.scale - self.offset[1]];
        let mut known: HashMap<u32, Option<String>> = HashMap::new();
        let mut place = |node: &Node| {
            let name = known.entry(node.file).or_insert_with(|| source(self.files.get(&node.file)?));
            name.clone().map(|path| SourcePlace { path, line: node.line.max(1) })
        };

        let mut has_content = vec![false; page.nodes.len()];
        for parent in page.nodes.iter().filter_map(|node| node.parent) {
            has_content[parent] = true;
        }
        let mut closest: Option<((f64, f64), usize)> = None;
        for (i, node) in page.nodes.iter().enumerate() {
            if node.kind != Kind::Horizontal || !has_content[i] {
                continue;
            }
            let [left, top, right, bottom] = node.edges().map(|edge| edge as f64);
            let dx = (left - x).max(x - right).max(0.0);
            let dy = (top - y).max(y - bottom).max(0.0);
            let rank = (dx * dx + dy * dy, (right - left) * (bottom - top));
            if closest.is_none_or(|(best, _)| rank < best) {
                closest = Some((rank, i));
            }
        }
        let line = closest?.1;
        let inside = |outer: usize| page.nodes.iter().enumerate().filter(move |(_, node)| node.parent == Some(outer));
        let after = |node: &Node| f64::from(node.x) >= x;
        // The word ends at the next gap, which has its line.
        let word = inside(line)
            .find(|(_, node)| (node.kind == Kind::Gap || node.is_box()) && after(node))
            .or_else(|| inside(line).find(|(_, node)| after(node)))
            .or_else(|| inside(line).next_back());
        // Then what comes before it, what comes after it, and what it is in.
        let (mut at, mut outer) = (word?.0, line);
        loop {
            let nearby = std::iter::once(at)
                .chain(inside(outer).filter(|&(i, _)| i < at).map(|(i, _)| i).collect::<Vec<_>>().into_iter().rev())
                .chain(inside(outer).filter(|&(i, _)| i > at).map(|(i, _)| i))
                .chain([outer]);
            for i in nearby {
                if let Some(found) = place(&page.nodes[i]) {
                    return Some(found);
                }
            }
            (at, outer) = (outer, page.nodes[outer].parent?);
        }
    }

    fn place(&self, page: &Page, node: &Node) -> PdfPlace {
        let [left, top, right, bottom] = node.edges().map(|edge| edge as f64);
        PdfPlace {
            page: page.number,
            x: (left + self.offset[0]) * self.scale,
            y: (top + self.offset[1]) * self.scale,
            width: (right - left) * self.scale,
            height: (bottom - top) * self.scale,
        }
    }
}

impl Page {
    /// The box with the text of the page, without headers and footers: the tallest one, in the tallest one,
    /// and so on, as long as it is by far the tallest. (Columns next to each other are equally tall.)
    fn body(&self) -> Option<usize> {
        let mut tall: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        let mut roots = Vec::new();
        for (i, node) in self.nodes.iter().enumerate().filter(|(_, node)| node.is_box()) {
            match node.parent {
                None => roots.push(i),
                Some(parent) if 2 * node.tall() >= self.nodes[parent].tall() => tall[parent].push(i),
                Some(_) => {}
            }
        }
        let mut body = roots.into_iter().max_by_key(|&i| self.nodes[i].tall())?;
        while let [only] = tall[body][..] {
            body = only;
        }
        Some(body)
    }

    fn is_in(&self, node: usize, outer: usize) -> bool {
        std::iter::successors(Some(node), |&i| self.nodes[i].parent).any(|i| i == outer)
    }

    /// The whole line of text that a node is in.
    fn line_of_text(&self, node: usize) -> &Node {
        let mut line = node;
        while let Some(parent) = self.nodes[line].parent.filter(|&i| self.nodes[i].kind == Kind::Horizontal) {
            line = parent;
        }
        &self.nodes[line]
    }
}

/// `12,3:4736287,8865054:22609920,655359,183500`: file, line (and sometimes column), position, and size for
/// those that have one. `=` stands for the baseline of the record before.
fn node(kind: Kind, text: &str, baseline: &mut i32) -> Option<Node> {
    let mut parts = text.split(':');
    let mut link = parts.next()?.split(',');
    let (file, line) = (link.next()?.parse().ok()?, link.next()?.parse().ok()?);
    let (x, y) = parts.next()?.split_once(',')?;
    let y = if y == "=" { *baseline } else { y.parse().ok()? };
    *baseline = y;
    let mut sizes = parts.next().unwrap_or_default().split(',').map(|size| size.parse().unwrap_or(0));
    let mut size = || sizes.next().unwrap_or(0);
    let (width, height, depth) = (size(), size(), size());
    Some(Node { kind, file, line, x: x.parse().ok()?, y, width, height, depth, parent: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    /// 1000 units are a point. The page has a header, and a body with a paragraph from lines 3 to 5 of the
    /// chapter, set in two lines, and an entry that comes from BibTeX.
    const PAPER: &str = "SyncTeX Version:1
Input:1:/p/./main.tex
Input:2:/p/./chapters/capítulo 1.tex
Input:3:/out/main.bbl
Output:pdf
Magnification:1000
Unit:65782
X Offset:0
Y Offset:0
Content:
!99
{1
[1,9:0,800:600,800,0
[2,5:100,60:400,20,0
(2,5:100,50:400,10,0
g2,5:300,50
)
]
[1,9:100,700:400,600,0
(1,9:100,120:400,10,2
x2,3:150,120
g2,3:160,=:10
x2,6:210,120
g2,4:220,120:10
k2,4:500,120:0
)
(1,9:100,140:400,10,2
g2,5:180,140:10
g2,6:500,140:320
)
(3,7:100,160:400,10,2
g3,7:300,160
)
(1,7:100,180:400,10,2
<9
g2,1:0,0
>
g3,8:300,180
)
]
]
!99
}1
{2
[2,8:0,800:600,800,0
(2,8:100,100:400,10,0
g2,8:300,100
)
]
}2
Postamble:
Count:9
";

    fn source(name: &str) -> Option<String> {
        name.strip_prefix("/p/./").map(String::from)
    }

    fn chapter(name: &str) -> bool {
        name.ends_with("capítulo 1.tex")
    }

    fn at(read: &SyncTex, x: f64, y: f64) -> Option<(String, u32)> {
        read.find_place(1, x, y, source).map(|place| (place.path, place.line))
    }

    #[test]
    fn finds_the_line_a_word_was_on_also_when_a_paragraph_has_several() {
        let read = SyncTex::read(PAPER.as_bytes()).unwrap();
        let line = |x, y| at(&read, x, y).map(|(path, line)| (path == "chapters/capítulo 1.tex").then_some(line));
        assert_eq!(line(110.0, 115.0), Some(Some(3)));
        assert_eq!(line(155.0, 115.0), Some(Some(3)));
        // The record right after this word has the line of the end of the paragraph.
        assert_eq!(line(200.0, 115.0), Some(Some(4)));
        assert_eq!(line(400.0, 115.0), Some(Some(4)), "the last word of the line of text");
        assert_eq!(line(110.0, 138.0), Some(Some(5)));
        assert_eq!(line(20.0, 139.0), Some(Some(5)), "in the margin");
    }

    #[test]
    fn what_other_programs_wrote_leads_to_what_is_before_it() {
        let read = SyncTex::read(PAPER.as_bytes()).unwrap();
        assert_eq!(at(&read, 150.0, 158.0), Some(("main.tex".into(), 9)));
        assert_eq!(at(&read, 150.0, 178.0), Some(("main.tex".into(), 7)), "and not to what is in a form");
        assert_eq!(read.find_place(1, 150.0, 158.0, |_| None), None);
        assert_eq!(read.find_place(3, 150.0, 158.0, source), None, "there is no such page");
    }

    #[test]
    fn finds_the_first_line_of_text_a_source_line_made_and_not_the_header() {
        let read = SyncTex::read(PAPER.as_bytes()).unwrap();
        let find = |line| read.find_source(chapter, line).unwrap();
        let place = find(5);
        assert_eq!(place.page, 1);
        for (value, near) in [(place.x, 100.0), (place.y, 130.0), (place.width, 400.0), (place.height, 12.0)] {
            assert!((value - near).abs() < 0.01, "{place:?}");
        }
        assert_eq!(find(3).y, find(4).y);
        assert_eq!(find(1), find(3), "a line that made nothing");
        assert_eq!(find(8).page, 2);
        assert_eq!(find(4000).page, 2);
        assert_eq!(read.find_source(|name| name.ends_with("preamble.tex"), 1), None);
    }

    #[test]
    fn names_of_tex_lead_to_files_of_the_project_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("été 1")).unwrap();
        std::fs::write(dir.path().join("été 1/a b.tex"), "").unwrap();
        let sources = Scope::new(dir.path()).unwrap();
        let root = plain_path(sources.root()).to_str().unwrap().replace('\\', "/");
        let file = |name: &str| project_file(&sources, name);
        let found = Some("été 1/a b.tex".to_string());
        for name in ["/./été 1/a b.tex", "/été 1/../été 1/./a b.tex", "/./\"été 1/a b\".tex"] {
            assert_eq!(file(&format!("{root}{name}")), found, "{name}");
        }
        assert_eq!(file("./été 1/a b.tex"), found);
        assert_eq!(file(&format!("{root}/./gone.tex")), Some("gone.tex".into()));
        for name in [format!("{root}/../other.tex"), format!("{root}-2/main.tex"), root.clone()] {
            assert_eq!(file(&name), None, "{name}");
        }
    }

    #[test]
    fn reads_packed_files_up_to_a_limit() {
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(PAPER.as_bytes()).unwrap();
        let packed = packed.finish().unwrap();
        assert!(SyncTex::read(&packed).unwrap().find_source(chapter, 3).is_some());
        let limit = PAPER.len() as u64;
        assert!(SyncTex::read_up_to(&packed, limit).is_ok());
        let code = |bytes: &[u8], limit| SyncTex::read_up_to(bytes, limit).err().unwrap().code;
        assert_eq!(code(&packed, limit - 1), ErrorCode::FileTooLarge);
        assert_eq!(code(&packed[..packed.len() / 2], limit), ErrorCode::Io);
        assert_eq!(code(b"", limit), ErrorCode::Io);
    }

    #[test]
    fn broken_data_finds_nothing_rather_than_failing() {
        for cut in 0..PAPER.len() {
            let text = String::from_utf8_lossy(&PAPER.as_bytes()[..cut]).into_owned();
            // The end of a box or page can come without its beginning, and the other way round.
            for text in [text.clone(), text.replace("\n(", "\n)"), text.replace("[1,9", "[1,"), text + "\n]\n)\n}1"] {
                if let Ok(read) = SyncTex::read(text.as_bytes()) {
                    read.find_source(chapter, 4);
                    at(&read, 200.0, 115.0);
                }
            }
        }
        let extreme = format!(
            "SyncTeX Version:1\nInput:1:/p/./main.tex\n{{1\n(1,1:{0},{0}:{0},{0},{0}\ng1,1:{1},{1}\n)\n}}1\n",
            i32::MAX,
            i32::MIN
        );
        assert_eq!(at(&SyncTex::read(extreme.as_bytes()).unwrap(), 1.0, 1.0), Some(("main.tex".into(), 1)));
    }
}
