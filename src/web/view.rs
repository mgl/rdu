//! What the page shows: folders cut down to what fits on a screen, so that a
//! tree of any size takes little time to send and to draw.

use std::borrow::Cow;
use std::cmp::Reverse;

use serde::Serialize;

use super::Settings;
use super::http::Request;
use crate::tree::{Dir, Entry, Stats};

/// Entries always sent for the list, and largest files.
const LISTED: usize = 200;

/// Most tiles that a page may ask for.
const MAX_TILES: i64 = 50_000;

/// A folder that covers fewer tiles than this is sent without its contents.
const OPEN_TILES: i64 = 40;

/// Levels of folders sent below the current one.
const LEVELS: usize = 7;

/// Types of files, numbered as in `KINDS` in app.js.
const KINDS: usize = 6;
type Kind = usize;
const BINARY: Kind = 0;
const OTHER: Kind = 5;

/// Extensions of each type before `OTHER`.
const EXTENSIONS: [&[&str]; OTHER] = [
    &[
        "a", "bin", "class", "dll", "dylib", "exe", "jar", "lib", "lld", "node", "o", "pdb", "pyc",
        "rlib", "rmeta", "so", "syso", "wasm",
    ],
    &[
        "asm", "astro", "c", "cc", "cjs", "cpp", "css", "cts", "go", "h", "hpp", "java", "js",
        "jsx", "mjs", "mts", "php", "pl", "py", "rb", "rs", "s", "scss", "sh", "ts", "tsx", "vue",
    ],
    &[
        "7z", "bz2", "crate", "deb", "gz", "iso", "rar", "rpm", "tar", "tgz", "whl", "xz", "zip",
        "zst",
    ],
    &[
        "crt", "csv", "db", "doc", "docx", "epub", "htm", "html", "json", "lock", "log", "map",
        "md", "mdx", "odt", "pdf", "ppt", "pptx", "rst", "sqlite", "toml", "txt", "xls", "xlsx",
        "xml", "yaml", "yml",
    ],
    &[
        "avi", "avif", "flac", "gif", "heic", "ico", "jpeg", "jpg", "m4a", "mkv", "mov", "mp3",
        "mp4", "ogg", "opus", "otf", "png", "psd", "svg", "ttf", "wav", "webm", "webp", "woff",
        "woff2",
    ],
];

/// Folders whose files without a known extension are programs or compiled code.
const BINARY_DIRS: [&str; 5] = ["bin", "libexec", "sbin", "target", "tool"];

fn is_binary_dir(name: &str) -> bool {
    BINARY_DIRS.contains(&name)
}

fn classify(name: &str, in_binary_dir: bool) -> Kind {
    let known = name.rsplit_once('.').and_then(|(stem, extension)| {
        let extension = extension.to_ascii_lowercase();
        let listed = |extensions: &&[&str]| extensions.contains(&&*extension);
        // The extension of `.zip` is part of its name.
        EXTENSIONS
            .iter()
            .position(listed)
            .filter(|_| !stem.is_empty())
    });
    match known {
        Some(kind) => kind,
        // Shared libraries end with a version: libz.so.1.
        None if in_binary_dir || name.contains(".so.") => BINARY,
        None => OTHER,
    }
}

/// Bytes of each type: disk usage, then apparent size.
type Totals = [[i64; KINDS]; 2];

/// What the page needs to know about a folder beyond its [`Dir`]. The children
/// are in the same order as `Dir::dirs`.
#[derive(Default)]
struct Summary {
    totals: Totals,
    in_binary_dir: bool,
    dirs: Vec<Summary>,
}

impl Summary {
    /// Recurses once per level, like everything that owns the tree.
    fn new(dir: &Dir, in_binary_dir: bool) -> Self {
        let mut summary = Self {
            in_binary_dir,
            ..Self::default()
        };
        for entry in dir.entries() {
            if let Some(child) = entry.dir {
                let child = Self::new(child, in_binary_dir || is_binary_dir(&entry.name));
                for (totals, added) in summary.totals.iter_mut().zip(&child.totals) {
                    for (total, added) in totals.iter_mut().zip(added) {
                        *total += added;
                    }
                }
                summary.dirs.push(child);
            } else {
                let kind = classify(&entry.name, in_binary_dir);
                for apparent in [false, true] {
                    summary.totals[usize::from(apparent)][kind] +=
                        entry.stats.charged_size(apparent);
                }
            }
        }
        summary
    }
}

