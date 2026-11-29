//! Small, read-only start pages loaded over HTTP by the same Surf session as any URL.
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct StartServer {
    address: SocketAddr,
    closing: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl StartServer {
    pub fn new() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let closing = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&closing);
        let worker = thread::Builder::new()
            .name("surfer-start-page".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if done.load(Ordering::Relaxed) {
                        break;
                    }
                    match stream {
                        Ok(stream) => {
                            let _ = respond(stream, address);
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self {
            address,
            closing,
            worker: Some(worker),
        })
    }

    pub fn url(&self) -> String {
        format!("http://{}/", self.address)
    }
}

impl Drop for StartServer {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Relaxed);
        // Wake accept even when the start page has never been opened.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(300));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

const GUIDE: &str = "<h1>Browser guide</h1>
<p>Surfer displays documents loaded by Surf, a browser engine written in Rust.</p>
<h2>Navigation</h2>
<p>Press Ctrl+L to select the address bar. Enter a web address and press Enter. Use the toolbar arrows to move through your history.</p>
<h2>Find in page</h2>
<p>Press Ctrl+F and type a word or phrase. Enter moves to the next match and Shift+Enter moves back. Escape closes Find.</p>
<h2>Page zoom</h2>
<p>Press Ctrl and the plus or minus key to change the size of the page in this tab. Ctrl+0 restores 100%.</p>
<h2>Forms</h2>
<p>Try the form on the start page to find a site in the reading list.</p>
<p><a href='/'>Return to the start page</a></p>";

const SITES: &[(&str, &str, &str)] = &[
    (
        "Browser guide",
        "/guide",
        "Navigation and keyboard shortcuts",
    ),
    (
        "Example Domain",
        "https://example.org/",
        "A small public HTML page",
    ),
    (
        "IANA reserved domains",
        "https://www.iana.org/domains/reserved",
        "Reference for example domain names",
    ),
    (
        "The Rust Book",
        "https://doc.rust-lang.org/book/",
        "The Rust language handbook",
    ),
];

fn site_list(search: &str) -> String {
    let search = search.trim().to_lowercase();
    let mut list = String::new();
    for (name, url, description) in SITES {
        if format!("{name} {description}")
            .to_lowercase()
            .contains(&search)
        {
            list.push_str(&format!(
                "<li><a href='{url}'>{name}</a> — {description}</li>"
            ));
        }
    }
    if list.is_empty() {
        "<p>No matching pages.</p>".into()
    } else {
        format!("<ul>{list}</ul>")
    }
}

fn search_term(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(n) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|s| u8::from_str_radix(s, 16).ok())
        {
            out.push(n);
            i += 3;
        } else {
            out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn document(target: &str) -> (&'static str, &'static str, String) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    match path {
        "/" => (
            "200 OK",
            "Start page",
            format!(
                "<h1>Start page</h1><p>Enter a web address above, or open a page from the reading list.</p><h2>Reading list</h2>{}<h2>Find a page in the list</h2><form action='/find' method='get'><label for='query'>Search the reading list</label><input id='query' name='q' type='text'><button type='submit'>Search</button></form>",
                site_list("")
            ),
        ),
        "/guide" => ("200 OK", "Browser guide", GUIDE.into()),
        "/find" => {
            let term = query
                .split('&')
                .find_map(|p| p.strip_prefix("q="))
                .unwrap_or("");
            (
                "200 OK",
                "Search results",
                format!(
                    "<h1>Search results</h1>{}<p><a href='/'>Return to the start page</a></p>",
                    site_list(&search_term(term))
                ),
            )
        }
        _ => (
            "404 Not Found",
            "Page not found",
            "<h1>Page not found</h1><p><a href='/'>Return to the start page</a></p>".into(),
        ),
    }
}

fn respond(mut stream: TcpStream, address: SocketAddr) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_millis(500)))?;
    let mut reader = BufReader::new((&stream).take(8192));
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut words = line.split_whitespace();
    let method = words.next().unwrap_or("");
    let target = words.next().unwrap_or("");
    let authority = address.to_string();
    let mut host_ok = false;
    let mut header = String::new();
    loop {
        header.clear();
        if reader.read_line(&mut header)? == 0 {
            return Ok(());
        }
        if header == "\r\n" || header == "\n" {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("host")
        {
            host_ok = value.trim() == authority;
        }
    }
    let (code, title, body) = if !host_ok {
        ("400 Bad Request", "Bad request", String::new())
    } else if method != "GET" {
        (
            "405 Method Not Allowed",
            "Method not allowed",
            String::new(),
        )
    } else {
        document(target)
    };
    let html = format!(
        "<!doctype html><html lang='en'><head><meta charset='utf-8'><title>{title}</title></head><body>{body}</body></html>"
    );
    write!(
        stream,
        "HTTP/1.1 {code}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_query_matches_titles_and_descriptions_without_reflecting_html() {
        let (_, _, result) = document("/find?q=keyboard+shortcuts");
        assert!(result.contains("href='/guide'"));
        assert!(!result.contains("https://example.org"));
        assert!(
            document("/find?q=%3Cscript%3E")
                .2
                .contains("No matching pages.")
        );
    }
}
