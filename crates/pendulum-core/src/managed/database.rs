//! TeX Live's package database (`texlive.tlpdb`): what each package needs, which files it brings, and
//! the checksum of its archive.
//!
//! It is one text file, with a blank line between packages:
//!
//! ```text
//! name siunitx
//! revision 73212
//! shortdesc A comprehensive (SI) units package
//! depend translations
//! containersize 70236
//! containerchecksum 0f4a...
//! runfiles size=121
//!  RELOC/tex/latex/siunitx/siunitx.sty
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Debug)]
pub struct Database {
    text: String,
    /// Where each package is in `text`.
    packages: BTreeMap<String, Range<usize>>,
}

/// One package.
#[derive(Debug, Clone, Copy)]
pub struct Package<'a> {
    pub name: &'a str,
    entry: &'a str,
}

impl<'a> Package<'a> {
    fn values(self, key: &'a str) -> impl Iterator<Item = &'a str> {
        self.entry.lines().filter_map(move |line| line.strip_prefix(key)?.strip_prefix(' '))
    }

    fn value(self, key: &'a str) -> Option<&'a str> {
        self.values(key).next()
    }

    pub fn revision(self) -> &'a str {
        self.value("revision").unwrap_or_default()
    }

    /// The size of its archive, in bytes.
    pub fn bytes(self) -> u64 {
        self.value("containersize").and_then(|size| size.parse().ok()).unwrap_or(0)
    }

    pub fn sha512(self) -> &'a str {
        self.value("containerchecksum").unwrap_or_default()
    }

    /// One line on what it is for.
    pub fn summary(self) -> &'a str {
        self.value("shortdesc").unwrap_or_default()
    }

    /// Its archive in the repository.
    pub fn archive(self) -> String {
        format!("{}.tar.xz", self.name)
    }

    /// The files TeX can use, without documentation, sources and programs.
    fn run_files(self) -> impl Iterator<Item = &'a str> {
        let mut inside = false;
        self.entry.lines().filter_map(move |line| {
            let Some(file) = line.strip_prefix(' ') else {
                inside = line.starts_with("runfiles ");
                return None;
            };
            inside.then_some(file)
        })
    }
}

/// Packages of the app's own tools and of the computer, not of documents.
fn is_internal(name: &str) -> bool {
    name.starts_with("00texlive")
        || name.contains('.')
        || name.starts_with("scheme-")
        || name.starts_with("collection-")
}

impl Database {
    pub fn new(mut text: String) -> Self {
        // TeX Live's programs write an installation's database that way on Windows.
        if text.contains('\r') {
            text = text.replace("\r\n", "\n");
        }
        let mut packages = BTreeMap::new();
        let mut at = 0;
        for entry in text.split("\n\n") {
            let start = at + (entry.len() - entry.trim_start_matches('\n').len());
            if let Some(name) = text[start..].strip_prefix("name ").and_then(|rest| rest.lines().next()) {
                packages.insert(name.to_string(), start..at + entry.len());
            }
            at += entry.len() + 2;
        }
        Self { text, packages }
    }

    /// Whether there is such a package, and it is one that documents use.
    pub fn has_for_documents(&self, name: &str) -> bool {
        self.packages.contains_key(name) && !is_internal(name)
    }

    pub fn get(&self, name: &str) -> Option<Package<'_>> {
        let (name, range) = self.packages.get_key_value(name)?;
        Some(Package { name, entry: &self.text[range.clone()] })
    }

    /// `names` and everything they need on `platform`, sorted. Names that aren't in the database are
    /// left out.
    pub fn with_dependencies<'a>(&self, names: impl IntoIterator<Item = &'a str>, platform: &str) -> BTreeSet<String> {
        let mut wanted = BTreeSet::new();
        let mut waiting: Vec<String> = names.into_iter().map(str::to_string).collect();
        while let Some(name) = waiting.pop() {
            let Some(package) = self.get(&name) else { continue };
            if !wanted.insert(name.clone()) {
                continue;
            }
            // `biber.ARCH` stands for the programs: `biber.windows` here.
            waiting.extend(package.values("depend").map(|needed| match needed.strip_suffix(".ARCH") {
                Some(name) => format!("{name}.{platform}"),
                None => needed.to_string(),
            }));
        }
        wanted
    }

    /// The package that brings a file that documents load by its name alone. `None` when there is none,
    /// or the name says it is a file of the author's.
    pub fn package_with(&self, file: &str) -> Option<Package<'_>> {
        const LOADED_BY_NAME: &[&str] =
            &[".sty", ".cls", ".clo", ".def", ".cfg", ".fd", ".ldf", ".tfm", ".bst", ".bbx", ".cbx", ".lbx", ".tex"];
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_.+".contains(c);
        if !file.chars().all(plain) || !LOADED_BY_NAME.iter().any(|ending| file.ends_with(ending)) {
            return None;
        }
        let stem = file.split('.').next().unwrap_or(file);
        // Several packages can bring one file. The one named after it is what people mean by it, and
        // the development version of LaTeX is what they never do.
        let rank = |package: Package, path: &str| {
            let folders = ["/tex/latex/", "/tex/generic/", "/bibtex/", "/fonts/"];
            let folder = folders.iter().position(|folder| path.contains(folder)).unwrap_or(folders.len());
            (path.contains("-dev/"), !package.name.eq_ignore_ascii_case(stem), folder)
        };
        self.packages
            .keys()
            .filter(|name| !is_internal(name))
            .filter_map(|name| self.get(name))
            .filter_map(|package| {
                let path = package.run_files().find(|path| path.rsplit('/').next() == Some(file))?;
                Some((rank(package, path), package))
            })
            .min_by_key(|(rank, package)| (*rank, package.name))
            .map(|(_, package)| package)
    }

    /// The part of the database about `names`, as a database of its own. `scheme-minimal`, which TeX Live's
    /// installer is told to install, also needs everything in `also` there.
    pub fn excerpt<'a>(&'a self, names: impl IntoIterator<Item = &'a str>, also: &[String]) -> String {
        let settings = self.packages.keys().map(String::as_str).filter(|name| name.starts_with("00texlive"));
        let names: BTreeSet<&str> = settings.chain(names).collect();
        let mut text = String::new();
        for package in names.into_iter().filter_map(|name| self.get(name)) {
            text.push_str(package.entry);
            text.push('\n');
            if package.name == SCHEME {
                for name in also {
                    text.push_str(&format!("depend {name}\n"));
                }
            }
            text.push('\n');
        }
        text
    }
}

