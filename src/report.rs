//! JSON export and import for scanned trees.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{self, BufReader, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path};

use serde::Deserialize;
use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::tree::{Dir, Flag, MAX_DEPTH, MAX_NAME, Stats};

/// Optional fields emitted by an export.
#[derive(Debug, Clone, Copy, Default)]
pub struct Attributes {
    pub apparent_size: bool,
    pub disk_size: bool,
    pub items: bool,
    pub mtime: bool,
    pub not_regular: bool,
}

impl Attributes {
    pub const ALL: Self = Self {
        apparent_size: true,
        disk_size: true,
        items: true,
        mtime: true,
        not_regular: true,
    };

    /// Parses a `--output-attrs` list.
    pub fn parse(spec: &str) -> Result<Self, String> {
        let mut attributes = Self::default();
        for field in spec.split(',').map(str::trim).filter(|f| !f.is_empty()) {
            match field {
                "name" => {}
                "asize" => attributes.apparent_size = true,
                "dsize" => attributes.disk_size = true,
                "items" => attributes.items = true,
                "mtime" => attributes.mtime = true,
                "notreg" => attributes.not_regular = true,
                other => {
                    return Err(format!(
                        "`{other}` is not an exportable attribute \
                         (name, asize, dsize, items, mtime, notreg)"
                    ));
                }
            }
        }
        Ok(attributes)
    }
}

/// Writes the whole tree as one JSON document.
pub fn export<W: Write>(
    dir: &Dir,
    writer: &mut W,
    attributes: Attributes,
    version: &str,
    timestamp: i64,
) -> io::Result<()> {
    write!(writer, "[1,2,{{\"progname\":\"gdu\",\"progver\":")?;
    serde_json::to_writer(&mut *writer, version)?;
    writeln!(writer, ",\"timestamp\":{timestamp}}},")?;
    write_dir(dir, writer, attributes)?;
    writeln!(writer, "]")
}

fn write_dir<W: Write>(dir: &Dir, writer: &mut W, attributes: Attributes) -> io::Result<()> {
    write!(writer, "[")?;
    write_object(writer, &dir.name, &dir.stats, true, attributes)?;
    for entry in dir.entries() {
        writeln!(writer, ",")?;
        match entry.dir {
            Some(subdir) => write_dir(subdir, writer, attributes)?,
            None => write_object(writer, entry.fs_name, &entry.stats, false, attributes)?,
        }
    }
    write!(writer, "]")
}

/// Describes a file, or a directory without its contents.
fn write_object<W: Write>(
    writer: &mut W,
    name: &OsStr,
    stats: &Stats,
    is_dir: bool,
    attributes: Attributes,
) -> io::Result<()> {
    write!(writer, "{{\"name\":")?;
    write_name(writer, name)?;

    let Stats {
        size,
        usage,
        mtime,
        items,
        flag,
    } = *stats;
    // A file's zeros are left out, since an import assumes them.
    for (shown, field, value) in [
        (
            attributes.apparent_size && (is_dir || size != 0),
            "asize",
            size,
        ),
        (
            attributes.disk_size && (is_dir || usage != 0),
            "dsize",
            usage,
        ),
        (attributes.items && is_dir, "items", items),
        (attributes.mtime && mtime != 0, "mtime", mtime),
    ] {
        if shown {
            write!(writer, ",\"{field}\":{value}")?;
        }
    }

    let mark = match flag {
        Flag::Unreadable => "read_error",
        Flag::ChildUnreadable => "child_read_error",
        Flag::Empty => "empty",
        Flag::HardLink => "hlnkc",
        Flag::NotRegular if attributes.not_regular => "notreg",
        Flag::NotRegular | Flag::Ok => return write!(writer, "}}"),
    };
    write!(writer, ",\"{mark}\":true}}")
}

fn write_name<W: Write>(writer: &mut W, name: &OsStr) -> io::Result<()> {
    let display = name.to_string_lossy();
    serde_json::to_writer(&mut *writer, display.as_ref())?;

    if name.to_str().is_none() {
        write!(writer, ",\"name_bytes\":[")?;
        for (index, byte) in name.as_bytes().iter().enumerate() {
            if index > 0 {
                write!(writer, ",")?;
            }
            write!(writer, "{byte}")?;
        }
        write!(writer, "]")?;
    }

    Ok(())
}

