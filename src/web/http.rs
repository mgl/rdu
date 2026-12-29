//! The little of HTTP that the page needs: one GET request per connection.

use std::borrow::Cow;
use std::io::{self, BufRead, BufReader, Read, Write};

/// Longest request accepted. Those of the page are far shorter, even with the
/// headers that browsers add.
const MAX_REQUEST: u64 = 32 << 10;

/// The page only loads what rdu serves, and no other page can embed it.
const HEADERS: &str = "Cache-Control: no-store\r\n\
    Connection: close\r\n\
    Content-Security-Policy: default-src 'self'; img-src data:; frame-ancestors 'none'\r\n\
    Cross-Origin-Resource-Policy: same-origin\r\n\
    Referrer-Policy: no-referrer\r\n\
    X-Content-Type-Options: nosniff\r\n";

#[derive(Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    query: String,
    headers: Vec<(String, String)>,
}

impl Request {
    /// Reads the head of a request, or nothing if it is not one. A body is
    /// ignored, as no request has a use for it.
    pub fn read(stream: impl Read) -> io::Result<Option<Self>> {
        let mut reader = BufReader::new(stream.take(MAX_REQUEST));
        let mut first = String::new();
        reader.read_line(&mut first)?;
        let mut words = first.split_whitespace();
        let (Some(method), Some(target), Some("HTTP/1.1" | "HTTP/1.0")) =
            (words.next(), words.next(), words.next())
        else {
            return Ok(None);
        };
        let (path, query) = target.split_once('?').unwrap_or((target, ""));

        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line)?;
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            let Some((name, value)) = line.split_once(':') else {
                return Ok(None);
            };
            headers.push((name.to_lowercase(), value.trim().to_owned()));
        }
        Ok(Some(Self {
            method: method.to_owned(),
            path: path.to_owned(),
            query: query.to_owned(),
            headers,
        }))
    }

    /// Value of a header, whose name is given in lowercase.
    pub fn header(&self, name: &str) -> Option<&str> {
        let (_, value) = self.headers.iter().find(|(header, _)| header == name)?;
        Some(value)
    }

    /// Value of a parameter. Those of the page never need decoding.
    pub fn parameter(&self, name: &str) -> Option<&str> {
        self.query
            .split('&')
            .filter_map(|parameter| parameter.split_once('='))
            .find_map(|(key, value)| (key == name).then_some(value))
    }
}

pub struct Response {
    pub status: u16,
    content_type: &'static str,
    body: Cow<'static, str>,
}

impl Response {
    pub fn new(content_type: &'static str, body: impl Into<Cow<'static, str>>) -> Self {
        Self {
            status: 200,
            content_type,
            body: body.into(),
        }
    }

    pub fn error(status: u16, message: &'static str) -> Self {
        Self {
            status,
            ..Self::new("text/plain", message)
        }
    }

    pub fn write(&self, mut stream: impl Write) -> io::Result<()> {
        let Self {
            status,
            content_type,
            body,
        } = self;
        // Browsers show their own words for a status.
        write!(
            stream,
            "HTTP/1.1 {status} rdu\r\n\
             Content-Type: {content_type}; charset=utf-8\r\n\
             Content-Length: {}\r\n\
             {HEADERS}\r\n",
            body.len()
        )?;
        stream.write_all(body.as_bytes())?;
        stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Option<Request> {
        Request::read(text.as_bytes()).unwrap()
    }

    #[test]
    fn requests_are_split_into_their_parts() {
        let request =
            read("GET /a/view?id=0.1&tiles=9&id=2 HTTP/1.1\r\nHOST:  here:80 \r\nX: a:b\r\n\r\n")
                .unwrap();
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/a/view");
        assert_eq!(request.header("host"), Some("here:80"));
        assert_eq!(request.header("x"), Some("a:b"));
        assert_eq!(request.header("origin"), None);
        assert_eq!(request.parameter("id"), Some("0.1"));
        assert_eq!(request.parameter("tiles"), Some("9"));
        assert_eq!(request.parameter("kind"), None);
    }

    #[test]
    fn anything_else_is_malformed() {
        for text in [
            "",
            "GET /\r\n\r\n",
            "GET / HTTP/2\r\n\r\n",
            "\r\n\r\n",
            "GET / HTTP/1.1\r\nno colon\r\n\r\n",
        ] {
            assert!(read(text).is_none(), "{text:?}");
        }
    }

    #[test]
    fn endless_requests_are_cut() {
        let endless = Read::chain(
            &b"GET / HTTP/1.1\r\n"[..],
            io::repeat(b'a').take(MAX_REQUEST * 2),
        );
        assert!(Request::read(endless).unwrap().is_none());
    }

    #[test]
    fn responses_carry_their_length_and_the_policy() {
        let mut bytes = Vec::new();
        Response::error(404, "é").write(&mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 404 rdu\r\nContent-Type: text/plain; charset=utf-8"));
        assert!(head.contains("\r\nContent-Length: 2\r\n"));
        assert!(head.contains("\r\nContent-Security-Policy: default-src 'self';"));
        assert_eq!(body, "é");
    }
}
