//! The web view: a read-only page served to a browser on this machine.
//!
//! Any web site open in that browser can send requests here, and other users of
//! the machine can connect. So the server listens on the loopback interface only,
//! every address contains a random token, and requests that name another host or
//! come from another site are refused. Nothing here changes a file.

mod http;
mod view;

use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::tree::Dir;
use http::{Request, Response};
use view::Explorer;

/// How long a browser may take to send a request, or to read an answer.
const TIMEOUT: Duration = Duration::from_secs(10);

/// What the command line chose for the page.
pub struct Settings {
    /// Report apparent size rather than disk usage at first.
    pub apparent: bool,
    /// Use decimal prefixes.
    pub si: bool,
}

/// Serves `tree` until the process is interrupted.
pub fn run(tree: &Dir, settings: &Settings) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let site = Site {
        explorer: Explorer::new(tree, settings),
        // Windows forwards this name, not 127.0.0.1, to every kind of WSL.
        host: format!("localhost:{}", listener.local_addr()?.port()),
        token: token()?,
    };
    let url = format!("http://{}/{}/", site.host, site.token);
    let mut stdout = io::stdout();
    writeln!(stdout, "Showing the scan at {url}\nPress Ctrl-C to stop.")?;
    stdout.flush()?;
    open_browser(&url);

    // Browsers open connections before they need them, so one at a time would
    // leave a request waiting behind a silent connection.
    std::thread::scope(|scope| {
        for stream in listener.incoming().flatten() {
            // Failing to start a thread only drops this connection.
            let _ = std::thread::Builder::new().spawn_scoped(scope, || {
                // The browser went away, which is its right.
                let _ = site.serve(stream);
            });
        }
    });
    Ok(())
}

/// A secret of 128 bits, in hexadecimal.
fn token() -> io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

struct Site<'a> {
    explorer: Explorer<'a>,
    host: String,
    token: String,
}

impl Site<'_> {
    fn serve(&self, stream: TcpStream) -> io::Result<()> {
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let response = match Request::read(&stream)? {
            Some(request) => self.answer(&request),
            None => Response::error(400, "malformed request"),
        };
        response.write(&stream)
    }

    fn answer(&self, request: &Request) -> Response {
        // Another name for this address means that a site had its own name
        // resolve to it, to pass for this one.
        let origin = format!("http://{}", self.host);
        if request.header("host") != Some(&self.host)
            || request.header("origin").is_some_and(|from| from != origin)
        {
            return Response::error(403, "wrong host or origin");
        }
        let Some(page) = request
            .path
            .strip_prefix('/')
            .and_then(|path| path.strip_prefix(&*self.token))
            .and_then(|path| path.strip_prefix('/'))
        else {
            return Response::error(403, "open the address printed by rdu");
        };
        if request.method != "GET" {
            return Response::error(405, "the web view is read-only");
        }
        match page {
            "" => Response::new("text/html", include_str!("web/page.html")),
            "style.css" => Response::new("text/css", include_str!("web/style.css")),
            "app.js" => Response::new("text/javascript", include_str!("web/app.js")),
            "view" => json(self.explorer.view(request)),
            "largest" => json(self.explorer.largest(request)),
            _ => Response::error(404, "no such page"),
        }
    }
}

fn json(answer: Option<impl serde::Serialize>) -> Response {
    match answer.map(|answer| serde_json::to_string(&answer)) {
        Some(Ok(body)) => Response::new("application/json", body),
        _ => Response::error(400, "no such folder"),
    }
}

/// Opens the page in a browser, if there is one. The address is printed anyway.
fn open_browser(url: &str) {
    let version = std::fs::read_to_string("/proc/version").unwrap_or_default();
    let chosen = std::env::var("BROWSER").ok();
    for program in browsers(chosen.as_deref(), &version) {
        let started = Command::new(program)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Ctrl-C stops rdu, not a browser that it was the first to open.
            .process_group(0)
            .spawn();
        if started.is_ok() {
            return;
        }
    }
}

/// Commands that open a page, by preference. `version` describes the kernel.
/// `BROWSER` can hold more than a command, so the others remain a fallback.
fn browsers<'a>(chosen: Option<&'a str>, version: &str) -> Vec<&'a str> {
    let mut programs: Vec<_> = chosen.into_iter().filter(|name| !name.is_empty()).collect();
    if version.to_lowercase().contains("microsoft") {
        // Under WSL, the browser is on Windows.
        programs.extend(["explorer.exe", "/mnt/c/Windows/explorer.exe"]);
    }
    programs.push("xdg-open");
    programs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::Stats;

    const HOST: &str = "Host: localhost:7000\r\n";

    fn status(request: &str) -> u16 {
        let mut tree = Dir::new("/data");
        tree.push_file("a.zip", Stats::file(10, 4096, 0));
        let settings = Settings {
            apparent: false,
            si: false,
        };
        let site = Site {
            explorer: Explorer::new(&tree, &settings),
            host: "localhost:7000".into(),
            token: "secret".into(),
        };
        let request = Request::read(format!("{request}\r\n").as_bytes()).unwrap();
        site.answer(&request.unwrap()).status
    }

    #[test]
    fn every_page_is_served_with_the_token() {
        for page in ["", "style.css", "app.js", "view", "largest", "view?id="] {
            let request = format!("GET /secret/{page} HTTP/1.1\r\n{HOST}");
            assert_eq!(status(&request), 200, "{page}");
        }
        assert_eq!(status(&format!("GET /secret/x HTTP/1.1\r\n{HOST}")), 404);
        for id in ["7", "x", "0."] {
            let request = format!("GET /secret/view?id={id} HTTP/1.1\r\n{HOST}");
            assert_eq!(status(&request), 400, "{id}");
        }
    }

    #[test]
    fn requests_without_the_token_are_refused() {
        for path in ["/", "/view", "/secre/", "/secret", "/secretview", "secret/"] {
            let request = format!("GET {path} HTTP/1.1\r\n{HOST}");
            assert_eq!(status(&request), 403, "{path}");
        }
    }

    #[test]
    fn other_hosts_and_origins_are_refused() {
        let get = "GET /secret/ HTTP/1.1\r\n";
        assert_eq!(status(get), 403, "no host");
        assert_eq!(status(&format!("{get}Host: evil.example:7000\r\n")), 403);
        let origin = |from: &str| status(&format!("{get}{HOST}Origin: {from}\r\n"));
        assert_eq!(origin("http://localhost:7000"), 200);
        assert_eq!(origin("https://evil.example"), 403);
        assert_eq!(origin("null"), 403);
    }

    #[test]
    fn only_reading_is_possible() {
        for method in ["POST", "DELETE", "PUT", "OPTIONS"] {
            let request = format!("{method} /secret/view HTTP/1.1\r\n{HOST}");
            assert_eq!(status(&request), 405, "{method}");
        }
    }

    #[test]
    fn tokens_are_long_and_never_repeat() {
        let first = token().unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first, token().unwrap());
    }

    #[test]
    fn wsl_opens_the_browser_of_windows() {
        let wsl = "Linux version 6.6.87.2-microsoft-standard-WSL2";
        assert_eq!(browsers(None, wsl)[0], "explorer.exe");
        assert_eq!(browsers(None, "Linux version 7.0"), ["xdg-open"]);
        assert_eq!(browsers(Some(""), "Linux version 7.0"), ["xdg-open"]);
        assert_eq!(
            browsers(Some("firefox"), wsl)[..2],
            ["firefox", "explorer.exe"]
        );
    }
}
