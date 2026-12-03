//! One running Glimpsfy per user on macOS: a second launch hands its arguments to the first over
//! a socket and exits. Linux and Windows use `tauri-plugin-single-instance`; its macOS socket sits
//! at a fixed name in `/tmp`, where another user can take the name and read every launch.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use glimpsfy_mcp::peer;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Manager, Resource, Wry};

use crate::trace;

/// A launch's arguments are a verb or a URL; anything longer is not one.
const MAX_MESSAGE: u64 = 64 * 1024;
/// A peer that connects and says nothing must not keep later launches waiting.
const READ_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a launch waits for the one holding the lock to listen: it binds right after it takes
/// the lock, or it is quitting and lets the lock go.
const HOLDER_WAIT: Duration = Duration::from_secs(2);
const HOLDER_POLL: Duration = Duration::from_millis(50);

/// What this launch turned out to be.
enum Claim {
    /// This launch holds the lock and is the one Glimpsfy; the listener is an error when the
    /// socket could not be bound, and later launches then find no one to hand over to.
    First(Lock, io::Result<UnixListener>),
    /// Another launch holds the lock; the arguments reached it, or it did not answer in time.
    Forwarded(io::Result<()>),
}

/// The lock whose holder is the one Glimpsfy of this user, and the socket that holder listens on.
/// The kernel lets the lock go with the process, so a run that crashed leaves its socket file but
/// no holder, and only the next holder removes that file.
struct Lock {
    socket: PathBuf,
    _held: File,
}

impl Resource for Lock {}

impl Drop for Lock {
    fn drop(&mut self) {
        // The lock goes after this, with the field: the next holder's socket is never the one removed.
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// The plugin; register it first. A second launch never gets past it.
pub fn plugin(on_launch: fn(&AppHandle, &[String])) -> TauriPlugin<Wry> {
    Builder::new("glimpsfy-single-instance")
        .setup(move |app, _| {
            let arguments: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
            match socket_path(&app.config().identifier).and_then(|path| claim(&path, &arguments)) {
                Ok(Claim::Forwarded(Ok(()))) => std::process::exit(0),
                // The holder is the one Glimpsfy even when it does not listen; a second copy is not opened.
                Ok(Claim::Forwarded(Err(error))) => {
                    trace::log(format!("[glimpsfy] single instance: the running Glimpsfy did not answer: {error}"));
                    std::process::exit(1)
                }
                Ok(Claim::First(lock, listener)) => {
                    app.resources_table().add(lock);
                    match listener {
                        Ok(listener) => {
                            let app = app.clone();
                            std::thread::Builder::new()
                                .name("glimpsfy-single-instance".into())
                                .spawn(move || listen(&listener, |arguments| on_launch(&app, &arguments)))?;
                        }
                        Err(error) => trace::log(format!(
                            "[glimpsfy] single instance: later launches cannot reach this one: {error}"
                        )),
                    }
                }
                // No lock could be taken at all. Better a second copy than an app that does not open.
                Err(error) => trace::log(format!("[glimpsfy] single instance: launching anyway: {error}")),
            }
            Ok(())
        })
        .build()
}

/// In the user's own temporary folder, beside the agents' socket. The identifier keeps a dev
/// build with its own one apart.
fn socket_path(identifier: &str) -> io::Result<PathBuf> {
    Ok(peer::socket_path(false)?.with_file_name(format!("{identifier}.si.sock")))
}

/// Becomes the one Glimpsfy by taking the lock beside `path` and listening there, or hands
/// `arguments` to the launch that holds it. Only the holder looks at the socket file: two launches
/// that find a crashed run's socket together would otherwise remove each other's.
fn claim(path: &Path, arguments: &[String]) -> io::Result<Claim> {
    let folder = path.parent().ok_or_else(|| io::Error::other("the socket has no folder"))?;
    peer::check_folder(folder)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path.with_extension("lock"))?;
    let deadline = Instant::now() + HOLDER_WAIT;
    loop {
        match file.try_lock() {
            // A socket a crashed run left is replaced in `bind`; no other launch touches it now.
            Ok(()) => return Ok(Claim::First(Lock { socket: path.to_owned(), _held: file }, peer::bind(path))),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
        match forward(path, arguments) {
            Err(error)
                if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused)
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(HOLDER_POLL)
            }
            forwarded => return Ok(Claim::Forwarded(forwarded)),
        }
    }
}