/// A folder and its summary.
#[derive(Clone, Copy)]
struct Folder<'a> {
    dir: &'a Dir,
    summary: &'a Summary,
}

impl<'a> Folder<'a> {
    fn child(self, index: usize) -> Option<Self> {
        Some(Self {
            dir: self.dir.dirs.get(index)?,
            summary: self.summary.dirs.get(index)?,
        })
    }

    /// Whether this only leads to another folder, so that both are shown as one.
    fn is_passage(self) -> bool {
        self.dir.dirs.len() == 1 && self.dir.entries().nth(1).is_none()
    }

    fn name(self) -> Cow<'a, str> {
        self.dir.name.to_string_lossy()
    }
}

/// Address of a folder: its index among its siblings at every level, `0.4.1`.
/// Names would not do, as those that are not UTF-8 can look the same.
fn child_id(parent: &str, index: usize) -> String {
    if parent.is_empty() {
        index.to_string()
    } else {
        format!("{parent}.{index}")
    }
}

#[derive(Serialize)]
pub struct View<'a> {
    crumbs: Vec<Crumb<'a>>,
    /// Folder to go back to.
    up: Option<&'a str>,
    apparent: bool,
    si: bool,
    incomplete: bool,
    dir: Node<'a>,
}

#[derive(Serialize)]
struct Crumb<'a> {
    id: &'a str,
    name: Cow<'a, str>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Node<'a> {
    File {
        name: Cow<'a, str>,
        size: i64,
        mtime: i64,
        kind: Kind,
    },
    Folder {
        id: String,
        name: String,
        size: i64,
        items: i64,
        kinds: [i64; KINDS],
        #[serde(skip_serializing_if = "Option::is_none")]
        children: Option<Vec<Node<'a>>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        rest: Option<Rest>,
    },
}

/// Children too small to be sent.
#[derive(Default, Serialize)]
struct Rest {
    count: usize,
    size: i64,
}

#[derive(Serialize)]
pub struct LargeFile<'a> {
    name: Cow<'a, str>,
    size: i64,
    mtime: i64,
    kind: Kind,
    folder: String,
    /// Path of the folder below the current one.
    below: String,
}

/// How a request wants the entries.
struct Choice {
    apparent: bool,
    /// The only type of files wanted.
    kind: Option<Kind>,
    /// Smallest size worth a tile.
    least: i64,
}

impl Choice {
    fn size(&self, stats: &Stats) -> i64 {
        stats.charged_size(self.apparent)
    }
}

pub struct Explorer<'a> {
    root: &'a Dir,
    summary: Summary,
    settings: &'a Settings,
}

impl<'a> Explorer<'a> {
    pub fn new(root: &'a Dir, settings: &'a Settings) -> Self {
        let name = root.name.to_string_lossy();
        Self {
            root,
            summary: Summary::new(root, name.split('/').any(is_binary_dir)),
            settings,
        }
    }

