//! One running copy of a desktop app: a second launch hands its files to the first and leaves.

use std::env;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{self, Path, PathBuf};
use std::str;
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use super::{files_in, opened};
use crate::files::app_local_data_dir;

/// How long one launch waits on the other.
const PATIENCE: Duration = Duration::from_secs(2);
/// How long a launch tries to reach a copy that has the lock, which may be just starting.
const STARTING: Duration = Duration::from_secs(5);
/// How long one try to connect takes at most.
const CONNECT: Duration = Duration::from_millis(200);
/// The file a running copy leaves its port and token in.
const WORD: &str = "instance";

static LOCK: OnceLock<File> = OnceLock::new();

/// Whether this is the one running copy of the app. False means a copy was running and has this
/// launch's files, with [`crate::WindowEvent::OpenRequested`], so exit. Call it early in `main`,
/// after [`set_identity`](super::set_identity). When it cannot tell, it says true: two copies beat
/// none.
///
/// ```no_run
/// aurea::app::set_identity(aurea::identity!());
/// if !aurea::app::single_instance() {
///     return;
/// }
/// ```
pub fn single_instance() -> bool {
    let Some(dir) = app_local_data_dir() else {
        return true;
    };
    let paths = files_in(env::args_os().skip(1))
        .iter()
        .map(|path| absolute(path))
        .collect();
    allow_foreground();
    match claim(&dir) {
        Ok(Some(lock)) => {
            // held until the process ends, however it ends.
            let _ = LOCK.set(lock);
            if let Err(error) = serve(&dir.join(WORD), opened) {
                log::warn!("single instance: {error}");
            }
            true
        }
        Ok(None) => hand_over_soon(&dir.join(WORD), &paths).is_err(),
        Err(error) => {
            log::warn!("single instance: {error}");
            true
        }
    }
}

/// Takes the lock on being the running copy; `None` when another copy has it. The system lets go
/// when the holder ends, so a crash leaves nothing behind.
fn claim(dir: &Path) -> io::Result<Option<File>> {
    fs::create_dir_all(dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("instance.lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// [`hand_over`], giving a copy that has only just taken the lock time to start listening.
fn hand_over_soon(file: &Path, paths: &Vec<PathBuf>) -> io::Result<()> {
    let start = Instant::now();
    loop {
        let result = hand_over(file, paths);
        if result.is_ok() || start.elapsed() >= STARTING {
            return result;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// This launch is what the user just did, so it may pass the foreground on to the running copy.
#[cfg(windows)]
fn allow_foreground() {
    const ANY_PROCESS: u32 = u32::MAX;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn AllowSetForegroundWindow(process: u32) -> i32;
    }
    unsafe { AllowSetForegroundWindow(ANY_PROCESS) };
}

#[cfg(not(windows))]
fn allow_foreground() {}

/// `path` from anywhere: the other copy has its own working folder.
fn absolute(path: &Path) -> PathBuf {
    path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Gives `paths` to the copy `file` names; an error when there is none.
fn hand_over(file: &Path, paths: &Vec<PathBuf>) -> io::Result<()> {
    let text = fs::read_to_string(file)?;
    let (port, token) = text
        .split_once('\n')
        .and_then(|(port, token)| Some((port.parse::<u16>().ok()?, token)))
        .ok_or(io::ErrorKind::InvalidData)?;
    // Windows retries a closed port for seconds, and an old file can name one.
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, CONNECT)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut message = format!("{token}\n");
    for path in paths {
        message.push_str(&escape(path));
        message.push('\n');
    }
    stream.write_all(message.as_bytes())?;
    stream.shutdown(Shutdown::Write)?;
    // a port another program reuses after a crash answers nothing like this.
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    if answer == "ok" {
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

/// Listens for later launches, whose files go to `deliver`, and leaves word in `file`.
fn serve(file: &Path, deliver: fn(Vec<PathBuf>)) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let token = token()?;
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    write_private(file, &format!("{}\n{token}", listener.local_addr()?.port()))?;
    thread::Builder::new()
        .name("aurea-single-instance".to_owned())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if let Err(error) = receive(stream, &token, deliver) {
                    log::debug!("single instance: {error}");
                }
            }
        })?;
    Ok(())
}

/// Takes one launch's files, if it knows the token, and tells it they arrived.
fn receive(mut stream: TcpStream, token: &str, deliver: fn(Vec<PathBuf>)) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    if lines.next().transpose()?.as_deref() != Some(token) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    deliver(
        lines
            .map(|line| line.map(|line| unescape(&line)))
            .collect::<io::Result<_>>()?,
    );
    stream.write_all(b"ok")
}

/// A path as one line: its bytes, with anything but `[A-Za-z0-9/-._~]` as `%XX`, so a newline
/// or a name that is not UTF-8 survives.
fn escape(path: &Path) -> String {
    let mut out = String::new();
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The path [`escape`] wrote. Malformed escapes are kept as they are.
fn unescape(line: &str) -> PathBuf {
    let bytes = line.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|hex| str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            _ => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    path_from_bytes(out)
}

#[cfg(unix)]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}

/// A token only someone who can read the file knows, so others on this machine cannot open files.
/// 128 bits from the OS's secure random source.
fn token() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    random(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(unix)]
fn random(out: &mut [u8]) -> io::Result<()> {
    File::open("/dev/urandom")?.read_exact(out)
}

#[cfg(windows)]
fn random(out: &mut [u8]) -> io::Result<()> {
    use std::os::raw::c_void;
    use std::ptr::null_mut;

    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 2;
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(algorithm: *mut c_void, buffer: *mut u8, len: u32, flags: u32) -> i32;
    }
    let len = u32::try_from(out.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: `out` is writable for `len` bytes; no algorithm handle with the system RNG flag.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            out.as_mut_ptr(),
            len,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!("BCryptGenRandom: {status:#x}")))
    }
}

