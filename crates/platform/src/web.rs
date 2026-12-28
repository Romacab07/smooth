//! Fetching documents, and new versions of the program; and asking a server on this machine.
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::core::*;
use windows::Win32::Foundation::{ERROR_FILE_TOO_LARGE, E_INVALIDARG};
use windows::Win32::Networking::WinHttp::*;

struct Handle(*mut c_void);
impl Handle {
    fn new(p: *mut c_void) -> Result<Handle> {
        if p.is_null() {
            Err(Error::from_thread())
        } else {
            Ok(Handle(p))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

const LIMIT: usize = 8 << 20;

pub fn get(url: &str) -> Result<String> {
    get_up_to(url, LIMIT)
}
/// The same for what may be longer.
pub fn get_up_to(url: &str, limit: usize) -> Result<String> {
    fetch(url, limit, |_| {}).map(|b| String::from_utf8_lossy(&b).into_owned())
}
/// The server has answered that there is no such thing.
pub fn missing(e: &Error) -> bool {
    e.code() == status(404)
}
fn status(code: u32) -> HRESULT {
    HRESULT(0x8019_0000u32 as i32 | code as i32)
}

/// What is longer than `limit` bytes is an error: a part of it could be taken for the whole. `so_far` hears how many there are.
pub fn fetch(url: &str, limit: usize, mut so_far: impl FnMut(usize)) -> Result<Vec<u8>> {
    unsafe {
        let wide: Vec<u16> = url.encode_utf16().collect();
        // A length of 0 tells WinHTTP to look for a terminating NUL, which wide does not have.
        if wide.is_empty() {
            return Err(E_INVALIDARG.into());
        }
        let mut u = URL_COMPONENTS { dwStructSize: size_of::<URL_COMPONENTS>() as u32, dwHostNameLength: u32::MAX, dwUrlPathLength: u32::MAX, ..Default::default() };
        WinHttpCrackUrl(&wide, 0, &mut u)?;
        // Nothing the shell fetches has a reason to travel unencrypted.
        if u.nScheme != WINHTTP_INTERNET_SCHEME_HTTPS {
            return Err(E_INVALIDARG.into());
        }
        let host = HSTRING::from_wide(std::slice::from_raw_parts(u.lpszHostName.0, u.dwHostNameLength as usize));
        // SAFETY: the host pointer lies inside wide, which outlives this block.
        let after = u.lpszHostName.0.offset_from(wide.as_ptr()) as usize + u.dwHostNameLength as usize;
        let path = HSTRING::from_wide(&request_path(&wide[after..]));
        let agent = HSTRING::from(concat!("Smooth/", env!("CARGO_PKG_VERSION")));
        let s = Handle::new(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        WinHttpSetTimeouts(s.0, 5000, 5000, 5000, 10000)?;
        // No compression: with it, reading fails on some machines, and the documents are small.
        let c = Handle::new(WinHttpConnect(s.0, &host, u.nPort, 0))?;
        let r = Handle::new(WinHttpOpenRequest(c.0, w!("GET"), &path, None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        WinHttpSendRequest(r.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, None, Some(&mut code as *mut _ as _), &mut n, std::ptr::null_mut())?;
        if code != 200 {
            return Err(Error::new(status(code), format!("HTTP {code}")));
        }
        let mut out = vec![];
        let mut b = [0u8; 16384];
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, b.as_mut_ptr() as _, b.len() as u32, &mut n)?;
            if n == 0 {
                break;
            }
            if out.len() + n as usize > limit {
                return Err(ERROR_FILE_TOO_LARGE.into());
            }
            out.extend_from_slice(&b[..n as usize]);
            so_far(out.len());
        }
        Ok(out)
    }
}

/// What follows the host in a URL, as the path of a request: `:port` is dropped, a missing path
/// becomes `/` (also before a query), and the `#fragment` is never sent.
fn request_path(rest: &[u16]) -> Vec<u16> {
    let rest = rest.strip_prefix(&[b':' as u16]).map_or(rest, |r| {
        let n = r.iter().take_while(|c| (b'0' as u16..=b'9' as u16).contains(c)).count();
        &r[n..]
    });
    let rest = &rest[..rest.iter().position(|c| *c == b'#' as u16).unwrap_or(rest.len())];
    let mut out = vec![];
    if rest.first() != Some(&(b'/' as u16)) {
        out.push(b'/' as u16);
    }
    out.extend_from_slice(rest);
    out
}

/// No more than this is sent to a local server, or read back from one.
const LOCAL_LIMIT: usize = 25 << 20;
/// What a local call may wait for: resolve, connect, send, receive. A probe asks for the headers
/// only and wants them at once; a call that reads an answer lets a slow server take its time.
const PROBE_WAIT: [i32; 4] = [1500, 1500, 1500, 1500];
const CALL_WAIT: [i32; 4] = [2000, 2000, 15000, 15000];

/// Reads from a server on this machine. Only `http://127.0.0.1`, `http://localhost` and
/// `http://[::1]`, each with a port if one is written, are local: every other address — an
/// `https` one, another host, one with a name and password in it — is refused before anything is
/// sent.
pub fn local_get(url: &str) -> Result<String> {
    local_call(w!("GET"), url, None, &[])
}
/// Sends `body` as JSON to a server on this machine, and gives its answer back.
pub fn post_json(url: &str, body: &str) -> Result<String> {
    let head: Vec<u16> = "Content-Type: application/json\r\n".encode_utf16().collect();
    local_call(w!("POST"), url, Some(&head), body.as_bytes())
}
/// Changes something on a server of this machine: `body` as JSON, in the answer of a `PATCH`.
pub fn patch_json(url: &str, body: &str) -> Result<String> {
    let head: Vec<u16> = "Content-Type: application/json\r\n".encode_utf16().collect();
    local_call(w!("PATCH"), url, Some(&head), body.as_bytes())
}
/// Sends `data` to a server on this machine as the one file of a form, in the field `file`, under
/// `filename`. Not more than 25 MiB of it.
pub fn post_multipart(url: &str, filename: &str, data: &[u8]) -> Result<String> {
    if data.len() > LOCAL_LIMIT {
        return Err(E_INVALIDARG.into());
    }
    let (head, body) = multipart(filename, data);
    let wide: Vec<u16> = head.encode_utf16().collect();
    local_call(w!("POST"), url, Some(&wide), &body)
}
/// Whether a server on this machine answers this address with a success: the status line and the
/// headers only, never the body, nothing kept from one ask to the next, and a second and a half
/// at most. WinHTTP cannot be made to give up on a server that says nothing any sooner than about
/// four seconds, however its waits are set, so the ask runs on a thread of its own and a late
/// answer is not waited for; the thread ends by itself soon after. Anything that is not a 2xx —
/// a redirect included, for it is not followed — is a plain `false`.
pub fn probe(url: &str) -> bool {
    let url = url.to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    crate::util::thread("probe", move || {
        let headers: Vec<_> = "Cache-Control: no-cache\r\n".encode_utf16().collect();
        let _ = tx.send(local_request(w!("GET"), &url, Some(&headers), &[], PROBE_WAIT).is_ok_and(|(code, _)| (200..300).contains(&code)));
    });
    matches!(rx.recv_timeout(Duration::from_millis(1500)), Ok(true))
}

/// One local exchange whose answer is read. A 2xx is the answer; anything else is an error that
/// `missing` recognises.
fn local_call(method: PCWSTR, url: &str, head: Option<&[u16]>, body: &[u8]) -> Result<String> {
    let (code, got) = local_request(method, url, head, body, CALL_WAIT)?;
    if !(200..300).contains(&code) {
        return Err(Error::new(status(code), format!("HTTP {code}")));
    }
    Ok(String::from_utf8_lossy(&got).into_owned())
}

/// The parts of a local address: the host as the URL spells it, the port (80 when none is
/// written), and the path with its query.
struct Local {
    host: HSTRING,
    port: u16,
    path: HSTRING,
}

/// Cracks a local address, or says no. The host has to be one of the three loopback names, spelled
/// exactly: a name that merely points at this machine — `127.0.0.1.evil.com`, `0177.0.0.1`,
/// `[::ffff:127.0.0.1]` — is another machine. A name and password in the address is refused, and
/// so is every scheme but plain `http`.
fn crack_local(url: &str) -> Result<Local> {
    let rest = url.strip_prefix("http://").ok_or(E_INVALIDARG)?;
    if rest.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return Err(E_INVALIDARG.into());
    }
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let host = ["127.0.0.1", "localhost", "[::1]"].into_iter().find(|h| authority.starts_with(h)).ok_or(E_INVALIDARG)?;
    let port = match &authority[host.len()..] {
        "" => 80,
        tail => tail.strip_prefix(':').filter(|p| p.bytes().all(|b| b.is_ascii_digit())).and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0).ok_or(E_INVALIDARG)?,
    };
    let path = HSTRING::from_wide(&request_path(&path.encode_utf16().collect::<Vec<_>>()));
    Ok(Local { host: HSTRING::from(host), port, path })
}

/// Carries out one request to this machine and reads what comes back, never more than
/// [`LOCAL_LIMIT`]. No proxy stands between this program and itself, and a redirect is not
/// followed: what comes back is this server's answer, not the one at the far end of a `Location`.
fn local_request(method: PCWSTR, url: &str, head: Option<&[u16]>, body: &[u8], wait: [i32; 4]) -> Result<(u32, Vec<u8>)> {
    let local = crack_local(url)?;
    unsafe {
        let [resolve, connect, send, receive] = wait;
        let agent = HSTRING::from(concat!("Smooth/", env!("CARGO_PKG_VERSION")));
        let s = Handle::new(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_NO_PROXY, None, None, 0))?;
        WinHttpSetTimeouts(s.0, resolve, connect, send, receive)?;
        let c = Handle::new(WinHttpConnect(s.0, &local.host, local.port, 0))?;
        let r = Handle::new(WinHttpOpenRequest(c.0, method, &local.path, None, None, std::ptr::null(), WINHTTP_OPEN_REQUEST_FLAGS(0)))?;
        let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        WinHttpSetOption(Some(r.0 as *const _), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never.to_ne_bytes()))?;
        if body.is_empty() {
            WinHttpSendRequest(r.0, head, None, 0, 0, 0)?;
        } else {
            WinHttpSendRequest(r.0, head, Some(body.as_ptr() as *const c_void), body.len() as u32, body.len() as u32, 0)?;
        }
        WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, None, Some(&mut code as *mut _ as _), &mut n, std::ptr::null_mut())?;
        if wait == PROBE_WAIT || !(200..300).contains(&code) {
            return Ok((code, vec![]));
        }
        let mut out = vec![];
        let mut b = [0u8; 16384];
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, b.as_mut_ptr() as _, b.len() as u32, &mut n)?;
            if n == 0 {
                break;
            }
            if out.len() + n as usize > LOCAL_LIMIT {
                return Err(E_INVALIDARG.into());
            }
            out.extend_from_slice(&b[..n as usize]);
        }
        Ok((code, out))
    }
}

