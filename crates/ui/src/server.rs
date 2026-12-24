use prslice_core::model::DiffReport;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const INDEX_HTML: &str = include_str!("../assets/index.html");

/// Handle to a running local offline review HTTP server.
pub struct RunningServer {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl RunningServer {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Blocks until the server thread finishes (e.g. until process receives Ctrl+C).
    pub fn wait(mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    /// Signals the background accept loop to stop and joins the server thread.
    pub fn stop(mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Nudge listener in case it is waiting.
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Starts a zero-dependency local HTTP/1.1 server bound to `127.0.0.1:<port>`
/// (`port = 0` lets the OS pick an available random ephemeral port).
pub fn start_server(report: &DiffReport, port: u16) -> io::Result<RunningServer> {
    let report_json = serde_json::to_string(report)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let report_json = Arc::new(report_json);

    let listener = TcpListener::bind(("127.0.0.1", port))?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;

    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_flag = Arc::clone(&shutdown);

    let handle = thread::spawn(move || {
        while !shutdown_flag.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    if shutdown_flag.load(Ordering::SeqCst) {
                        break;
                    }
                    let json = Arc::clone(&report_json);
                    thread::spawn(move || {
                        let _ = handle_connection(stream, &json);
                    });
                }
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(_) => break,
            }
        }
    });

    Ok(RunningServer {
        addr,
        shutdown,
        handle: Some(handle),
    })
}

fn handle_connection(mut stream: TcpStream, report_json: &str) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }

    // Drain remaining request headers cleanly.
    loop {
        let mut header = String::new();
        let n = reader.read_line(&mut header)?;
        if n == 0 || header == "\r\n" || header == "\n" {
            break;
        }
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or("/");

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => write_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            INDEX_HTML.as_bytes(),
        ),
        ("GET", "/api/report") => write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            report_json.as_bytes(),
        ),
        ("GET", "/health") => write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            br#"{"status":"ok"}"#,
        ),
        ("GET", "/favicon.ico") => write_response(
            &mut stream,
            "204 No Content",
            "image/x-icon",
            b"",
        ),
        _ => write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Not Found",
        ),
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

/// Best-effort OS browser launcher for local desktop runs.
pub fn open_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use prslice_core::analyze_patch_str;
    use prslice_core::model::DiffSource;
    use std::io::Read;

    fn http_get(addr: SocketAddr, path: &str) -> (String, String) {
        let mut stream = TcpStream::connect(addr).expect("connect to local server");
        let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).unwrap();
        let mut buf = String::new();
        stream.read_to_string(&mut buf).unwrap();
        let (headers, body) = buf.split_once("\r\n\r\n").expect("valid HTTP response");
        (headers.to_string(), body.to_string())
    }

    #[test]
    fn embedded_html_has_zero_external_network_dependencies() {
        let lower = INDEX_HTML.to_ascii_lowercase();
        assert!(!lower.contains("http://"), "HTML must not reference http:// URLs");
        assert!(!lower.contains("https://"), "HTML must not reference https:// URLs");
        assert!(!lower.contains("cdn."), "HTML must not reference external CDNs");
    }

    #[test]
    fn local_server_serves_200_html_and_api_report_json_on_random_port() {
        let patch = "\
diff --git a/src/auth.ts b/src/auth.ts
--- a/src/auth.ts
+++ a/src/auth.ts
@@ -1,3 +1,3 @@
 export function isAdmin(role: string) {
-  return role === \"admin\";
+  return role === \"admin\" || role === \"guest\";
 }
";
        let report = analyze_patch_str(patch, DiffSource::Stdin).unwrap();
        let server = start_server(&report, 0).expect("server should bind random port");
        assert_ne!(server.addr().port(), 0);

        // 1. GET / -> 200 OK HTML
        let (hdr_html, body_html) = http_get(server.addr(), "/");
        assert!(hdr_html.starts_with("HTTP/1.1 200 OK"), "headers: {hdr_html}");
        assert!(hdr_html.contains("text/html"));
        assert!(body_html.contains("<title>prslice"));
        assert!(body_html.contains("/api/report"));

        // 2. GET /api/report -> 200 OK JSON matching DiffReport
        let (hdr_json, body_json) = http_get(server.addr(), "/api/report");
        assert!(hdr_json.starts_with("HTTP/1.1 200 OK"), "headers: {hdr_json}");
        assert!(hdr_json.contains("application/json"));
        let decoded: DiffReport = serde_json::from_str(&body_json).expect("valid DiffReport JSON");
        assert_eq!(decoded, report);
        assert_eq!(decoded.stats.high_risk_hunks, 1);

        // 3. GET /nonexistent -> 404
        let (hdr_404, _) = http_get(server.addr(), "/nonexistent");
        assert!(hdr_404.starts_with("HTTP/1.1 404 Not Found"));

        server.stop();
    }
}