fn forward(path: &Path, arguments: &[String]) -> io::Result<()> {
    let mut stream = UnixStream::connect(path)?;
    if !same_user(&stream) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "another user listens on the socket"));
    }
    stream.write_all(&serde_json::to_vec(arguments)?)?;
    stream.shutdown(Shutdown::Write)
}

fn listen(listener: &UnixListener, mut on_launch: impl FnMut(Vec<String>)) {
    for stream in listener.incoming() {
        match stream.and_then(receive) {
            // The probe of another launch's `bind` connects and sends nothing.
            Ok(Some(arguments)) => on_launch(arguments),
            Ok(None) => {}
            Err(error) => trace::log(format!("[glimpsfy] single instance: a launch was not read: {error}")),
        }
    }
}

fn receive(stream: UnixStream) -> io::Result<Option<Vec<String>>> {
    if !same_user(&stream) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "another user connected"));
    }
    match stream.set_read_timeout(Some(READ_TIMEOUT)) {
        // macOS refuses the option once both ends are shut, which a launch that wrote and exited
        // before this accepted leaves; its words are still there and the read cannot block.
        Err(error) if error.raw_os_error() == Some(libc::EINVAL) => {}
        other => other?,
    }
    let mut message = Vec::new();
    stream.take(MAX_MESSAGE).read_to_end(&mut message)?;
    if message.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&message)?))
}

fn same_user(stream: &UnixStream) -> bool {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: getpeereid writes the two ids of a connected Unix socket; getuid cannot fail.
    unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) == 0 && uid == libc::getuid() }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;
    use std::sync::{mpsc, Arc, Barrier};

    use super::*;

    /// Hands what the listener hears to a channel.
    fn hear(listener: UnixListener) -> mpsc::Receiver<Vec<String>> {
        let (heard, launches) = mpsc::channel();
        std::thread::spawn(move || listen(&listener, |arguments| heard.send(arguments).unwrap_or_default()));
        launches
    }

    #[test]
    fn the_socket_is_the_users_alone_and_takes_a_second_launch() {
        let path = socket_path(&format!("glimpsfy-test-{}", std::process::id())).unwrap();
        let Claim::First(lock, listener) = claim(&path, &[]).unwrap() else { panic!("nothing listens yet") };
        assert!(peer::check_folder(path.parent().unwrap()).is_ok());
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(path.with_extension("lock")).unwrap().mode() & 0o777, 0o600);

        let launches = hear(listener.unwrap());
        let arguments = vec!["glimpsfy".to_string(), "capture".to_string(), "--area".to_string()];
        assert!(matches!(claim(&path, &arguments).unwrap(), Claim::Forwarded(Ok(()))));
        assert_eq!(launches.recv_timeout(READ_TIMEOUT).unwrap(), arguments);
        drop(lock);
        let _ = std::fs::remove_file(path.with_extension("lock"));
    }

    #[test]
    fn launches_that_find_a_crashed_runs_socket_together_leave_one_listening() {
        let path = socket_path(&format!("glimpsfy-test-crashed-{}", std::process::id())).unwrap();
        // A run that crashed: its socket file stays, and nothing listens on it.
        drop(UnixListener::bind(&path).unwrap());
        let start = Arc::new(Barrier::new(2));
        let claims = ["a", "b"]
            .map(|name| {
                let (path, start) = (path.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    (name, claim(&path, &[name.to_string()]).unwrap())
                })
            })
            .map(|launch| launch.join().unwrap());

        let (mut first, mut forwarded) = (None, Vec::new());
        for (name, claimed) in claims {
            match claimed {
                Claim::First(lock, listener) => {
                    assert!(first.is_none(), "both launches became the one Glimpsfy");
                    first = Some((lock, listener.unwrap()));
                }
                Claim::Forwarded(result) => {
                    result.unwrap();
                    forwarded.push(name.to_string());
                }
            }
        }
        let (lock, listener) = first.expect("one launch became the one Glimpsfy");
        // The other's arguments reached the listener, so the socket file is still the holder's.
        assert_eq!(hear(listener).recv_timeout(READ_TIMEOUT).unwrap(), forwarded);
        drop(lock);
        let _ = std::fs::remove_file(path.with_extension("lock"));
    }
}