    /// The folders from the root to `id`, each with its own address.
    fn follow<'b>(&self, id: &'b str) -> Option<Vec<(&'b str, Folder<'_>)>> {
        let mut folder = Folder {
            dir: self.root,
            summary: &self.summary,
        };
        let mut trail = vec![("", folder)];
        let mut end = 0;
        for index in id.split('.').filter(|_| !id.is_empty()) {
            folder = folder.child(index.parse().ok()?)?;
            end += index.len();
            trail.push((&id[..end], folder));
            end += 1;
        }
        Some(trail)
    }

    fn choice(&self, request: &Request) -> Choice {
        Choice {
            apparent: request
                .parameter("apparent")
                .map_or(self.settings.apparent, |value| value == "true"),
            kind: request
                .parameter("kind")
                .and_then(|kind| kind.parse().ok())
                .filter(|&kind| kind < KINDS),
            least: 1,
        }
    }

    /// Describes a folder: its largest entries, and all that is large enough to
    /// be drawn below it.
    pub fn view<'b>(&'b self, request: &'b Request) -> Option<View<'b>> {
        let trail = self.follow(request.parameter("id").unwrap_or_default())?;
        let (id, folder) = trail.last()?;
        let mut choice = self.choice(request);
        let tiles = request
            .parameter("tiles")
            .and_then(|tiles| tiles.parse().ok())
            .unwrap_or(1000)
            .clamp(1, MAX_TILES);
        choice.least = (choice.size(&folder.dir.stats) / tiles).max(1);

        let above = &trail[..trail.len() - 1];
        let up = above
            .iter()
            .rfind(|(_, folder)| !folder.is_passage())
            .or(above.first());
        Some(View {
            up: up.map(|(id, _)| *id),
            crumbs: trail
                .iter()
                .map(|(id, folder)| Crumb {
                    id,
                    name: folder.name(),
                })
                .collect(),
            apparent: choice.apparent,
            si: self.settings.si,
            incomplete: folder.dir.stats.flag.is_incomplete(),
            dir: describe(*folder, (*id).to_owned(), 0, &choice),
        })
    }

    /// The largest files anywhere below a folder.
    pub fn largest(&self, request: &Request) -> Option<Vec<LargeFile<'_>>> {
        let id = request.parameter("id").unwrap_or_default();
        let (_, start) = self.follow(id)?.pop()?;
        let choice = self.choice(request);

        // Every folder, with its parent here and its index there. Addresses and
        // paths are only made for the files that are kept.
        let mut folders = vec![(start, 0, 0)];
        let mut files: Vec<(Entry<'_>, Kind, usize)> = Vec::new();
        let mut at = 0;
        while let Some(&(folder, ..)) = folders.get(at) {
            for entry in folder.dir.entries() {
                if let Some(index) = entry.dir_index {
                    folders.push((folder.child(index)?, at, index));
                    continue;
                }
                let kind = classify(&entry.name, folder.summary.in_binary_dir);
                if choice.kind.is_none_or(|wanted| wanted == kind) {
                    files.push((entry, kind, at));
                }
            }
            files.sort_by_key(|(entry, ..)| Reverse(choice.size(&entry.stats)));
            files.truncate(LISTED);
            at += 1;
        }

        let files = files.into_iter().map(|(entry, kind, mut at)| {
            let (mut indices, mut names) = (Vec::new(), Vec::new());
            while at > 0 {
                let (folder, parent, index) = folders[at];
                indices.push(index);
                names.push(folder.name());
                at = parent;
            }
            LargeFile {
                size: choice.size(&entry.stats),
                name: entry.name,
                mtime: entry.stats.mtime,
                kind,
                folder: indices
                    .iter()
                    .rev()
                    .fold(id.to_owned(), |id, &index| child_id(&id, index)),
                below: names.into_iter().rev().collect::<Vec<_>>().join("/"),
            }
        });
        Some(files.collect())
    }
}

/// Describes a folder `level` levels below the current one.
fn describe<'a>(mut folder: Folder<'a>, mut id: String, level: usize, choice: &Choice) -> Node<'a> {
    let mut name = folder.name().into_owned();
    while level > 0 && folder.is_passage() {
        let Some(child) = folder.child(0) else { break };
        folder = child;
        id = child_id(&id, 0);
        name.push('/');
        name.push_str(&folder.name());
    }
    let size = choice.size(&folder.dir.stats);
    let is_open = level == 0 || (level < LEVELS && size / OPEN_TILES >= choice.least);
    let (children, rest) = if is_open {
        let (children, rest) = contents(folder, &id, level, choice);
        (Some(children), Some(rest).filter(|rest| rest.count > 0))
    } else {
        (None, None)
    };
    Node::Folder {
        id,
        name,
        size,
        items: folder.dir.stats.items,
        kinds: folder.summary.totals[usize::from(choice.apparent)],
        children,
        rest,
    }
}