/// Reads a tree back from an exported document.
pub fn import<R: Read>(reader: R) -> io::Result<Dir> {
    let mut deserializer = serde_json::Deserializer::from_reader(BufReader::new(reader));
    // [`Element`] enforces a limit suited to directory trees instead.
    deserializer.disable_recursion_limit();
    let tree = deserializer.deserialize_seq(Envelope)?;
    deserializer.end()?;
    Ok(tree)
}

/// The top level: two version numbers, a description, and the tree.
struct Envelope;

impl<'de> Visitor<'de> for Envelope {
    type Value = Dir;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a four-element report envelope at the top level")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Dir, A::Error> {
        for index in 0..3 {
            items
                .next_element::<IgnoredAny>()?
                .ok_or_else(|| Error::invalid_length(index, &self))?;
        }
        let tree = items
            .next_element_seed(Element { depth: 0 })?
            .ok_or_else(|| Error::invalid_length(3, &self))?;
        while items.next_element::<IgnoredAny>()?.is_some() {}
        match tree {
            Node::Dir(dir) => Ok(dir),
            Node::Object(_) => Err(Error::custom(
                "the fourth envelope element is not a directory array",
            )),
        }
    }
}

/// An object of the report, describing a file or the directory that contains it.
#[derive(Deserialize)]
struct Object {
    name: String,
    /// Exact name, when it is not valid UTF-8.
    name_bytes: Option<Vec<u8>>,
    #[serde(default)]
    asize: i64,
    #[serde(default)]
    dsize: i64,
    #[serde(default)]
    items: i64,
    #[serde(default)]
    mtime: i64,
    #[serde(default)]
    notreg: bool,
    #[serde(default)]
    hlnkc: bool,
    #[serde(default)]
    read_error: bool,
    #[serde(default)]
    child_read_error: bool,
    #[serde(default)]
    empty: bool,
}

impl Object {
    fn file_name(&self) -> Result<OsString, &'static str> {
        let Some(bytes) = &self.name_bytes else {
            return Ok(OsString::from(&self.name));
        };
        let name = OsString::from_vec(bytes.clone());
        if name.to_string_lossy() != self.name {
            return Err("report fields `name` and `name_bytes` disagree");
        }
        Ok(name)
    }

    fn file_stats(&self) -> Stats {
        let flag = if self.hlnkc {
            Flag::HardLink
        } else if self.notreg {
            Flag::NotRegular
        } else {
            Flag::Ok
        };
        Stats::file(self.asize, self.dsize, self.mtime).with_flag(flag)
    }

    /// Restores what a directory's entries do not tell.
    fn complete(&self, stats: &mut Stats) {
        stats.items = stats.items.max(self.items);
        stats.size = stats.size.max(self.asize);
        stats.usage = stats.usage.max(self.dsize);
        stats.mtime = stats.mtime.max(self.mtime);
        if self.read_error {
            stats.flag = Flag::Unreadable;
        } else if self.child_read_error {
            stats.flag = Flag::ChildUnreadable;
        } else if self.empty {
            stats.flag = Flag::Empty;
        }
    }
}

enum Node {
    Dir(Dir),
    Object(Object),
}

/// Reads one element of a directory array: an object, or a subdirectory.
struct Element {
    /// Number of directories around it.
    depth: usize,
}

impl<'de> DeserializeSeed<'de> for Element {
    type Value = Node;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Node, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Element {
    type Value = Node;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a file object or a directory array")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Node, A::Error> {
        let object = Object::deserialize(MapAccessDeserializer::new(map))?;
        for (field, value) in [
            ("asize", object.asize),
            ("dsize", object.dsize),
            ("items", object.items),
        ] {
            if value < 0 {
                return Err(Error::custom(format_args!(
                    "report field `{field}` must not be negative"
                )));
            }
        }
        Ok(Node::Object(object))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Node, A::Error> {
        let depth = self.depth + 1;
        if depth > MAX_DEPTH {
            return Err(Error::custom(format_args!(
                "the report nests more than {MAX_DEPTH} directories"
            )));
        }
        let Some(Node::Object(header)) = items.next_element_seed(Element { depth })? else {
            return Err(Error::custom(
                "a directory array starts with its own description",
            ));
        };

        let mut dir = Dir::new(header.file_name().map_err(Error::custom)?);
        while let Some(node) = items.next_element_seed(Element { depth })? {
            match node {
                Node::Dir(child) => {
                    check_child(&dir, &child.name, &child.stats).map_err(Error::custom)?;
                    dir.push_dir(child);
                }
                Node::Object(file) => {
                    let name = file.file_name().map_err(Error::custom)?;
                    let stats = file.file_stats();
                    check_child(&dir, &name, &stats).map_err(Error::custom)?;
                    dir.push_file(name, stats);
                }
            }
        }
        header.complete(&mut dir.stats);
        Ok(Node::Dir(dir))
    }
}

/// Rejects a name that would lead outside `dir`, and totals that overflow.
fn check_child(dir: &Dir, name: &OsStr, stats: &Stats) -> Result<(), String> {
    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(Component::Normal(part)) if part == name)
        || components.next().is_some()
    {
        return Err(
            "an imported child name must be exactly one normal relative path component".into(),
        );
    }
    if name.len() > MAX_NAME {
        return Err(format!("an imported name is longer than {MAX_NAME} bytes"));
    }

