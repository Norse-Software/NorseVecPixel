//! The socket the program listens on. Only the same user can use it: the folder is made with
//! mode 0700 (an existing one must belong to this user and be no link; an open one of our own is
//! closed), the socket and the token file with 0600 (the token file is always a new file, never
//! written through something already there), and a client must say the token first (compared
//! in constant time). Without the kernel's random source no token is made and nothing starts.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::{Backend, handle_message};

/// The longest line accepted from a client (pictures arrive as base64).
pub(crate) const MAX_LINE: u64 = 16 * 1024 * 1024;

/// A running server. Dropping it (or `stop`) closes the socket and removes its files.
pub struct Server {
    stop: Arc<AtomicBool>,
    clients: Arc<AtomicUsize>,
    open: Arc<Mutex<Vec<(u64, UnixStream)>>>,
    socket: PathBuf,
    token_file: PathBuf,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// How many agents are connected now.
    pub fn connected(&self) -> usize {
        self.clients.load(Ordering::Relaxed)
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Disconnects every agent but keeps listening.
    pub fn disconnect_all(&self) {
        if let Ok(list) = self.open.lock() {
            for (_, s) in list.iter() {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
        }
    }

    pub fn stop(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.disconnect_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(&self.socket);
        let _ = std::fs::remove_file(&self.token_file);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// A fresh token: 16 bytes from the kernel's random source, as hex. There is no weaker fallback:
/// without a random source the server does not start.
fn random_token() -> std::io::Result<String> {
    token_from(Path::new("/dev/urandom"))
}

pub(crate) fn token_from(source: &Path) -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open(source)
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| {
            std::io::Error::new(e.kind(), format!("no random source for the token: {e}"))
        })?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Compares a token without stopping at the first wrong letter, so the time an answer takes
/// says nothing about how much of a guess was right.
pub(crate) fn same_token(given: &str, token: &str) -> bool {
    let (a, b) = (given.as_bytes(), token.as_bytes());
    let mut diff = u8::from(a.len() != b.len());
    for (i, &t) in b.iter().enumerate() {
        diff |= a.get(i).copied().unwrap_or(0) ^ t;
    }
    diff == 0
}

/// The user id of this process (the owner of `/proc/self`).
pub(crate) fn my_uid() -> std::io::Result<u32> {
    use std::os::unix::fs::MetadataExt;
    Ok(std::fs::metadata("/proc/self")?.uid())
}

/// Why a socket folder cannot be trusted, or `None` when it is a real folder (no link) of this
/// user that nobody else can write into or read from.
pub(crate) fn folder_problem(
    is_dir: bool,
    is_link: bool,
    owner: u32,
    mode: u32,
    me: u32,
) -> Option<&'static str> {
    if is_link {
        Some("is a link")
    } else if !is_dir {
        Some("is not a folder")
    } else if owner != me {
        Some("belongs to another user")
    } else if mode & 0o077 != 0 {
        Some(OPEN)
    } else {
        None
    }
}

const OPEN: &str = "can be opened by other users";

/// What `folder_problem` says about `dir` as it is on the disk.
pub(crate) fn folder_problem_of(dir: &Path) -> std::io::Result<Option<&'static str>> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(dir)?;
    Ok(folder_problem(
        meta.file_type().is_dir(),
        meta.file_type().is_symlink(),
        meta.uid(),
        meta.mode(),
        my_uid()?,
    ))
}

pub(crate) fn refused(dir: &Path, why: &str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        format!("the agent folder {} {why}", dir.display()),
    )
}

/// Makes `dir` (its parents as needed) as a private folder, or checks that an existing one is
/// ours and no link; an open folder of our own is closed to others (mode 0700).
fn private_folder(dir: &Path) -> std::io::Result<()> {
    if let Some(parent) = dir.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    match folder_problem_of(dir)? {
        None => Ok(()),
        Some(OPEN) => std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)),
        Some(why) => Err(refused(dir, why)),
    }
}

/// Writes the token into a NEW file of mode 0600 (never through something already there).
fn write_token(path: &Path, token: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(token.as_bytes())
}