#[cfg(unix)]
fn write_private(file: &Path, text: &str) -> io::Result<()> {
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;
    let mut out = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)?;
    out.write_all(text.as_bytes())
}

#[cfg(not(unix))]
fn write_private(file: &Path, text: &str) -> io::Result<()> {
    fs::write(file, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process;
    use std::sync::Mutex;

    static GOT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    fn got(paths: Vec<PathBuf>) {
        GOT.lock().expect("got").extend(paths);
    }

    #[test]
    fn tokens_are_32_hex_digits_and_differ() {
        let (a, b) = (token().expect("token"), token().expect("token"));
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    fn file(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("aurea-instance-{}", process::id()));
        dir.join(name)
    }

    #[test]
    fn only_one_holds_the_lock_and_it_lets_go() {
        let dir = file("lock");
        let first = claim(&dir).expect("claim");
        assert!(first.is_some());
        assert!(claim(&dir).expect("claim").is_none(), "taken");
        drop(first);
        assert!(claim(&dir).expect("claim").is_some(), "free again");
    }

    #[test]
    fn a_launch_waits_for_a_copy_just_starting() {
        let word = file("soon");
        let late = word.clone();
        let starting = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            serve(&late, got).expect("serve");
        });
        let path = PathBuf::from("/late/a.doc");
        hand_over_soon(&word, &vec![path.clone()]).expect("hand over");
        starting.join().expect("thread");
        assert!(GOT.lock().expect("got").contains(&path));
    }

    #[test]
    fn no_copy_means_no_hand_over() {
        assert!(hand_over(&file("none"), &Vec::new()).is_err());
    }

    #[test]
    fn a_second_launch_hands_its_files_to_the_first() {
        let word = file("word");
        serve(&word, got).expect("serve");
        let path = PathBuf::from("/some where/a.doc");
        hand_over(&word, &vec![path.clone()]).expect("hand over");
        assert!(GOT.lock().expect("got").contains(&path));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_keeps_its_bytes_and_newlines() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let word = file("bytes");
        serve(&word, got).expect("serve");
        let path = PathBuf::from(OsStr::from_bytes(b"/bytes/caf\xe9\nnext.txt"));
        hand_over(&word, &vec![path.clone()]).expect("hand over");
        assert!(GOT.lock().expect("got").contains(&path));
    }

    #[test]
    fn escaped_paths_come_back_unchanged() {
        let path = PathBuf::from("/a b/ü%20 (1).doc");
        assert_eq!(unescape(&escape(&path)), path);
    }

    #[test]
    fn a_wrong_token_opens_nothing() {
        let word = file("token");
        serve(&word, |_| panic!("opened")).expect("serve");
        let text = fs::read_to_string(&word).expect("word");
        let port = text.split_once('\n').expect("port").0;
        fs::write(&word, format!("{port}\nwrong")).expect("write");
        assert!(hand_over(&word, &vec![PathBuf::from("a")]).is_err());
    }

    #[test]
    fn a_stale_file_is_no_copy() {
        let word = file("stale");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let port = listener.local_addr().expect("port").port();
        drop(listener);
        fs::create_dir_all(word.parent().expect("dir")).expect("dir");
        fs::write(&word, format!("{port}\ntoken")).expect("write");
        assert!(hand_over(&word, &Vec::new()).is_err());
    }
}