/// The head and body of a form with one field, `file`, whose content is `data` under `filename`.
/// The boundary is picked so that the data does not hold it, and the name cannot leave its line:
/// what would break the form is left out of it.
fn multipart(filename: &str, data: &[u8]) -> (String, Vec<u8>) {
    static ASKS: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() ^ ((ASKS.fetch_add(1, Ordering::Relaxed) as u128) << 64);
    // Take the next number until the data does not hold the boundary; one is always free.
    let mut n = 0u128;
    let boundary = loop {
        let b = format!("smooth-{stamp:x}-{n:x}");
        if !data.windows(b.len()).any(|w| w == b.as_bytes()) {
            break b;
        }
        n += 1;
    };
    let name: String = filename.chars().filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n') && !c.is_control()).collect();
    let head = format!("Content-Type: multipart/form-data; boundary={boundary}\r\n");
    let mut body = Vec::with_capacity(data.len() + boundary.len() * 2 + name.len() + 96);
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (head, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
    use std::sync::mpsc::{channel, Receiver};
    use std::thread;
    use std::time::{Duration, Instant};

    fn path(s: &str) -> String {
        String::from_utf16(&request_path(&s.encode_utf16().collect::<Vec<_>>())).unwrap()
    }
    #[test]
    fn a_missing_path_is_the_root() {
        assert_eq!(path(""), "/");
        assert_eq!(path("?ics=1"), "/?ics=1");
        assert_eq!(path(":8443"), "/");
        assert_eq!(path(":8443?x=1#f"), "/?x=1");
    }
    #[test]
    fn paths_stay_and_fragments_go() {
        assert_eq!(path("/a/b?x=1#frag"), "/a/b?x=1");
        assert_eq!(path(":443/cal.ics#top"), "/cal.ics");
    }
    #[test]
    fn only_https_is_fetched() {
        assert!(fetch("http://example.com/a", 10, |_| {}).is_err());
        assert!(fetch("", 10, |_| {}).is_err());
    }

    /// A whole answer in one string: the code, and a body as many bytes long as it says it is.
    fn answer(code: &str, body: &str) -> String {
        format!("HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    /// One connection's worth of what the client asked for: the head and the body.
    struct Asked {
        head: String,
        body: Vec<u8>,
    }

    /// Where in `hay` the `needle` sits, if it is there.
    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    /// Reads one request: the head up to its empty line, then as many bytes as it promises.
    fn read_request(stream: &mut TcpStream) -> Asked {
        let mut all = vec![];
        let end = loop {
            let mut b = [0u8; 4096];
            let n = stream.read(&mut b).unwrap();
            assert!(n > 0, "the client closed before it asked");
            all.extend_from_slice(&b[..n]);
            if let Some(at) = find(&all, b"\r\n\r\n") {
                break at;
            }
        };
        let head = String::from_utf8_lossy(&all[..end]).into_owned();
        let want = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or_default();
        let mut body = all[end + 4..].to_vec();
        while body.len() < want {
            let mut b = [0u8; 4096];
            let n = stream.read(&mut b).unwrap();
            assert!(n > 0, "the body ended early");
            body.extend_from_slice(&b[..n]);
        }
        Asked { head, body }
    }

    /// A server on this machine that answers `count` connections, each with what `reply` says for
    /// what was asked; every ask is reported, in the order they came.
    fn serve_on(l: TcpListener, count: usize, reply: impl Fn(&Asked) -> String + Send + Sync + 'static) -> (u16, Receiver<Asked>) {
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = channel();
        thread::spawn(move || {
            for _ in 0..count {
                let Ok((mut stream, _)) = l.accept() else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
                let asked = read_request(&mut stream);
                let out = reply(&asked);
                let _ = tx.send(asked);
                let _ = stream.write_all(out.as_bytes());
            }
        });
        (port, rx)
    }

    /// The same server, on an address of its own choosing.
    fn serve(count: usize, reply: impl Fn(&Asked) -> String + Send + Sync + 'static) -> (u16, Receiver<Asked>) {
        serve_on(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(), count, reply)
    }

    #[test]
    fn only_three_loopback_names_are_local() {
        for url in ["http://127.0.0.1", "http://127.0.0.1:8080/x?y=1#f", "http://localhost", "http://localhost:9/", "http://[::1]:7/a", "http://127.0.0.1:1/x@y"] {
            assert!(crack_local(url).is_ok(), "{url} should count as local");
        }
        for url in [
            "",
            "127.0.0.1/x",
            "http://",
            "https://127.0.0.1/x",
            "http://user@127.0.0.1/x",
            "http://user:pw@localhost/x",
            "http://example.com/x",
            "http://127.0.0.1.evil.com/x",
            "http://localhost.evil.com/x",
            "http://0.0.0.0/x",
            "http://0177.0.0.1/x",
            "http://0x7f.0.0.1/x",
            "http://2130706433/x",
            "http://LOCALHOST/x",
            "http://127.000.000.001/x",
            "http://127.0.0.1./x",
            "http://127.0.0.1:99999/x",
            "http://127.0.0.1:80@host/x",
            "http://localhost\0.example/",
            "http://[::ffff:127.0.0.1]/x",
            "http://[0:0:0:0:0:0:0:1]/x",
            "http://[::2]/x",
        ] {
            assert!(crack_local(url).is_err(), "{url} should not count as local");
        }
    }

    #[test]
    fn a_local_address_is_cracked_into_its_parts() {
        let l = crack_local("http://127.0.0.1:8123/a/b?x=1#frag").unwrap();
        assert_eq!(l.host.to_string(), "127.0.0.1");
        assert_eq!((l.port, l.path.to_string().as_str()), (8123, "/a/b?x=1"));
        for (url, port, path) in [("http://localhost", 80u16, "/"), ("http://[::1]:9", 9, "/")] {
            let l = crack_local(url).unwrap();
            assert_eq!((l.port, l.path.to_string().as_str()), (port, path), "{url}");
        }
    }

    #[test]
    fn the_local_methods_reach_the_server_as_they_are() {
        for (call, verb) in [(post_json as fn(&str, &str) -> Result<String>, "POST"), (patch_json as fn(&str, &str) -> Result<String>, "PATCH")] {
            let (port, rx) = serve(1, |_| answer("200 OK", "done"));
            assert_eq!(call(&format!("http://127.0.0.1:{port}/v1/talk"), "{\"a\":1}").unwrap(), "done");
            let a = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(a.head.starts_with(&format!("{verb} /v1/talk HTTP/1.1")), "{}", a.head);
            assert!(a.head.to_ascii_lowercase().contains("content-type: application/json"));
            assert_eq!(a.body, b"{\"a\":1}");
        }
        let (port, rx) = serve(1, |_| answer("200 OK", "hello"));
        assert_eq!(local_get(&format!("http://127.0.0.1:{port}/x?y=1")).unwrap(), "hello");
        let a = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(a.head.starts_with("GET /x?y=1 HTTP/1.1") && a.head.to_ascii_lowercase().contains("host: 127.0.0.1"), "{}", a.head);
    }

    #[test]
    fn a_file_arrives_as_one_whole_part() {
        let mut data: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
        data.extend_from_slice(b"\r\n--smooth-0\r\n--smooth-1\r\n"); // things that look like a boundary
        let (port, rx) = serve(1, |_| answer("201 Created", "{\"id\":7}"));
        assert_eq!(post_multipart(&format!("http://127.0.0.1:{port}/up"), "shot 1.png", &data).unwrap(), "{\"id\":7}");
        let a = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let lower = a.head.to_ascii_lowercase();
        let boundary = lower.lines().find(|l| l.starts_with("content-type: multipart/form-data; boundary=")).unwrap().split("boundary=").nth(1).unwrap();
        let mut want = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"shot 1.png\"\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
        want.extend_from_slice(&data);
        want.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        assert_eq!(a.body, want);
    }

    #[test]
    fn a_name_that_would_break_the_form_does_not() {
        let (head, body) = multipart("a\"b\\c\r\nd.bin", b"\r\n--\r\n");
        let boundary = head.split("boundary=").nth(1).unwrap().trim();
        let text = String::from_utf8(body).unwrap();
        assert_eq!(text.lines().next(), Some(format!("--{boundary}").as_str()));
        assert_eq!(text.lines().nth(1), Some("Content-Disposition: form-data; name=\"file\"; filename=\"abcd.bin\""));
        assert!(text.ends_with(&format!("\r\n--{boundary}--\r\n")));
    }

    #[test]
    fn the_boundary_is_not_in_the_data() {
        let (head, body) = multipart("f", b"abc");
        let boundary = head.split("boundary=").nth(1).unwrap().trim().as_bytes();
        assert_eq!(body.windows(boundary.len()).filter(|w| *w == boundary).count(), 2);
    }

    #[test]
    fn a_file_past_the_limit_is_refused_before_it_is_sent() {
        let big = vec![0u8; LOCAL_LIMIT + 1];
        let e = post_multipart("http://127.0.0.1:9/x", "big", &big).unwrap_err();
        assert_eq!(e.code(), E_INVALIDARG);
    }

    #[test]
    fn a_redirect_is_an_answer_not_an_order() {
        let (port, rx) = serve(2, |_| "HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into());
        let e = local_get(&format!("http://127.0.0.1:{port}/here")).unwrap_err();
        assert!(format!("{e}").contains("302"), "{e}");
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap().head.lines().next(), Some("GET /here HTTP/1.1"));
        assert!(rx.try_recv().is_err(), "the redirect was followed");
    }

    #[test]
    fn every_other_code_is_an_error_with_its_number() {
        let (port, _) = serve(2, |a| answer(if a.head.starts_with("GET /gone") { "404 Not Found" } else { "500 Internal Server Error" }, ""));
        let e = local_get(&format!("http://127.0.0.1:{port}/gone")).unwrap_err();
        assert!(format!("{e}").starts_with("HTTP 404") && missing(&e));
        let e = local_get(&format!("http://127.0.0.1:{port}/bad")).unwrap_err();
        assert!(format!("{e}").starts_with("HTTP 500") && !missing(&e));
    }

    #[test]
    fn every_2xx_is_an_answer() {
        let (port, _) = serve(2, |a| if a.head.starts_with("GET /made") { answer("201 Created", "made") } else { answer("204 No Content", "") });
        assert_eq!(local_get(&format!("http://127.0.0.1:{port}/made")).unwrap(), "made");
        assert_eq!(local_get(&format!("http://127.0.0.1:{port}/none")).unwrap(), "");
    }

    #[test]
    fn a_port_with_no_server_is_an_error_and_no_success() {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        assert!(local_get(&format!("http://127.0.0.1:{port}/x")).is_err());
        assert!(!probe(&format!("http://127.0.0.1:{port}/x")));
    }

    #[test]
    fn a_probe_is_true_only_for_a_quick_2xx() {
        let (port, rx) = serve(3, |a| match a.head.split(' ').nth(1) {
            Some("/ok") => answer("200 OK", ""),
            Some("/moved") => "HTTP/1.1 302 Found\r\nLocation: /ok\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            _ => answer("404 Not Found", ""),
        });
        assert!(probe(&format!("http://127.0.0.1:{port}/ok")));
        assert!(!probe(&format!("http://127.0.0.1:{port}/no")));
        assert!(!probe(&format!("http://127.0.0.1:{port}/moved")));
        let head = rx.recv_timeout(Duration::from_secs(10)).unwrap().head;
        assert_eq!(head.lines().next(), Some("GET /ok HTTP/1.1"));
        assert!(head.to_ascii_lowercase().contains("cache-control: no-cache"));
        assert!(!probe("http://example.com/") && !probe("https://127.0.0.1/x") && !probe(""));
    }

    #[test]
    fn a_probe_does_not_wait_for_a_server_that_says_nothing() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        thread::spawn(move || {
            if let Ok((stream, _)) = l.accept() {
                // Held open and saying nothing: the probe has to give up on its own.
                thread::sleep(Duration::from_secs(3));
                drop(stream);
            }
        });
        let start = Instant::now();
        assert!(!probe(&format!("http://127.0.0.1:{port}/x")));
        assert!(start.elapsed() < Duration::from_millis(2500), "the probe took {:?}", start.elapsed());
    }

    #[test]
    fn the_ipv6_loopback_is_local_too() {
        let l = match TcpListener::bind(SocketAddr::from((Ipv6Addr::LOCALHOST, 0))) {
            Ok(l) => l,
            // A machine without IPv6 cannot be asked there; the address is still allowed.
            Err(_) => return,
        };
        let (port, _) = serve_on(l, 1, |_| answer("200 OK", "six"));
        assert_eq!(local_get(&format!("http://[::1]:{port}/x")).unwrap(), "six");
    }

    #[test]
    fn localhost_is_answered_wherever_it_points() {
        let l = TcpListener::bind(("localhost", 0)).unwrap();
        let (port, _) = serve_on(l, 1, |_| answer("200 OK", "here"));
        assert_eq!(local_get(&format!("http://localhost:{port}/x")).unwrap(), "here");
    }

    #[test]
    fn more_than_the_limit_is_not_read_to_the_end() {
        let (port, _) = serve(1, |_| answer("200 OK", &"x".repeat(LOCAL_LIMIT + 100)));
        assert!(local_get(&format!("http://127.0.0.1:{port}/big")).is_err());
    }
}
