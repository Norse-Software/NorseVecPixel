//! What `norsevecpixel --mcp-stdio` does: an agent starts it as a subprocess and talks MCP over
//! its standard input and output; the lines are passed on to the socket of the running program.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use crate::server::read_line_limited;

/// Where running programs leave their sockets: `$XDG_RUNTIME_DIR/norsevecpixel`, else
/// `/tmp/norsevecpixel-<user id>`. That second name can be guessed, so the server and the bridge
/// only use it when it is a folder of this user that nobody else can open and no link
/// (`check_folder`); someone who made it first can block agents, but never read or answer them.
pub fn socket_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
    {
        return d.join("norsevecpixel");
    }
    let uid = std::fs::metadata("/proc/self").map_or(0, |m| m.uid());
    PathBuf::from(format!("/tmp/norsevecpixel-{uid}"))
}

/// Refuses a socket folder that is a link, belongs to another user or is open to others: its
/// sockets and tokens could be someone else's.
pub(crate) fn check_folder(dir: &Path) -> Result<(), String> {
    match crate::server::folder_problem_of(dir) {
        Ok(None) => Ok(()),
        Ok(Some(why)) => Err(crate::server::refused(dir, why).to_string()),
        Err(e) => Err(format!("{}: {e}", dir.display())),
    }
}

/// The token next to `socket`, read only from a plain file (no link) of this user.
fn token_for(socket: &Path) -> Option<String> {
    let name = socket.file_name()?.to_str()?.strip_suffix(".sock")?;
    let file = socket.with_file_name(format!("{name}.token"));
    let meta = std::fs::symlink_metadata(&file).ok()?;
    let me = crate::server::my_uid().ok()?;
    if !meta.file_type().is_file() || meta.uid() != me || meta.len() > 256 {
        return None;
    }
    std::fs::read_to_string(file)
        .ok()
        .map(|t| t.trim().to_string())
}

/// The socket of a running program and its token: the one named by the environment variable
/// `NORSEVECPIXEL_AGENT_SOCKET`, else the
/// newest one whose program is still running.
pub fn find_socket() -> Result<(PathBuf, String), String> {
    if let Some(p) = std::env::var_os("NORSEVECPIXEL_AGENT_SOCKET").map(PathBuf::from) {
        let token = token_for(&p)
            .ok_or("no token file next to the socket in NORSEVECPIXEL_AGENT_SOCKET")?;
        return Ok((p, token));
    }
    let dir = socket_dir();
    if dir.exists() || dir.is_symlink() {
        check_folder(&dir)?;
    }
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&dir)
        .map_err(|_| {
            format!(
                "no Norse Vecpixel is listening for agents ({} does not exist)",
                dir.display()
            )
        })?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let pid = name
                .strip_prefix("agent-")
                .and_then(|n| n.strip_suffix(".sock"))
                .and_then(|n| n.parse::<u32>().ok());
            pid.is_some_and(|pid| Path::new(&format!("/proc/{pid}")).exists())
        })
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    found.sort();
    let (_, path) = found.pop().ok_or(
        "Norse Vecpixel is not running with agent control on. Start it and switch on \
         Preferences > Agents > Let agents control this program",
    )?;
    let token = token_for(&path).ok_or("the token file is missing")?;
    Ok((path, token))
}

