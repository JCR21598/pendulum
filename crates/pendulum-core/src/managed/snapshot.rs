//! Which TeX Live the app installs: one frozen release, named by the checksums of its files.
//!
//! TeX Live's yearly releases stop changing once the next one is out, and several sites keep them. The
//! app trusts none of those sites. It knows the checksum of the installer and of the package database,
//! which has the checksum of every package.

/// A frozen package repository and what the app installs from it.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// Names it in the app's records. Another one is an update.
    pub id: String,
    /// The TeX Live release, as its programs print it.
    pub release: String,
    /// Copies of the repository, best first. All have the same files.
    pub mirrors: Vec<String>,
    /// The package database, compressed.
    pub database: RemoteFile,
    /// SHA-512 of the database once unpacked.
    pub database_sha512: String,
    /// TeX Live's own installer.
    pub installer: RemoteFile,
    /// What is installed at first. What these depend on comes with them.
    pub packages: Vec<String>,
    /// About how much that is, to say before anything is downloaded.
    pub size: Size,
}

/// A file of the repository, by its path in there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub path: String,
    pub bytes: u64,
    pub sha512: String,
}

/// In bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// The packages, the database and the installer.
    pub download: u64,
    /// The installation, once done.
    pub disk: u64,
}

/// TeX Live's name for this kind of computer, or `None` if the app can't install it here.
pub fn platform() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("universal-darwin")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")) {
        Some("x86_64-linux")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64", target_env = "gnu")) {
        Some("aarch64-linux")
    } else if cfg!(windows) {
        Some("windows") // x64, which Windows on ARM runs too
    } else {
        None
    }
}

/// Enough for papers and theses with every engine, and the classes of common journals. Without
/// documentation or sources. `cm-super`, a quarter of the download, has the fonts for
/// `\usepackage[T1]{fontenc}`: without it, those documents get bitmaps.
const PACKAGES: &[&str] = &[
    "collection-basic",
    "collection-fontsrecommended",
    "collection-latex",
    "collection-latexrecommended",
    "collection-luatex",
    "collection-xetex",
    "acmart",
    "acronym",
    "algorithmicx",
    "algorithms",
    "biber",
    "biblatex",
    "cleveref",
    "elsarticle",
    "enumitem",
    "glossaries",
    "ieeetran",
    "latexmk",
    "llncs",
    "logreq",
    "multirow",
    "natbib",
    "pgfplots",
    "placeins",
    "preprint",
    "revtex",
    "siunitx",
    "subfig",
    "synctex",
    "titlesec",
    "todonotes",
    "wrapfig",
];

impl Snapshot {
    /// The one this version of the app installs.
    ///
    /// TeX Live 2025, frozen on 2026-03-01. Not 2026, which is still changing, and whose Biber needs
    /// macOS 27.
    pub fn pinned() -> Self {
        const MB: u64 = 1_000_000;
        let installer = if cfg!(windows) {
            RemoteFile {
                path: "install-tl.zip".into(),
                bytes: 36_160_153,
                sha512: "4571b00c2ca493b594097355735eb20a07c7ca52871515419ecef4951a59e4d4d24318edd92ccb917a6dc8883366d8930183c8d3173e23d3bd33fdf2a8ca8964".into(),
            }
        } else {
            RemoteFile {
                path: "install-tl-unx.tar.gz".into(),
                bytes: 5_866_884,
                sha512: "a307d7d11bcbd1f054ad0b0d476f7f12bc1a40d07445020edef8713b44453831d18a2f1722c3d2b0ea2e4fe6c06183a79d1c4049495113f412a9f5a570a8614d".into(),
            }
        };
        let (download, disk) = match platform() {
            Some("universal-darwin") => (227, 450),
            Some("windows") => (206, 450),
            _ => (170, 400),
        };
        Self {
            id: "texlive-2025-final".into(),
            release: "2025".into(),
            mirrors: [
                "https://ftp.math.utah.edu/pub/tex/historic",
                "https://texlive.info/historic",
                "https://ftp.tu-chemnitz.de/pub/tug/historic",
                "https://mirrors.tuna.tsinghua.edu.cn/tex-historic-archive",
            ]
            .map(|site| format!("{site}/systems/texlive/2025/tlnet-final"))
            .into(),
            database: RemoteFile {
                path: "tlpkg/texlive.tlpdb.xz".into(),
                bytes: 2_704_836,
                sha512: "8746e2ee8b8452b71540d1902c047676b9722dcb1af59f22b95bf4be9101bceb24143a23052e761cbec1590705c7cd7a47dc8b4cd33e5dddd28910c034b9488c".into(),
            },
            database_sha512: "2fb7adc54cff58fa55c5b7c1bd3034e1efd849d0b73535c8dcdf0d8a36f66998b7a578ae036ef24354641be5f3738b0ad1323b7318581d88a0e271d1ac12cb2b".into(),
            installer,
            packages: PACKAGES.iter().map(|name| name.to_string()).collect(),
            size: Size { download: download * MB, disk: disk * MB },
        }
    }
}
