//! End-to-end tests of the `rdu` binary.
//!
//! Expectations cover files and relations between runs rather than directory
//! totals, so they do not depend on how the filesystem sizes directories.

#![allow(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions may panic too"
)]

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

fn rdu(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rdu"))
        .args(args)
        .output()
        .unwrap()
}

fn stdout(args: &[&str]) -> String {
    let output = rdu(args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn write(path: impl AsRef<Path>, size: usize) {
    let path = path.as_ref();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![0; size]).unwrap();
}

/// `a/big.rs` 5000 B, `.hidden/mid.txt` 700 B, `a/b/small.txt` 100 B.
fn fixture() -> TempDir {
    let root = TempDir::new().unwrap();
    write(root.path().join("a/big.rs"), 5000);
    write(root.path().join(".hidden/mid.txt"), 700);
    write(root.path().join("a/b/small.txt"), 100);
    root
}

/// Lists the files counted with `extra` options as `(size, relative path)`.
fn files(root: &Path, extra: &[&str]) -> Vec<(String, String)> {
    let path = root.to_str().unwrap();
    let mut args = vec!["-n", "-a", "--top", "100"];
    args.extend(extra);
    args.push(path);
    stdout(&args)
        .lines()
        .map(|line| {
            let (size, name) = line.split_once(path).unwrap();
            (size.trim().to_owned(), name[1..].to_owned())
        })
        .collect()
}

fn names(root: &Path, extra: &[&str]) -> Vec<String> {
    files(root, extra)
        .into_iter()
        .map(|(_, name)| name)
        .collect()
}

#[test]
fn files_are_listed_largest_first_and_can_be_reversed() {
    let root = fixture();
    let mut expected = vec!["a/big.rs", ".hidden/mid.txt", "a/b/small.txt"];
    assert_eq!(names(root.path(), &[]), expected);
    expected.reverse();
    assert_eq!(names(root.path(), &["--reverse-sort"]), expected);
}

#[test]
fn units_follow_the_selected_format() {
    let root = fixture();
    for (option, expected) in [
        ("--no-prefix", "5000"),
        ("--si", "5.0 kB"),
        ("-k", "4.9 KiB"),
    ] {
        assert_eq!(files(root.path(), &[option])[0].0, expected, "{option}");
    }
}

#[test]
fn filters_select_the_counted_files() {
    let root = fixture();
    let all = 3;
    for (options, expected) in [
        (&["-T", "rs"][..], &["a/big.rs"][..]),
        (&["-E", "txt"], &["a/big.rs"]),
        (&["-H"], &["a/big.rs", "a/b/small.txt"]),
        (&["-i", "a"], &[".hidden/mid.txt"]),
        (&["-I", ".*/a/b"], &["a/big.rs", ".hidden/mid.txt"]),
        (&["--min-age", "1d"], &[]),
        (&["--until", "2001-01-01"], &[]),
    ] {
        assert_eq!(names(root.path(), options), expected, "{options:?}");
    }
    for options in [["--max-age", "1d"], ["--since", "2001-01-01"]] {
        assert_eq!(names(root.path(), &options).len(), all, "{options:?}");
    }
}

#[test]
fn patterns_are_read_from_a_file() {
    let root = fixture();
    let patterns = TempDir::new().unwrap();
    let file = patterns.path().join("ignore");
    fs::write(&file, "  .*/a  \n\n.*/unused\n").unwrap();
    assert_eq!(
        names(root.path(), &["-X", file.to_str().unwrap()]),
        [".hidden/mid.txt"]
    );
}

#[test]
fn a_hard_link_adds_nothing_to_the_total() {
    let (single, linked) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    for root in [&single, &linked] {
        write(root.path().join("dir/file"), 1 << 20);
    }
    fs::hard_link(
        linked.path().join("dir/file"),
        linked.path().join("dir/link"),
    )
    .unwrap();

    let total = |root: &TempDir, workers: &str| -> u64 {
        let path = root.path().to_str().unwrap();
        stdout(&["-n", "-s", "--no-prefix", "-m", workers, path])
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    let expected = total(&single, "1");
    assert!(expected >= 1 << 20, "{expected}");
    assert_eq!(total(&linked, "1"), expected);
    assert_eq!(total(&linked, "8"), expected);
}

#[test]
fn worker_counts_do_not_change_the_result() {
    let root = TempDir::new().unwrap();
    for index in 0..600 {
        let file = format!("dir{}/file{index}", index % 40);
        write(root.path().join(file), index);
    }
    let path = root.path().to_str().unwrap();
    let sequential = stdout(&["-n", "--depth", "3", "--sequential", path]);
    assert_eq!(sequential.lines().count(), 641);
    assert_eq!(stdout(&["-n", "--depth", "3", path]), sequential);
}

#[test]
fn worker_counts_do_not_change_which_equal_files_are_listed() {
    let root = TempDir::new().unwrap();
    for index in 0..300 {
        write(root.path().join(format!("file{index}")), 1);
    }
    let path = root.path().to_str().unwrap();
    let sequential = stdout(&["-n", "--top", "9", "--sequential", path]);
    assert_eq!(stdout(&["-n", "--top", "9", path]), sequential);
}

#[test]
fn a_report_round_trips_through_a_file_and_stdin() {
    let root = fixture();
    let path = root.path().to_str().unwrap();
    let saved = TempDir::new().unwrap();
    let report = saved.path().join("report.json");
    let report = report.to_str().unwrap();
    let scanned = stdout(&["-n", "--depth", "9", path]);

    assert_eq!(stdout(&["-o", report, path]), "");
    assert_eq!(stdout(&["-n", "--depth", "9", "-f", report]), scanned);

    let mut child = Command::new(env!("CARGO_BIN_EXE_rdu"))
        .args(["-n", "--depth", "9", "-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdout(&["-o", "-", path]).as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), scanned);
}

#[test]
fn exported_attributes_can_be_restricted() {
    let root = fixture();
    let path = root.path().to_str().unwrap();
    let full = stdout(&["-o", "-", path]);
    assert!(full.contains("\"dsize\"") && full.contains("\"mtime\""));
    let restricted = stdout(&["-o", "-", "--output-attrs", "name,asize", path]);
    assert!(restricted.contains("\"asize\":5000"), "{restricted}");
    assert!(!restricted.contains("\"dsize\"") && !restricted.contains("\"mtime\""));
}

#[test]
fn failures_are_reported_on_stderr_with_a_failure_status() {
    let root = fixture();
    let missing = root.path().join("missing");
    let missing = missing.to_str().unwrap();
    for args in [
        &["-n", missing][..],
        &["-n", "-f", missing],
        &["-n", "-I", "(", root.path().to_str().unwrap()],
    ] {
        let output = rdu(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(output.stderr.starts_with(b"rdu: "), "{args:?}");
    }
    let path = root.path().to_str().unwrap();
    for args in [
        &["-n", missing][..],
        &["-n", "-f", missing],
        &["-n", "-X", missing, path],
        &["-o", &format!("{missing}/report"), path],
    ] {
        let error = String::from_utf8(rdu(args).stderr).unwrap();
        assert!(error.contains(missing), "{args:?}: {error}");
    }
    assert_eq!(rdu(&["--no-such-option"]).status.code(), Some(2));
}

#[test]
fn a_closed_pipe_is_not_an_error() {
    let root = TempDir::new().unwrap();
    for index in 0..3000 {
        fs::write(root.path().join(format!("file{index}")), "").unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_rdu"))
        .args(["-n", "--depth", "1", root.path().to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
}

/// Sends a request to the web view and returns the whole answer.
fn request(address: &str, head: &str) -> String {
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    write!(stream, "{head}\r\n\r\n").unwrap();
    std::io::read_to_string(stream).unwrap()
}

#[test]
fn the_web_view_opens_a_browser_and_answers_it() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;

    let root = fixture();
    let tools = TempDir::new().unwrap();
    let browser = tools.path().join("browser");
    let opened = tools.path().join("opened");
    // Writes the address, then its own process and process group.
    let script = format!(
        "#!/bin/sh\nread -r _ _ _ _ group _ </proc/$$/stat\n\
         echo \"$1 $$ $group\" >{0}.new\nmv {0}.new {0}\n",
        opened.display()
    );
    fs::write(&browser, script).unwrap();
    fs::set_permissions(&browser, fs::Permissions::from_mode(0o755)).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_rdu"))
        .args(["--web", "-a"])
        .arg(root.path())
        .env("BROWSER", &browser)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let url = line.trim().rsplit(' ').next().unwrap().to_owned();
    let (host, path) = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('/'))
        .unwrap();
    let address = host.replace("localhost", "127.0.0.1");

    // A silent connection must not hold up the others.
    let silent = std::net::TcpStream::connect(&address).unwrap();
    let page = request(&address, &format!("GET /{path} HTTP/1.1\r\nHost: {host}"));
    let view = request(
        &address,
        &format!("GET /{path}view HTTP/1.1\r\nHost: {host}"),
    );
    let stranger = request(&address, &format!("GET /view HTTP/1.1\r\nHost: {host}"));
    let malformed = request(&address, "hello");
    drop(silent);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !opened.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    child.kill().unwrap();
    child.wait().unwrap();

    assert!(page.starts_with("HTTP/1.1 200") && page.contains("<!doctype html>"));
    assert!(
        view.contains("\"big.rs\"") && view.contains("\"apparent\":true"),
        "{view}"
    );
    assert!(stranger.starts_with("HTTP/1.1 403"), "{stranger}");
    assert!(malformed.starts_with("HTTP/1.1 400"), "{malformed}");
    let opened = fs::read_to_string(opened).unwrap();
    let [address, process, group] = opened.split_whitespace().collect::<Vec<_>>()[..] else {
        panic!("{opened}");
    };
    assert_eq!(address, url);
    assert_eq!(process, group, "Ctrl-C would stop the browser too");
}
