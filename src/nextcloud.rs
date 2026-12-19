//! A small, blocking Nextcloud client: Login Flow v2, WebDAV and the few OCS
//! endpoints the app needs. Every call here blocks, so it must only run on a
//! worker thread (or inside `gio::spawn_blocking`).

use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Deserialize;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use ureq::Agent;

/// Characters escaped in each segment of a WebDAV path.
const SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'/')
    .add(b'[')
    .add(b']')
    .add(b'\\')
    .add(b'^')
    .add(b'|')
    .add(b'&')
    .add(b'+')
    .add(b';')
    .add(b'=')
    .add(b'\'');

const USER_AGENT: &str = concat!("ElementaryDrive/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error {
    /// True when the server rejected our credentials (HTTP 401).
    pub fn is_auth(&self) -> bool {
        self.0.starts_with("Accesso negato")
    }
}

impl From<ureq::Error> for Error {
    fn from(err: ureq::Error) -> Self {
        match err {
            ureq::Error::StatusCode(401) => {
                Error("Accesso negato: effettua di nuovo l'accesso".into())
            }
            ureq::Error::StatusCode(404) => Error("Elemento non trovato sul server".into()),
            ureq::Error::StatusCode(507) => Error("Spazio esaurito su Nextcloud".into()),
            ureq::Error::StatusCode(code) => {
                Error(format!("Il server ha risposto con l'errore {code}"))
            }
            other => Error(format!("Errore di rete: {other}")),
        }
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Error(err.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn agent() -> Agent {
    Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60 * 60)))
        .timeout_connect(Some(Duration::from_secs(20)))
        .user_agent(USER_AGENT)
        .http_status_as_error(true)
        .allow_non_standard_methods(true)
        .build()
        .into()
}

/// Normalise what the person typed in the server field.
pub fn normalize_server(input: &str) -> String {
    let mut s = input.trim().trim_end_matches('/').to_string();
    if !s.starts_with("http://") && !s.starts_with("https://") {
        s = format!("https://{s}");
    }
    // People often paste the address of a page inside Nextcloud.
    for marker in ["/index.php", "/apps/", "/login"] {
        if let Some(idx) = s.find(marker) {
            s.truncate(idx);
        }
    }
    s
}

// ---------------------------------------------------------------- login flow