    let (size, usage) = match stats.flag {
        Flag::HardLink => (0, 0),
        _ => (stats.size, stats.usage),
    };
    for (field, total, value) in [
        ("items", dir.stats.items, stats.items),
        ("asize", dir.stats.size, size),
        ("dsize", dir.stats.usage, usage),
    ] {
        if total.checked_add(value).is_none() {
            return Err(format!("report field `{field}` overflows the tree total"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn sample() -> Dir {
        let mut root = Dir::new("/tmp/sample");
        root.push_file("plain.txt", Stats::file(4096, 4096, 1_700_000_000));
        root.push_file(
            "link",
            Stats::file(12, 0, 1_700_000_100).with_flag(Flag::NotRegular),
        );
        root.push_file(
            "copy",
            Stats::file(0, 0, 1_700_000_200).with_flag(Flag::HardLink),
        );

        let mut sub = Dir::new("sub");
        sub.push_file("deep.bin", Stats::file(8192, 8192, 1_700_000_300));
        sub.finish(1);
        root.push_dir(sub);
        root.finish(4);
        root
    }

    fn round_trip(dir: &Dir, attributes: Attributes) -> Dir {
        let mut buffer = Vec::new();
        export(dir, &mut buffer, attributes, "test", 1_700_000_000).unwrap();
        import(buffer.as_slice()).unwrap()
    }

    #[test]
    fn a_tree_survives_export_and_import_unchanged() {
        let original = sample();
        let restored = round_trip(&original, Attributes::ALL);

        assert_eq!(restored.name, original.name);
        assert_eq!(restored.stats.size, original.stats.size);
        assert_eq!(restored.stats.usage, original.stats.usage);
        assert_eq!(restored.stats.items, original.stats.items);
        assert_eq!(restored.stats.mtime, original.stats.mtime);

        let names: Vec<_> = restored.entries().map(|e| e.name).collect();
        assert!(names.iter().any(|name| name == "plain.txt"));
        assert!(names.iter().any(|name| name == "sub"));

        let sub = restored
            .entries()
            .find(|e| e.name == "sub")
            .and_then(|e| e.dir)
            .expect("sub survived as a directory");
        assert_eq!(sub.entries().count(), 1);
    }

    #[test]
    fn empty_directory_size_survives_export_and_import() {
        let mut root = Dir::new("/tmp/sample");
        let mut empty = Dir::new("empty");
        empty.finish(0);
        root.push_dir(empty);
        root.finish(1);

        let restored = round_trip(&root, Attributes::ALL);
        let empty = restored
            .entries()
            .find(|entry| entry.name == "empty")
            .and_then(|entry| entry.dir)
            .expect("empty directory survived");

        assert_eq!(empty.stats.size, crate::tree::EMPTY_DIR_SIZE);
        assert_eq!(empty.stats.flag, Flag::Empty);
        assert_eq!(restored.stats.size, root.stats.size);
    }

    #[test]
    fn flags_survive_the_round_trip() {
        let restored = round_trip(&sample(), Attributes::ALL);
        let flag_of = |name: &str| {
            restored
                .entries()
                .find(|e| e.name == name)
                .expect("entry present")
                .stats
                .flag
        };

        assert_eq!(flag_of("link"), Flag::NotRegular);
        assert_eq!(flag_of("copy"), Flag::HardLink);
        assert_eq!(flag_of("plain.txt"), Flag::Ok);
    }

    #[test]
    fn incomplete_scan_state_survives_the_round_trip() {
        let mut original = sample();
        original.stats.flag = Flag::ChildUnreadable;

        let restored = round_trip(&original, Attributes::ALL);
        assert_eq!(restored.stats.flag, Flag::ChildUnreadable);
    }

    #[test]
    fn the_report_has_the_expected_envelope() {
        let mut buffer = Vec::new();
        export(&sample(), &mut buffer, Attributes::ALL, "9.9", 42).unwrap();
        let document: Value = serde_json::from_slice(&buffer).unwrap();

        let envelope = document.as_array().unwrap();
        assert_eq!(envelope[0], 1);
        assert_eq!(envelope[1], 2);
        assert_eq!(envelope[2]["progname"], "gdu");
        assert_eq!(envelope[2]["progver"], "9.9");
        assert_eq!(envelope[2]["timestamp"], 42);
        assert!(envelope[3].is_array());
    }

    #[test]
    fn selected_attributes_drop_the_rest() {
        let attributes = Attributes::parse("name,asize").unwrap();
        let mut buffer = Vec::new();
        export(&sample(), &mut buffer, attributes, "t", 0).unwrap();
        let text = String::from_utf8(buffer).unwrap();

        assert!(text.contains("\"asize\""));
        assert!(!text.contains("\"dsize\""));
        assert!(!text.contains("\"mtime\""));
        assert!(!text.contains("\"items\""));

        assert!(Attributes::parse("nope").is_err());
    }

    #[test]
    fn objects_omit_zeros_only_for_files_and_marks_only_on_request() {
        let mut root = Dir::new("root");
        root.push_file("fifo", Stats::file(0, 0, 0).with_flag(Flag::NotRegular));
        let text = |attributes| {
            let mut buffer = Vec::new();
            write_dir(&root, &mut buffer, attributes).unwrap();
            String::from_utf8(buffer).unwrap()
        };
        assert_eq!(
            text(Attributes::ALL),
            "[{\"name\":\"root\",\"asize\":0,\"dsize\":0,\"items\":2},\n\
             {\"name\":\"fifo\",\"notreg\":true}]"
        );
        assert_eq!(
            text(Attributes::default()),
            "[{\"name\":\"root\"},\n{\"name\":\"fifo\"}]"
        );
    }

    #[test]
    fn repeated_hard_links_do_not_overflow_the_totals() {
        let document = br#"[1,2,{},[{"name":"/root"},{"name":"a","asize":9223372036854775807},{"name":"b","asize":1,"hlnkc":true}]]"#;
        assert!(import(document.as_slice()).is_ok());
    }

    #[test]
    fn names_too_long_for_a_tree_are_rejected() {
        for (length, accepted) in [(MAX_NAME, true), (MAX_NAME + 1, false)] {
            let name = "x".repeat(length);
            let document = format!(r#"[1,2,{{}},[{{"name":"/"}},{{"name":"{name}"}}]]"#);
            assert_eq!(import(document.as_bytes()).is_ok(), accepted);
        }
    }

    #[test]
    fn unexpected_elements_are_described() {
        for (document, expected) in [
            ("{}", "expected a four-element report envelope"),
            ("[1,2,{},7]", "expected a file object or a directory array"),
            ("[1,2,{},{\"name\":\"x\"}]", "not a directory array"),
            ("[1,2,{},[[]]]", "starts with its own description"),
        ] {
            let error = import(document.as_bytes()).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn names_needing_escapes_survive() {
        let mut dir = Dir::new("/tmp/od\"d");
        dir.push_file("new\nline\t\"quoted\"", Stats::file(10, 10, 5));
        dir.finish(1);

        let restored = round_trip(&dir, Attributes::ALL);
        assert_eq!(&*restored.name, "/tmp/od\"d");
        assert_eq!(
            restored.entries().next().unwrap().name,
            "new\nline\t\"quoted\""
        );
    }

    #[test]
    fn non_utf8_names_survive_export_and_import() {
        let mut dir = Dir::new("/tmp/root");
        let raw = OsStr::from_bytes(b"bad\xff");
        dir.push_file(raw, Stats::file(10, 10, 5));
        dir.finish(1);

        let mut buffer = Vec::new();
        export(&dir, &mut buffer, Attributes::ALL, "test", 0).unwrap();
        assert!(
            String::from_utf8(buffer.clone())
                .unwrap()
                .contains("\"name_bytes\":[98,97,100,255]"),
            "raw bytes are present in the report"
        );

        let restored = import(buffer.as_slice()).unwrap();
        let entry = restored.entries().next().unwrap();
        assert_eq!(entry.fs_name.as_bytes(), b"bad\xff");
    }

    /// Runs on a stack like the one `main` provides.
    fn with_tree_stack(test: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(crate::TREE_STACK)
            .spawn(test)
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn deep_trees_survive_up_to_the_depth_limit() {
        with_tree_stack(|| {
            let nested = |levels: usize| {
                let mut dir = Dir::new("d");
                dir.push_file("[\"{\\", Stats::file(1, 1, 1));
                for _ in 1..levels {
                    let mut parent = Dir::new("d");
                    parent.push_dir(dir);
                    dir = parent;
                }
                let mut buffer = Vec::new();
                export(&dir, &mut buffer, Attributes::ALL, "t", 0).unwrap();
                (dir.stats.items, import(buffer.as_slice()))
            };
            // ThreadSanitizer records calls in a fixed-size stack that this much
            // recursion overflows. Every other test run covers the real limit.
            let deepest = if cfg!(tsan) { MAX_DEPTH / 8 } else { MAX_DEPTH };
            let (items, restored) = nested(deepest);
            assert_eq!(restored.unwrap().stats.items, items);
            if cfg!(tsan) {
                return;
            }
            let Err(error) = nested(MAX_DEPTH + 10).1 else {
                panic!("the report is too deep");
            };
            assert!(error.to_string().contains("nests more than"), "{error}");
        });
    }

    #[test]
    fn malformed_documents_are_rejected_rather_than_panicking() {
        assert!(import(b"not json".as_slice()).is_err());
        assert!(import(b"[1,2]".as_slice()).is_err());
        assert!(import(b"[1,2,{},{}]".as_slice()).is_err());
        assert!(import(b"[1,2,{},[]]".as_slice()).is_err());
    }

    #[test]
    fn malformed_field_types_are_rejected_and_false_flags_are_ignored() {
        let false_flags =
            br#"[1,2,{},[{"name":"/root","read_error":false},{"name":"x","asize":10,"dsize":10,"hlnkc":false,"notreg":false}]]"#;
        let restored = import(false_flags.as_slice()).unwrap();
        let entry = restored.entries().next().unwrap();
        assert_eq!(entry.stats.flag, Flag::Ok);
        assert_eq!(restored.stats.size, 10);
        assert_eq!(restored.stats.flag, Flag::Ok);

        let bad_number = br#"[1,2,{},[{"name":"/root"},{"name":"x","asize":"10"}]]"#;
        assert!(import(bad_number.as_slice()).is_err());

        let negative_size = br#"[1,2,{},[{"name":"/root"},{"name":"x","dsize":-1}]]"#;
        assert!(import(negative_size.as_slice()).is_err());

        let bad_flag = br#"[1,2,{},[{"name":"/root","read_error":"yes"}]]"#;
        assert!(import(bad_flag.as_slice()).is_err());
    }

    #[test]
    fn overflowing_tree_totals_are_rejected() {
        let document = br#"[1,2,{},[{"name":"/root"},{"name":"a","asize":9223372036854775807},{"name":"b","asize":1}]]"#;
        let error = import(document.as_slice()).expect_err("the total exceeds i64");

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("`asize` overflows"));
    }

    #[test]
    fn imported_children_must_be_single_normal_relative_components() {
        for name in [
            "",
            ".",
            "..",
            "/absolute",
            "a/b",
            "a/../b",
            "./a",
            "a/",
            "a//b",
        ] {
            let document = format!(
                "[1,2,{{}},[{{\"name\":\"/root\"}},{{\"name\":{}}}]]",
                serde_json::to_string(name).unwrap()
            );
            assert!(import(document.as_bytes()).is_err(), "accepted {name:?}");
        }

        let nested = b"[1,2,{},[{\"name\":\"/root\"},[{\"name\":\"../outside\"}]]]";
        assert!(import(nested.as_slice()).is_err());

        let valid = b"[1,2,{},[{\"name\":\"/root\"},{\"name\":\"normal\"}]]";
        assert!(import(valid.as_slice()).is_ok());
    }
}