/// Reads one line of at most `MAX_LINE` bytes; `None` at the end of the stream or when the
/// line is too long.
pub(crate) fn read_line_limited<R: BufRead>(r: &mut R, buf: &mut String) -> Option<()> {
    buf.clear();
    let n = r.by_ref().take(MAX_LINE + 1).read_line(buf).ok()?;
    if n == 0 || n as u64 > MAX_LINE {
        return None;
    }
    Some(())
}

/// Removes the socket and token files that programs which are no longer running left behind.
fn remove_stale(dir: &Path) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let pid = name
            .strip_prefix("agent-")
            .and_then(|n| n.strip_suffix(".sock").or_else(|| n.strip_suffix(".token")))
            .and_then(|n| n.parse::<u32>().ok());
        if let Some(pid) = pid
            && !Path::new(&format!("/proc/{pid}")).exists()
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Starts listening in `dir` (made if needed). `name` tells instances apart (the process id).
pub fn serve(dir: &Path, name: &str, backend: Arc<dyn Backend>) -> std::io::Result<Server> {
    private_folder(dir)?;
    remove_stale(dir);
    let socket = dir.join(format!("agent-{name}.sock"));
    let token_file = dir.join(format!("agent-{name}.token"));
    let _ = std::fs::remove_file(&socket);
    let token = random_token()?;
    write_token(&token_file, &token)?;
    let listener = UnixListener::bind(&socket)?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let stop = Arc::new(AtomicBool::new(false));
    let clients = Arc::new(AtomicUsize::new(0));
    let open: Arc<Mutex<Vec<(u64, UnixStream)>>> = Arc::default();
    let thread = {
        let (stop, clients, open) = (stop.clone(), clients.clone(), open.clone());
        std::thread::Builder::new()
            .name("agent-server".into())
            .spawn(move || {
                let mut next_id = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            next_id += 1;
                            let my_id = next_id;
                            if let Ok(keep) = stream.try_clone()
                                && let Ok(mut list) = open.lock()
                            {
                                list.push((my_id, keep));
                            }
                            let (backend, token, clients, open) = (
                                backend.clone(),
                                token.clone(),
                                clients.clone(),
                                open.clone(),
                            );
                            let _ = std::thread::Builder::new()
                                .name("agent-client".into())
                                .spawn(move || {
                                    client(stream, &token, backend.as_ref(), &clients);
                                    // Forget the finished connection.
                                    if let Ok(mut list) = open.lock() {
                                        list.retain(|(id, _)| *id != my_id);
                                    }
                                });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(40));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(200)),
                    }
                }
            })?
    };
    Ok(Server {
        stop,
        clients,
        open,
        socket,
        token_file,
        thread: Some(thread),
    })
}

/// Talks to one client until it goes away.
fn client(stream: UnixStream, token: &str, backend: &dyn Backend, clients: &AtomicUsize) {
    let _ = stream.set_nonblocking(false);
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    // The client must give the token within a few seconds.
    let _ = reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(5)));
    let hello_ok = read_line_limited(&mut reader, &mut line).is_some()
        && serde_json::from_str::<serde_json::Value>(&line)
            .ok()
            .and_then(|v| {
                v.get("hello")
                    .and_then(|t| t.as_str().map(|t| same_token(t, token)))
            })
            == Some(true);
    if !hello_ok {
        let _ = out.write_all(b"{\"ok\":false}\n");
        return;
    }
    if out.write_all(b"{\"ok\":true}\n").is_err() {
        return;
    }
    let _ = reader.get_ref().set_read_timeout(None);
    clients.fetch_add(1, Ordering::Relaxed);
    while read_line_limited(&mut reader, &mut line).is_some() {
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(answer) = handle_message(backend, text)
            && (out.write_all(answer.as_bytes()).is_err()
                || out.write_all(b"\n").is_err()
                || out.flush().is_err())
        {
            break;
        }
    }
    clients.fetch_sub(1, Ordering::Relaxed);
    // The list of open connections holds another handle to the socket, so close it for real.
    let _ = out.shutdown(std::net::Shutdown::Both);
    backend.client_gone();
}