#[derive(Debug, Clone, Deserialize)]
pub struct LoginFlow {
    pub poll: LoginPoll,
    pub login: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LoginPoll {
    pub token: String,
    pub endpoint: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Credentials {
    pub server: String,
    #[serde(rename = "loginName")]
    pub login_name: String,
    #[serde(rename = "appPassword")]
    pub app_password: String,
}

/// Start Login Flow v2: returns the page to open in the browser and the
/// endpoint to poll.
pub fn login_flow_start(server: &str) -> Result<LoginFlow> {
    let url = format!("{server}/index.php/login/v2");
    let mut resp = agent().post(&url).send_empty()?;
    resp.body_mut()
        .read_json::<LoginFlow>()
        .map_err(|e| Error(format!("Risposta del server non valida: {e}")))
}

/// Poll once. `Ok(None)` means the person hasn't confirmed yet.
pub fn login_flow_poll(poll: &LoginPoll) -> Result<Option<Credentials>> {
    let resp = agent()
        .post(&poll.endpoint)
        .send_form([("token", poll.token.as_str())]);
    match resp {
        Ok(mut resp) => resp
            .body_mut()
            .read_json::<Credentials>()
            .map(Some)
            .map_err(|e| Error(format!("Risposta del server non valida: {e}"))),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

// ---------------------------------------------------------------- the client

#[derive(Debug, Clone)]
pub struct RemoteItem {
    /// Path relative to the folder that was listed, without leading slash.
    pub path: String,
    pub is_dir: bool,
    pub etag: String,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Quota {
    pub used: u64,
    /// `None` when the account has unlimited space.
    pub total: Option<u64>,
}

#[derive(Clone)]
pub struct Client {
    agent: Agent,
    pub server: String,
    pub login_name: String,
    password: String,
    /// The user id used in WebDAV paths. It can differ from the login name
    /// (for instance when logging in with an e-mail address).
    pub user_id: String,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("server", &self.server)
            .field("user_id", &self.user_id)
            .finish()
    }
}

#[derive(Deserialize)]
struct OcsUser {
    ocs: OcsUserInner,
}
#[derive(Deserialize)]
struct OcsUserInner {
    data: OcsUserData,
}
#[derive(Deserialize)]
struct OcsUserData {
    id: String,
    #[serde(rename = "displayname", default)]
    display_name: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UserInfo {
    pub id: String,
    pub display_name: String,
    pub email: Option<String>,
}

impl Client {
    pub fn new(server: &str, login_name: &str, password: &str, user_id: &str) -> Self {
        Self {
            agent: agent(),
            server: server.trim_end_matches('/').to_string(),
            login_name: login_name.to_string(),
            password: password.to_string(),
            user_id: user_id.to_string(),
        }
    }

    fn auth(&self) -> String {
        let raw = format!("{}:{}", self.login_name, self.password);
        format!("Basic {}", base64(raw.as_bytes()))
    }

    /// Ask the server who we are. Also checks that the credentials work.
    pub fn user_info(&self) -> Result<UserInfo> {
        let url = format!("{}/ocs/v1.php/cloud/user?format=json", self.server);
        let mut resp = self
            .agent
            .get(&url)
            .header("Authorization", &self.auth())
            .header("OCS-APIRequest", "true")
            .call()?;
        let user: OcsUser = resp
            .body_mut()
            .read_json()
            .map_err(|e| Error(format!("Risposta del server non valida: {e}")))?;
        Ok(UserInfo {
            display_name: user
                .ocs
                .data
                .display_name
                .clone()
                .unwrap_or_else(|| user.ocs.data.id.clone()),
            id: user.ocs.data.id,
            email: user.ocs.data.email.filter(|e| !e.is_empty()),
        })
    }

    fn dav_root(&self) -> String {
        format!(
            "{}/remote.php/dav/files/{}",
            self.server,
            utf8_percent_encode(&self.user_id, SEGMENT)
        )
    }

    /// URL of a remote path (relative to the user's root).
    pub fn url(&self, path: &str) -> String {
        let mut url = self.dav_root();
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            url.push('/');
            url.push_str(&utf8_percent_encode(seg, SEGMENT).to_string());
        }
        url
    }

    /// Web page that shows a folder in the Nextcloud web interface.
    pub fn web_url(&self, dir: &str) -> String {
        let dir = format!("/{}", dir.trim_matches('/'));
        format!(
            "{}/apps/files/?dir={}",
            self.server,
            utf8_percent_encode(&dir, SEGMENT)
                .to_string()
                .replace("%2F", "/")
        )
    }

    fn propfind(&self, path: &str, depth: &str) -> Result<String> {
        const BODY: &str = r#"<?xml version="1.0"?>
<d:propfind xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns">
  <d:prop>
    <d:getetag/><d:getlastmodified/><d:getcontentlength/><d:resourcetype/>
    <oc:size/><d:quota-used-bytes/><d:quota-available-bytes/>
  </d:prop>
</d:propfind>"#;
        let req = ureq::http::Request::builder()
            .method("PROPFIND")
            .uri(self.url(path))
            .header("Authorization", self.auth())
            .header("Depth", depth)
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(BODY)
            .map_err(|e| Error(e.to_string()))?;
        let mut resp = self.agent.run(req)?;
        resp.body_mut()
            .read_to_string()
            .map_err(|e| Error(e.to_string()))
    }

    /// List the direct children of `dir`. Paths in the result are relative to
    /// the user's root.
    pub fn list(&self, dir: &str) -> Result<Vec<RemoteItem>> {
        let xml = self.propfind(dir, "1")?;
        let base_path = url::Url::parse(&self.dav_root())
            .map(|u| u.path().trim_end_matches('/').to_string())
            .unwrap_or_default();
        let wanted = dir.trim_matches('/');
        let mut out = vec![];
        for entry in parse_multistatus(&xml) {
            let href = percent_decode_str(&entry.href)
                .decode_utf8_lossy()
                .to_string();
            let rel = href
                .strip_prefix(
                    &percent_decode_str(&base_path)
                        .decode_utf8_lossy()
                        .to_string(),
                )
                .unwrap_or(&href)
                .trim_matches('/')
                .to_string();
            if rel == wanted {
                continue;
            }
            out.push(RemoteItem {
                path: rel,
                is_dir: entry.is_dir,
                etag: entry.etag,
                size: entry.size,
                mtime: entry.mtime,
            });
        }
        Ok(out)
    }

    /// Information about a single path, or `None` if it doesn't exist.
    pub fn stat(&self, path: &str) -> Result<Option<RemoteItem>> {
        match self.propfind(path, "0") {
            Ok(xml) => Ok(parse_multistatus(&xml)
                .into_iter()
                .next()
                .map(|e| RemoteItem {
                    path: path.trim_matches('/').to_string(),
                    is_dir: e.is_dir,
                    etag: e.etag,
                    size: e.size,
                    mtime: e.mtime,
                })),
            Err(Error(msg)) if msg == "Elemento non trovato sul server" => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn quota(&self) -> Result<Quota> {
        let xml = self.propfind("", "0")?;
        let e = parse_multistatus(&xml)
            .into_iter()
            .next()
            .unwrap_or_default();
        Ok(Quota {
            used: e.quota_used.unwrap_or(0),
            total: e
                .quota_available
                .filter(|a| *a >= 0)
                .map(|a| a as u64 + e.quota_used.unwrap_or(0)),
        })
    }

    /// Download a file to `dest` (written to a temporary file first) and give
    /// it the remote modification time.
    pub fn download(&self, path: &str, dest: &Path, mtime: i64) -> Result<()> {
        let parent = dest
            .parent()
            .ok_or_else(|| Error("Percorso non valido".into()))?;
        std::fs::create_dir_all(parent)?;
        let tmp = parent.join(format!(
            ".~ed-{}",
            dest.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        ));
        let result = (|| -> Result<()> {
            let mut resp = self
                .agent
                .get(&self.url(path))
                .header("Authorization", &self.auth())
                .call()?;
            let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
            let mut file = File::create(&tmp)?;
            io::copy(&mut reader, &mut file)?;
            file.flush()?;
            file.set_modified(UNIX_EPOCH + Duration::from_secs(mtime.max(0) as u64))?;
            drop(file);
            std::fs::rename(&tmp, dest)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    /// Upload a local file. Returns the new ETag when the server sends it.
    pub fn upload(&self, src: &Path, path: &str) -> Result<Option<String>> {
        let meta = std::fs::metadata(src)?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let file = File::open(src)?;
        let resp = self
            .agent
            .put(&self.url(path))
            .header("Authorization", &self.auth())
            .header("X-OC-Mtime", &mtime.to_string())
            .header("Content-Length", &meta.len().to_string())
            .send(ureq::SendBody::from_reader(&mut io::BufReader::new(file)))?;
        let etag = resp
            .headers()
            .get("OC-ETag")
            .or_else(|| resp.headers().get("ETag"))
            .and_then(|v| v.to_str().ok())
            .map(clean_etag);
        Ok(etag)
    }

    pub fn mkcol(&self, path: &str) -> Result<()> {
        let req = ureq::http::Request::builder()
            .method("MKCOL")
            .uri(self.url(path))
            .header("Authorization", self.auth())
            .body("")
            .map_err(|e| Error(e.to_string()))?;
        match self.agent.run(req) {
            Ok(_) | Err(ureq::Error::StatusCode(405)) => Ok(()), // 405 = already exists
            Err(e) => Err(e.into()),
        }
    }

    /// Create a folder and all its missing parents.
    pub fn mkdirs(&self, path: &str) -> Result<()> {
        let mut cur = String::new();
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            if !cur.is_empty() {
                cur.push('/');
            }
            cur.push_str(seg);
            self.mkcol(&cur)?;
        }
        Ok(())
    }

    /// Delete a file or folder (it goes to the Nextcloud trash bin).
    pub fn delete(&self, path: &str) -> Result<()> {
        match self
            .agent
            .delete(&self.url(path))
            .header("Authorization", &self.auth())
            .call()
        {
            Ok(_) | Err(ureq::Error::StatusCode(404)) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Create (or reuse) a public share link for a path.
    pub fn share_link(&self, path: &str) -> Result<String> {
        let url = format!(
            "{}/ocs/v2.php/apps/files_sharing/api/v1/shares?format=json",
            self.server
        );
        let full = format!("/{}", path.trim_matches('/'));
        let mut resp = self
            .agent
            .post(&url)
            .header("Authorization", &self.auth())
            .header("OCS-APIRequest", "true")
            .send_form([("path", full.as_str()), ("shareType", "3")])?;
        let v: serde_json::Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| Error(format!("Risposta del server non valida: {e}")))?;
        v["ocs"]["data"]["url"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| Error("Il server non ha restituito un link".into()))
    }
}

fn clean_etag(s: &str) -> String {
    s.trim()
        .trim_start_matches("W/")
        .trim_matches('"')
        .to_string()
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Default)]
struct DavEntry {
    href: String,
    is_dir: bool,
    etag: String,
    size: u64,
    mtime: i64,
    quota_used: Option<u64>,
    quota_available: Option<i64>,
}

/// Parse a WebDAV multistatus answer, ignoring namespaces.
fn parse_multistatus(xml: &str) -> Vec<DavEntry> {
    let mut reader = Reader::from_str(xml);
    let mut out = vec![];
    let mut cur: Option<DavEntry> = None;
    let mut buf = String::new();
    let mut ok_propstat = true;
    let mut pending: Vec<(String, String)> = vec![];
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = e.local_name().as_ref().to_string();
                match name.as_str() {
                    "response" => cur = Some(DavEntry::default()),
                    "propstat" => {
                        ok_propstat = true;
                        pending.clear();
                    }
                    _ => {}
                }
                buf.clear();
            }
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == "collection" {
                    pending.push(("collection".into(), String::new()));
                }
            }
            Ok(Event::Text(t)) => buf.push_str(&t.into_inner()),
            Ok(Event::CData(t)) => buf.push_str(&t.into_inner()),
            Ok(Event::GeneralRef(r)) => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    buf.push(c);
                } else {
                    buf.push_str(match r.into_inner().as_ref() {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => "",
                    });
                }
            }
            Ok(Event::End(e)) => {
                let name = e.local_name().as_ref().to_string();
                let text = buf.trim().to_string();
                buf.clear();
                match name.as_str() {
                    "href" => {
                        if let Some(c) = cur.as_mut() {
                            c.href = text;
                        }
                    }
                    "status" => ok_propstat = text.contains(" 200"),
                    "collection" => pending.push(("collection".into(), String::new())),
                    "propstat" => {
                        if ok_propstat {
                            if let Some(c) = cur.as_mut() {
                                for (k, v) in pending.drain(..) {
                                    match k.as_str() {
                                        "collection" => c.is_dir = true,
                                        "getetag" => c.etag = clean_etag(&v),
                                        "getcontentlength" => c.size = v.parse().unwrap_or(0),
                                        "size" if c.size == 0 => c.size = v.parse().unwrap_or(0),
                                        "getlastmodified" => {
                                            c.mtime = httpdate::parse_http_date(&v)
                                                .ok()
                                                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                                                .map(|d| d.as_secs() as i64)
                                                .unwrap_or(0)
                                        }
                                        "quota-used-bytes" => c.quota_used = v.parse().ok(),
                                        "quota-available-bytes" => {
                                            c.quota_available = v.parse().ok()
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        pending.clear();
                    }
                    "response" => {
                        if let Some(c) = cur.take() {
                            out.push(c);
                        }
                    }
                    _ => {
                        if !text.is_empty() {
                            pending.push((name, text));
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// Minimal base64 encoder (avoids a dependency for one header).
fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b64() {
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
    }

    #[test]
    fn server_normalisation() {
        assert_eq!(
            normalize_server("cloud.example.org/"),
            "https://cloud.example.org"
        );
        assert_eq!(
            normalize_server("https://x.org/nc/index.php/apps/files/"),
            "https://x.org/nc"
        );
    }

    #[test]
    fn urls() {
        let c = Client::new("https://x.org", "mario", "pw", "mario");
        assert_eq!(
            c.url("Foto/Vacanze 2026/a#b.jpg"),
            "https://x.org/remote.php/dav/files/mario/Foto/Vacanze%202026/a%23b.jpg"
        );
        assert_eq!(c.url(""), "https://x.org/remote.php/dav/files/mario");
    }

    #[test]
    fn multistatus() {
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns" xmlns:oc="http://owncloud.org/ns">
 <d:response><d:href>/remote.php/dav/files/mario/Foto/</d:href>
  <d:propstat><d:prop><d:getetag>"abc"</d:getetag><d:getlastmodified>Fri, 18 Dec 2026 22:00:00 GMT</d:getlastmodified><d:resourcetype><d:collection/></d:resourcetype><oc:size>42</oc:size></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  <d:propstat><d:prop><d:getcontentlength/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
 </d:response>
 <d:response><d:href>/remote.php/dav/files/mario/Foto/IMG%201.jpg</d:href>
  <d:propstat><d:prop><d:getetag>&quot;def&quot;</d:getetag><d:getlastmodified>Fri, 18 Dec 2026 22:00:01 GMT</d:getlastmodified><d:getcontentlength>1234</d:getcontentlength><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
 </d:response>
</d:multistatus>"#;
        let e = parse_multistatus(xml);
        assert_eq!(e.len(), 2);
        assert!(e[0].is_dir);
        assert_eq!(e[0].etag, "abc");
        assert_eq!(e[0].size, 42);
        assert!(!e[1].is_dir);
        assert_eq!(e[1].size, 1234);
        assert_eq!(e[1].etag, "def");
        assert_eq!(e[1].mtime, 1797631201);
        assert_eq!(e[1].href, "/remote.php/dav/files/mario/Foto/IMG%201.jpg");
    }
}