fn contents<'a>(
    folder: Folder<'a>,
    id: &str,
    level: usize,
    choice: &Choice,
) -> (Vec<Node<'a>>, Rest) {
    let kind_of = |entry: &Entry<'_>| classify(&entry.name, folder.summary.in_binary_dir);
    // Bytes that count in the list, where a single type can be wanted.
    let wanted = |entry: &Entry<'_>| match (choice.kind, entry.dir_index) {
        (None, _) => choice.size(&entry.stats),
        (Some(kind), Some(index)) => {
            folder.summary.dirs[index].totals[usize::from(choice.apparent)][kind]
        }
        (Some(kind), None) if kind_of(entry) == kind => choice.size(&entry.stats),
        (Some(_), None) => 0,
    };

    let mut entries: Vec<_> = folder.dir.entries().collect();
    let listed = if level == 0 { LISTED } else { 0 };
    if entries.len() > listed && listed > 0 {
        entries.select_nth_unstable_by_key(listed, |entry| Reverse(wanted(entry)));
    }
    let mut children = Vec::new();
    let mut rest = Rest::default();
    for (position, entry) in entries.into_iter().enumerate() {
        let size = choice.size(&entry.stats);
        if position >= listed && size < choice.least {
            rest.count += 1;
            rest.size += size;
        } else if let Some((index, child)) = entry
            .dir_index
            .and_then(|index| Some((index, folder.child(index)?)))
        {
            children.push(describe(child, child_id(id, index), level + 1, choice));
        } else {
            children.push(Node::File {
                kind: kind_of(&entry),
                name: entry.name,
                size,
                mtime: entry.stats.mtime,
            });
        }
    }
    (children, rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::Flag;
    use serde_json::{Value, json};

    fn file(size: i64) -> Stats {
        Stats::file(size, size * 2, 7)
    }

    fn dir(name: &str, files: &[(&str, i64)], dirs: Vec<Dir>) -> Dir {
        let mut dir = Dir::new(name);
        for &(name, size) in files {
            dir.push_file(name, file(size));
        }
        for child in dirs {
            dir.push_dir(child);
        }
        dir
    }

    /// `src/deep/er/{main.rs, notes}`, `target/{tool, x.o}` and `photo.png`.
    fn tree() -> Dir {
        let er = dir("er", &[("main.rs", 100), ("notes", 20)], vec![]);
        let deep = dir("deep", &[], vec![er]);
        let src = dir("src", &[], vec![deep]);
        let target = dir("target", &[("tool", 3000), ("x.o", 500)], vec![]);
        dir("/data", &[("photo.png", 1000)], vec![src, target])
    }

    fn ask(tree: &Dir, page: &str, query: &str) -> Option<Value> {
        let settings = Settings {
            apparent: true,
            si: true,
        };
        let explorer = Explorer::new(tree, &settings);
        let request = Request::read(format!("GET /?{query} HTTP/1.1\r\n\r\n").as_bytes())
            .unwrap()
            .unwrap();
        if page == "view" {
            Some(serde_json::to_value(explorer.view(&request)?).unwrap())
        } else {
            Some(serde_json::to_value(explorer.largest(&request)?).unwrap())
        }
    }

    fn names(entries: &Value) -> Vec<&str> {
        let entries = entries.as_array().unwrap();
        entries
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn files_are_classified_by_extension_then_by_folder() {
        for (name, in_binary_dir, kind) in [
            ("main.rs", false, 1),
            ("MAIN.RS", true, 1),
            ("libz.so.1.3", false, BINARY),
            ("libz.so", false, BINARY),
            ("a.tar.gz", false, 2),
            ("notes.txt", true, 3),
            ("photo.JPG", false, 4),
            ("rdu", true, BINARY),
            ("rdu", false, OTHER),
            (".zip", false, OTHER),
            ("a.unknown", false, OTHER),
        ] {
            assert_eq!(classify(name, in_binary_dir), kind, "{name}");
        }
    }

    #[test]
    fn a_view_describes_the_folder_and_what_is_below() {
        let view = ask(&tree(), "view", "").unwrap();
        assert_eq!(view["crumbs"], json!([{"id": "", "name": "/data"}]));
        assert_eq!(view["up"], Value::Null);
        assert_eq!(
            (&view["apparent"], &view["si"]),
            (&json!(true), &json!(true))
        );
        assert_eq!(view["incomplete"], json!(false));
        let root = &view["dir"];
        assert_eq!(root["size"], 4620);
        assert_eq!(root["items"], 10);
        assert_eq!(root["kinds"], json!([3500, 100, 0, 0, 1000, 20]));
        assert_eq!(root.get("rest"), None);
        let mut children = names(&root["children"]);
        children.sort_unstable();
        assert_eq!(children, ["photo.png", "src/deep/er", "target"]);
        let photo = &root["children"][0];
        let expected = json!({"name": "photo.png", "size": 1000, "mtime": 7, "kind": 4});
        assert_eq!(*photo, expected);
    }

    #[test]
    fn folders_with_only_a_folder_are_crossed_both_ways() {
        let tree = tree();
        let view = ask(&tree, "view", "id=0.0.0").unwrap();
        assert_eq!(names(&view["crumbs"]), ["/data", "src", "deep", "er"]);
        assert_eq!(view["crumbs"][2]["id"], "0.0");
        assert_eq!(view["up"], "");
        let root = ask(&tree, "view", "").unwrap();
        let source = root["dir"]["children"].as_array().unwrap();
        assert!(source.iter().any(|entry| entry["id"] == "0.0.0"));

        // The folder asked for is itself, and a lone root is a way back.
        let view = ask(&tree, "view", "id=0").unwrap();
        assert_eq!(view["dir"]["name"], "src");
        let alone = dir("/a", &[], vec![dir("b", &[("c", 1)], vec![])]);
        assert_eq!(ask(&alone, "view", "id=0").unwrap()["up"], "");
        // A file beside the only folder must stay visible.
        let beside = dir("x", &[("f", 1)], vec![dir("y", &[("g", 1)], vec![])]);
        let view = ask(&dir("/", &[], vec![beside]), "view", "").unwrap();
        assert_eq!(names(&view["dir"]["children"]), ["x"]);
    }

    #[test]
    fn unknown_folders_are_refused() {
        for id in ["2", "0.1", "x", ".", "0.", "-1"] {
            assert!(ask(&tree(), "view", &format!("id={id}")).is_none(), "{id}");
            assert!(ask(&tree(), "largest", &format!("id={id}")).is_none());
        }
    }

    #[test]
    fn the_size_can_be_chosen() {
        for (query, size) in [("apparent=false", 9240), ("apparent=true", 4620)] {
            let view = ask(&tree(), "view", query).unwrap();
            assert_eq!(view["dir"]["size"], size);
            assert_eq!(view["dir"]["kinds"][1], size / 4620 * 100);
        }
    }

    #[test]
    fn repeated_hard_links_weigh_nothing() {
        let mut tree = dir("/", &[("a.rs", 10)], vec![]);
        tree.push_file("b.rs", file(10).with_flag(Flag::HardLink));
        for query in ["apparent=true", "apparent=false"] {
            let view = ask(&tree, "view", query).unwrap();
            assert_eq!(view["dir"]["kinds"][1], view["dir"]["size"]);
            assert_eq!(view["dir"]["children"][1]["size"], 0);
        }
    }

    #[test]
    fn unreadable_folders_are_reported() {
        let mut tree = tree();
        tree.stats.mark_child_unreadable();
        assert_eq!(ask(&tree, "view", "").unwrap()["incomplete"], true);
    }

    #[test]
    fn large_folders_are_cut_to_the_largest_entries() {
        let mut big = Dir::new("big");
        for size in 1..=1000 {
            big.push_file(format!("f{size}"), file(size));
        }
        // Folders below the current one only have what is worth a tile.
        let tree = dir("/", &[], vec![big, dir("small", &[("s.rs", 5)], vec![])]);
        let total = 500_500;
        let view = ask(&tree, "view", "id=0&tiles=1").unwrap();
        let children = view["dir"]["children"].as_array().unwrap();
        assert_eq!(children.len(), LISTED);
        assert!(
            children
                .iter()
                .all(|child| child["size"].as_i64() > Some(800))
        );
        let listed: i64 = children.iter().filter_map(|c| c["size"].as_i64()).sum();
        assert_eq!(
            view["dir"]["rest"],
            json!({"count": 800, "size": total - listed})
        );

        // With enough tiles, everything of at least 500500 / 1000 is sent.
        let view = ask(&tree, "view", "id=0&tiles=1000").unwrap();
        assert_eq!(view["dir"]["children"].as_array().unwrap().len(), 501);
        let view = ask(&tree, "view", "tiles=1000").unwrap();
        let root = view["dir"]["children"].as_array().unwrap();
        let big = root.iter().find(|child| child["name"] == "big").unwrap();
        assert_eq!(big["children"].as_array().unwrap().len(), 501);
        assert_eq!(big["rest"]["count"], 499);
        let small = root.iter().find(|child| child["name"] == "small").unwrap();
        assert_eq!(small.get("children"), None, "too small to be opened");
    }

    #[test]
    fn a_folder_that_just_fits_the_list_is_whole() {
        let mut tree = Dir::new("/");
        for index in 0..LISTED {
            tree.push_file(format!("{index}"), file(1));
        }
        let view = ask(&tree, "view", "tiles=1").unwrap();
        assert_eq!(names(&view["dir"]["children"]).len(), LISTED);
        assert_eq!(view["dir"].get("rest"), None);
    }

    #[test]
    fn folders_open_from_a_number_of_tiles_and_down_to_a_level() {
        let sized = |size| {
            dir(
                "/",
                &[("a", 1000 - size)],
                vec![dir("b", &[("c", size)], vec![])],
            )
        };
        for (size, open) in [(OPEN_TILES * 10 - 1, false), (OPEN_TILES * 10, true)] {
            let view = ask(&sized(size), "view", "tiles=100").unwrap();
            let folder = view["dir"]["children"].as_array().unwrap().last().unwrap();
            assert_eq!(folder.get("children").is_some(), open, "{size}");
        }

        let mut nested = dir("end", &[("z", 1000)], vec![]);
        for _ in 0..LEVELS + 2 {
            nested = dir("d", &[("a", 1)], vec![nested]);
        }
        let view = ask(&nested, "view", "tiles=1000").unwrap();
        let mut folder = &view["dir"];
        let mut levels = 0;
        while let Some(children) = folder.get("children") {
            folder = children.as_array().unwrap().last().unwrap();
            levels += 1;
        }
        assert_eq!(levels, LEVELS);
    }

    #[test]
    fn a_type_can_be_wanted() {
        let mut tree = dir(
            "/",
            &[("rare.rs", 1)],
            vec![dir("d", &[("e.rs", 2)], vec![])],
        );
        for index in 0..LISTED * 2 {
            tree.push_file(format!("{index}.txt"), file(50));
        }
        let listed = |query| {
            let view = ask(&tree, "view", query).unwrap();
            let children = names(&view["dir"]["children"]).join(" ");
            (children.contains("rare.rs"), children.contains('d'))
        };
        assert_eq!(listed("tiles=1"), (false, false));
        assert_eq!(listed("tiles=1&kind=1"), (true, true));
        assert_eq!(listed("tiles=1&kind=6"), (false, false), "no such type");

        let files = ask(&tree, "largest", "kind=1").unwrap();
        assert_eq!(names(&files), ["e.rs", "rare.rs"]);
    }

    #[test]
    fn the_largest_files_are_found_at_any_level() {
        let files = ask(&tree(), "largest", "").unwrap();
        let expected = ["tool", "photo.png", "x.o", "main.rs", "notes"];
        assert_eq!(names(&files), expected);
        let expected = json!({
            "name": "main.rs", "size": 100, "mtime": 7, "kind": 1,
            "folder": "0.0.0", "below": "src/deep/er",
        });
        assert_eq!(files[3], expected);
        assert_eq!(files[0]["kind"], BINARY);

        let files = ask(&tree(), "largest", "id=0.0").unwrap();
        assert_eq!(names(&files), ["main.rs", "notes"]);
        assert_eq!(files[0]["folder"], "0.0.0");
        assert_eq!(files[0]["below"], "er");
    }

    #[test]
    fn the_largest_files_can_be_in_several_folders() {
        let mut tree = Dir::new("/");
        for part in 0..3 {
            let mut child = Dir::new(format!("p{part}"));
            for size in 0..(LISTED as i64) {
                child.push_file("f", file(size * 3 + part));
            }
            tree.push_dir(child);
        }
        let files = ask(&tree, "largest", "").unwrap();
        let sizes = files.as_array().unwrap().iter().map(|file| &file["size"]);
        let largest = LISTED as i64 * 3;
        assert!(
            sizes.eq((largest - LISTED as i64..largest)
                .rev()
                .map(Value::from)
                .collect::<Vec<_>>()
                .iter())
        );
    }

    #[test]
    fn the_root_can_be_among_programs() {
        let programs = dir("/usr/bin", &[("ls", 10)], vec![]);
        let view = ask(&programs, "view", "").unwrap();
        assert_eq!(view["dir"]["kinds"][BINARY], 10);
    }
}