/// The scheme (TeX Live's word for a set of packages) that stands for the app's own choice.
pub const SCHEME: &str = "scheme-minimal";

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "name 00texlive.config\nrevision 1\n\n\
        name babel\nrevision 7\nrunfiles size=1\n RELOC/tex/generic/babel/babel.sty\n\n\
        name biber\nrevision 3\ndepend biber.ARCH\n\n\
        name biber.windows\nrevision 3\ncontainersize 12\ncontainerchecksum abc\nbinfiles arch=windows size=2\n bin/windows/biber.exe\n\n\
        name latex-dev\nrevision 1\nrunfiles size=1\n RELOC/tex/latex-dev/x/units.sty\n\n\
        name scheme-minimal\nrevision 1\ndepend babel\n\n\
        name siunits\nrevision 5\nshortdesc Old units\nrunfiles size=1\n RELOC/tex/latex/siunits/units.sty\n\n\
        name simplekv\nrevision 2\nrunfiles size=1\n RELOC/tex/generic/simplekv/simplekv.tex\n\n\
        name units\nrevision 9\nshortdesc Typeset units\ndepend babel\ncontainersize 70\n\
        docfiles size=1\n RELOC/doc/latex/units/only-docs.sty\nrunfiles size=3\n RELOC/tex/latex/units/units.sty\n RELOC/tex/latex/units/a.cfg\n";

    fn database() -> Database {
        Database::new(TEXT.into())
    }

    #[test]
    fn packages_come_with_what_they_need_on_this_platform() {
        let db = database();
        let all = db.with_dependencies(["units", "biber", "gone"], "windows");
        assert_eq!(all.iter().map(String::as_str).collect::<Vec<_>>(), ["babel", "biber", "biber.windows", "units"]);
        let program = db.get("biber.windows").unwrap();
        assert_eq!((program.bytes(), program.sha512(), program.revision()), (12, "abc", "3"));
        assert_eq!(program.archive(), "biber.windows.tar.xz");
        assert_eq!(db.get("units").unwrap().summary(), "Typeset units");
        let on_windows = Database::new(TEXT.replace('\n', "\r\n"));
        assert_eq!(on_windows.with_dependencies(["units", "biber", "gone"], "windows"), all);
        assert_eq!(on_windows.get("units").unwrap().revision(), "9");
    }

    #[test]
    fn a_missing_file_leads_to_the_package_that_people_mean() {
        let db = database();
        let package = |file| db.package_with(file).map(|package| package.name);
        assert_eq!(package("units.sty"), Some("units"));
        assert_eq!(package("babel.sty"), Some("babel"));
        assert_eq!(package("a.cfg"), Some("units"));
        assert_eq!(package("simplekv.tex"), Some("simplekv"));
        for not_ours in
            ["only-docs.sty", "biber.exe", "nothing.sty", "chapters/units.sty", "units.tex", "../units.sty", ""]
        {
            assert_eq!(package(not_ours), None, "{not_ours}");
        }
    }

    #[test]
    fn an_excerpt_is_a_database_with_the_apps_own_scheme() {
        let part = Database::new(database().excerpt(["units", "scheme-minimal"], &["units".into(), "biber".into()]));
        assert_eq!(part.packages.keys().collect::<Vec<_>>(), ["00texlive.config", "scheme-minimal", "units"]);
        let needs: Vec<_> = part.get("scheme-minimal").unwrap().values("depend").collect();
        assert_eq!(needs, ["babel", "units", "biber"]);
        assert_eq!(part.get("units").unwrap().entry, database().get("units").unwrap().entry.trim_end());
    }
}