/// Connects to the socket and passes lines between it and `input`/`output` until either side
/// closes.
pub fn bridge<R, W>(socket: &Path, token: &str, input: R, mut output: W) -> std::io::Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    let stream = UnixStream::connect(socket)?;
    let mut to_program = stream.try_clone()?;
    let mut from_program = BufReader::new(stream.try_clone()?);
    writeln!(to_program, "{}", serde_json::json!({"hello": token}))?;
    let mut line = String::new();
    read_line_limited(&mut from_program, &mut line).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::ConnectionAborted,
            "the program did not answer",
        )
    })?;
    if !line.contains("true") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the program refused the connection",
        ));
    }
    let writer = std::thread::spawn(move || {
        let mut input = input;
        let mut buf = String::new();
        while read_line_limited(&mut input, &mut buf).is_some() {
            if to_program.write_all(buf.trim_end().as_bytes()).is_err()
                || to_program.write_all(b"\n").is_err()
                || to_program.flush().is_err()
            {
                break;
            }
        }
        let _ = to_program.shutdown(std::net::Shutdown::Write);
    });
    while read_line_limited(&mut from_program, &mut line).is_some() {
        output.write_all(line.trim_end().as_bytes())?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = writer.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::tests::Fake;
    use std::sync::Arc;
    use std::time::Duration;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvp-mcp-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_client_with_the_token_can_talk_and_others_cannot() {
        let dir = temp("talk");
        let server = crate::serve(&dir, "1", Arc::new(Fake)).expect("serves");
        let token = std::fs::read_to_string(dir.join("agent-1.token")).unwrap();
        // The files are private.
        use std::os::unix::fs::PermissionsExt;
        for f in ["agent-1.sock", "agent-1.token"] {
            let mode = std::fs::metadata(dir.join(f)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{f}");
        }
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );

        // Wrong token: refused.
        let mut bad = UnixStream::connect(server.socket()).unwrap();
        writeln!(bad, r#"{{"hello":"wrong"}}"#).unwrap();
        let mut r = BufReader::new(bad);
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert!(line.contains("false"));

        // Right token: the whole conversation, through the bridge.
        let input = std::io::Cursor::new(
            concat!(
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#, "\n",
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, "\n",
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"echo","arguments":{"text":"hello"}}}"#, "\n",
            )
            .as_bytes()
            .to_vec(),
        );
        let out = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        struct Sink(Arc<std::sync::Mutex<Vec<u8>>>);
        impl Write for Sink {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        bridge(
            server.socket(),
            &token,
            BufReader::new(input),
            Sink(out.clone()),
        )
        .unwrap();
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "the notification gets no answer: {text}");
        assert!(lines[0].contains("protocolVersion"));
        assert!(lines[1].contains("hello"));
        // Give the client thread a moment to count itself out.
        for _ in 0..50 {
            if server.connected() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(server.connected(), 0);
        let socket = server.socket().to_path_buf();
        server.stop();
        assert!(!socket.exists(), "the socket is removed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_of_programs_that_are_gone_are_cleaned_up_at_the_next_start() {
        let dir = temp("stale");
        std::fs::create_dir_all(&dir).unwrap();
        // A process id that cannot be running (beyond the kernel's limit).
        std::fs::write(dir.join("agent-4294967290.sock"), "").unwrap();
        std::fs::write(dir.join("agent-4294967290.token"), "x").unwrap();
        std::fs::write(dir.join("other.txt"), "keep").unwrap();
        let server = crate::serve(&dir, "7", Arc::new(Fake)).unwrap();
        assert!(!dir.join("agent-4294967290.sock").exists());
        assert!(!dir.join("agent-4294967290.token").exists());
        assert!(dir.join("other.txt").exists(), "other files are left alone");
        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreachable_program_gives_a_helpful_error() {
        let dir = temp("none");
        // Point the lookup at an empty place through the explicit variable is not possible
        // without changing the environment, so test the socket-less connect directly.
        let err = bridge(
            &dir.join("nope.sock"),
            "x",
            BufReader::new(std::io::empty()),
            Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(
            err.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
        ));
    }

    #[test]
    fn disconnect_all_closes_clients_and_a_giant_line_is_refused() {
        let dir = temp("giant");
        let server = crate::serve(&dir, "2", Arc::new(Fake)).expect("serves");
        let token = std::fs::read_to_string(dir.join("agent-2.token")).unwrap();
        let mut c = UnixStream::connect(server.socket()).unwrap();
        writeln!(c, r#"{{"hello":"{token}"}}"#).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert!(line.contains("true"));
        server.disconnect_all();
        line.clear();
        let n = r.read_line(&mut line).unwrap_or(0);
        assert_eq!(n, 0, "the connection was closed");
        drop(c);
        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_socket_folder_that_is_a_link_is_refused() {
        let real = temp("link-real");
        std::fs::create_dir_all(&real).unwrap();
        let link = temp("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let err = crate::serve(&link, "3", Arc::new(Fake))
            .err()
            .expect("a linked folder must be refused");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(
            !real.join("agent-3.token").exists(),
            "nothing written through the link"
        );
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_dir_all(&real);
    }

    #[test]
    fn an_open_folder_of_our_own_is_made_private_and_files_are_new() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("open");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        // Something left a link where the token file goes: it must not be written through.
        let victim = temp("victim");
        std::fs::write(&victim, "keep").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("agent-4.token")).unwrap();
        let server = crate::serve(&dir, "4", Arc::new(Fake)).expect("serves");
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
        let meta = std::fs::symlink_metadata(dir.join("agent-4.token")).unwrap();
        assert!(meta.file_type().is_file());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        server.stop();
        let _ = std::fs::remove_file(&victim);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_is_private_only_when_it_is_ours_closed_and_no_link() {
        use crate::server::folder_problem;
        assert_eq!(folder_problem(true, false, 1000, 0o700, 1000), None);
        assert!(
            folder_problem(true, true, 1000, 0o700, 1000).is_some(),
            "link"
        );
        assert!(
            folder_problem(false, false, 1000, 0o700, 1000).is_some(),
            "not a folder"
        );
        assert!(
            folder_problem(true, false, 1001, 0o700, 1000).is_some(),
            "other user"
        );
        assert!(
            folder_problem(true, false, 1000, 0o755, 1000).is_some(),
            "open"
        );
        assert!(
            folder_problem(true, false, 1000, 0o720, 1000).is_some(),
            "group write"
        );
    }

    #[test]
    fn tokens_compare_in_constant_time_and_need_a_random_source() {
        use crate::server::{same_token, token_from};
        assert!(same_token("abcd", "abcd"));
        assert!(!same_token("abcd", "abce"));
        assert!(!same_token("abcd", "abc"));
        assert!(!same_token("", "a"));
        let missing = temp("no-random");
        assert!(token_from(&missing).is_err(), "no weak fallback token");
        let t = token_from(Path::new("/dev/urandom")).unwrap();
        assert_eq!(t.len(), 32);
        assert!(t.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[test]
    fn the_bridge_does_not_trust_a_folder_of_someone_else_or_a_link() {
        let real = temp("bridge-real");
        std::fs::create_dir_all(&real).unwrap();
        let link = temp("bridge-link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(crate::bridge::check_folder(&link).is_err());
        assert!(crate::bridge::check_folder(&real).is_err(), "0755 folder");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(crate::bridge::check_folder(&real).is_ok());
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_dir_all(&real);
    }
}
