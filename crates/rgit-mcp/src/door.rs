//! The way from an assistant into the open window. The window listens on this computer only, and
//! a key that is new at every start lies in a file beside the settings. Whoever can read that
//! file could change the settings as well.

use std::{
    fs::OpenOptions,
    io::{self, BufRead as _, BufReader, ErrorKind, Read as _, Write as _},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant},
};

use ring::rand::{SecureRandom as _, SystemRandom};
use serde::{Deserialize, Serialize};

pub use crate::plan::Wish;

/// So long the user can think about it.
pub const PATIENCE: Duration = Duration::from_secs(300);
/// The one who knocks speaks at once.
const FIRST_WORDS: Duration = Duration::from_secs(5);
const LONGEST: u64 = 4 * 1024 * 1024;
const AT_ONCE: usize = 16;
const NOT_OPEN: &str = "RGit is not open. Changes go through its window, where the user can see and \
undo them. Ask the user to start RGit.";

#[derive(Serialize, Deserialize)]
struct Address {
    port: u16,
    key: String,
}

#[derive(Serialize, Deserialize)]
struct Message {
    key: String,
    project: PathBuf,
    who: String,
    wish: Wish,
}

/// What comes back: done, or why not.
type Reply = Result<String, String>;

/// Somebody wants something.
pub struct Knock {
    pub project: PathBuf,
    /// What the assistant calls itself.
    pub who: String,
    pub wish: Wish,
    pub answer: Answer,
}

impl Knock {
    /// What has happened to the wish comes out at the other end.
    pub fn new(project: PathBuf, who: String, wish: Wish) -> (Self, Receiver<Reply>) {
        let (reply, replies) = channel();
        let answer = Answer {
            reply,
            state: Arc::default(),
        };
        let knock = Self {
            project,
            who,
            wish,
            answer,
        };
        (knock, replies)
    }
}

/// Tells how it went. Without a word it is a no.
pub struct Answer {
    reply: Sender<Reply>,
    state: Arc<AtomicU8>,
}

const WAITS: u8 = 0;
const BEGUN: u8 = 1;
const GONE: u8 = 2;

/// Leaves the state only once, so that nothing is done after somebody was told it was not.
fn leave_waiting(state: &AtomicU8, new: u8) -> bool {
    let order = Ordering::AcqRel;
    state
        .compare_exchange(WAITS, new, order, Ordering::Acquire)
        .is_ok()
}

impl Answer {
    pub fn say(&self, reply: Reply) {
        let _ = self.reply.send(reply);
    }

    /// Nobody waits for it any more, so nothing should happen either.
    pub fn is_gone(&self) -> bool {
        self.state.load(Ordering::Acquire) == GONE
    }

    /// Call it before anything is changed. When it is false, nothing may happen any more.
    pub fn begin(&self) -> bool {
        leave_waiting(&self.state, BEGUN)
    }
}

/// An open door. It is shut when this goes.
pub struct Door {
    file: PathBuf,
    address: Address,
    is_shut: Arc<AtomicBool>,
}

fn file_beside(session: &Path) -> PathBuf {
    let name = session.file_stem().unwrap_or_default().to_string_lossy();
    session.with_file_name(format!("{name}-door.json"))
}

impl Door {
    /// Listens, and calls `knocked` on another thread for everybody who has the key.
    ///
    /// # Errors
    ///
    /// When nothing can be listened to, or the key cannot be written.
    pub fn open(
        session: &Path,
        knocked: impl Fn(Knock) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut key = [0; 32];
        SystemRandom::new()
            .fill(&mut key)
            .map_err(|_| io::Error::other("the system has no random numbers"))?;
        let address = Address {
            port: listener.local_addr()?.port(),
            key: key.iter().map(|byte| format!("{byte:02x}")).collect(),
        };
        let file = file_beside(session);
        write_privately(&file, &serde_json::to_vec(&address)?)?;
        let is_shut = Arc::new(AtomicBool::new(false));
        let (key, shut) = (address.key.clone(), is_shut.clone());
        let (knocked, guests) = (Arc::new(knocked), Arc::new(AtomicUsize::new(0)));
        std::thread::Builder::new()
            .name("door".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if shut.load(Ordering::Acquire) {
                        return;
                    }
                    let Ok(stream) = stream else {
                        // Such as too many open files. It must not spin.
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    };
                    if guests.load(Ordering::Acquire) >= AT_ONCE {
                        continue;
                    }
                    let guest = Guest(guests.clone());
                    guest.0.fetch_add(1, Ordering::AcqRel);
                    let (key, knocked) = (key.clone(), knocked.clone());
                    let _ = std::thread::Builder::new()
                        .name("guest".into())
                        .spawn(move || {
                            let _ = receive(stream, &key, &*knocked);
                            drop(guest);
                        });
                }
            })?;
        Ok(Self {
            file,
            address,
            is_shut,
        })
    }

    /// Whether assistants still find this window, and not another one or none.
    pub fn is_open(&self) -> bool {
        address(&self.file).is_some_and(|now| now.key == self.address.key)
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.is_shut.store(true, Ordering::Release);
        // Wakes the thread, which then sees that.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.address.port));
        // Another window may have opened its own door since.
        if self.is_open() {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

struct Guest(Arc<AtomicUsize>);

impl Drop for Guest {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn write_privately(file: &Path, text: &[u8]) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let new = file.with_extension("new");
    let _ = std::fs::remove_file(&new);
    options.open(&new)?.write_all(text)?;
    std::fs::rename(new, file)
}

fn address(file: &Path) -> Option<Address> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Takes the same time for every wrong key.
fn is_same(one: &str, other: &str) -> bool {
    let differs = one
        .bytes()
        .zip(other.bytes())
        .fold(0, |all, (a, b)| all | (a ^ b));
    one.len() == other.len() && differs == 0
}

fn receive(stream: TcpStream, key: &str, knocked: &impl Fn(Knock)) -> io::Result<()> {
    stream.set_read_timeout(Some(FIRST_WORDS))?;
    let mut line = Vec::new();
    let mut reader = BufReader::new(stream);
    (&mut reader).take(LONGEST).read_until(b'\n', &mut line)?;
    let mut stream = reader.into_inner();
    let Ok(message) = serde_json::from_slice::<Message>(&line) else {
        return Ok(());
    };
    if !is_same(&message.key, key) {
        return Ok(());
    }
    let (knock, answers) = Knock::new(message.project, message.who, message.wish);
    let state = knock.answer.state.clone();
    knocked(knock);
    stream.set_read_timeout(Some(Duration::from_millis(1)))?;
    let end = Instant::now() + PATIENCE;
    let reply = loop {
        match answers.recv_timeout(Duration::from_millis(200)) {
            Ok(reply) => break reply,
            Err(RecvTimeoutError::Disconnected) => break Err("The user said no.".to_owned()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let has_left = match stream.read(&mut [0]) {
            Ok(count) => count == 0,
            Err(error) => !matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
        };
        // What has begun comes to its end, however long it takes.
        if (has_left || Instant::now() > end) && leave_waiting(&state, GONE) {
            break Err(
                "The user has not answered, so nothing was done. Ask them before you try \
                       again."
                    .into(),
            );
        }
        if has_left {
            return Ok(());
        }
    };
    let mut text = serde_json::to_vec(&reply)?;
    text.push(b'\n');
    stream.write_all(&text)
}

/// Brings a wish to the window and waits for what becomes of it.
///
/// # Errors
///
/// Why it was not done, for the assistant.
pub fn knock(session: &Path, project: &Path, who: String, wish: Wish) -> Reply {
    let address = address(&file_beside(session)).ok_or(NOT_OPEN)?;
    let ask = || -> io::Result<Reply> {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, address.port))?;
        // Longer than the window waits, and than any change takes.
        stream.set_read_timeout(Some(PATIENCE * 2))?;
        let mut text = serde_json::to_vec(&Message {
            key: address.key.clone(),
            project: project.to_owned(),
            who,
            wish,
        })?;
        text.push(b'\n');
        stream.write_all(&text)?;
        let mut line = Vec::new();
        BufReader::new(stream)
            .take(LONGEST)
            .read_until(b'\n', &mut line)?;
        Ok(serde_json::from_slice(&line)?)
    };
    // A window that crashed has left its address behind.
    ask().unwrap_or_else(|error| match error.kind() {
        ErrorKind::ConnectionRefused => Err(NOT_OPEN.into()),
        _ => {
            Err("RGit did not answer. Look at the status to see whether something was done.".into())
        }
    })
}
