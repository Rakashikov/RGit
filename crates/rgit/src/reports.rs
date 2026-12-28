//! What went wrong, for a report that somebody can send. RGit itself sends nothing.
//!
//! Beside the session lie two logs, of this run and of the one before, and a file about the last
//! crash. Passwords and the home folder are taken out before anything is written.

use std::{
    collections::VecDeque,
    fmt::Write as _,
    fs::{File, OpenOptions},
    io::{self, Write},
    panic::PanicHookInfo,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock, PoisonError, TryLockError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Sender, channel},
    },
};

use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Textarea, TextareaState},
        notification::Notification,
        v_flex,
    },
    div,
};
use rgit_core::GitCommand;
use tracing_subscriber::{EnvFilter, Layer as _, fmt, layer::SubscriberExt as _};

use crate::{commands::without_secrets, controls, motion, theme, time};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const SOURCE: &str = env!("CARGO_PKG_REPOSITORY");
/// Lines that go into a report.
const RECENT: usize = 60;
/// A log that grows without end helps nobody.
const MOST: usize = 1024 * 1024;
/// The way to a crash. What is further away is the start of the program.
const FRAMES: usize = 48;

static LINES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static DISK: OnceLock<Sender<String>> = OnceLock::new();
static HAS_CRASHED: AtomicBool = AtomicBool::new(false);

/// The files, by the file of the session.
#[derive(Clone, Debug)]
pub struct Files {
    pub log: PathBuf,
    pub log_before: PathBuf,
    pub crash: PathBuf,
    /// A crash that was told about.
    pub crash_told: PathBuf,
}

impl Files {
    pub fn beside(session: &Path) -> Self {
        let name = session.file_stem().unwrap_or_default().to_string_lossy();
        let file = |what: &str| session.with_file_name(format!("{name}-{what}.txt"));
        Self {
            log: file("log"),
            log_before: file("log-before"),
            crash: file("crash"),
            crash_told: file("crash-told"),
        }
    }
}

/// Before anything else, so that nothing goes wrong unseen.
pub fn begin(session: Option<&Path>) {
    let files = session.map(Files::beside);
    if let Some(files) = files.clone() {
        let (sender, lines) = channel::<String>();
        // The disk can be slow, and what is logged comes from the window, too.
        let writer = std::thread::Builder::new().name("log".into());
        let started = writer.spawn(move || {
            let Ok(mut log) = open_log(&files) else {
                return;
            };
            let mut written = 0;
            for line in lines {
                written += line.len();
                if written > MOST || log.write_all(line.as_bytes()).is_err() {
                    return;
                }
            }
        });
        if started.is_ok() {
            let _ = DISK.set(sender);
        }
    }
    // Only what is ours. GPUI looks for a font that does not exist on purpose, and for graphics
    // debugging tools, and complains about both at every start.
    let usual = || EnvFilter::new("off,rgit=info,rgit_core=info,gpui=error,gpui_component=warn");
    let spoken = EnvFilter::try_from_default_env().unwrap_or_else(|_| usual());
    let kept = fmt::layer().with_ansi(false).with_writer(Line::default);
    let subscriber = tracing_subscriber::registry()
        .with(fmt::layer().with_writer(io::stderr).with_filter(spoken))
        .with(kept.with_filter(usual()));
    if tracing::subscriber::set_global_default(subscriber).is_err() {
        // A test has one already.
        tracing::debug!("the log was begun before");
    }
    watch(files.map(|files| files.crash));
    tracing::info!(version = VERSION, "started");
}

fn open_log(files: &Files) -> io::Result<File> {
    if let Some(folder) = files.log.parent() {
        std::fs::create_dir_all(folder)?;
    }
    if files.log.exists() {
        // Another RGit may still write into it. Then both go on in one file.
        let _ = std::fs::rename(&files.log, &files.log_before);
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&files.log)
}

/// One line of the log on its way.
#[derive(Default)]
struct Line(Vec<u8>);

impl Write for Line {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        let line = clean(&String::from_utf8_lossy(&self.0));
        let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == RECENT {
            lines.pop_front();
        }
        lines.push_back(line.clone());
        drop(lines);
        if let Some(disk) = DISK.get() {
            let _ = disk.send(line);
        }
    }
}

/// Writes down where the program broke, and then lets it break as before.
pub fn watch(crash: Option<PathBuf>) {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        if let Some(crash) = &crash {
            let _ = note(crash, panic);
        }
        before(panic);
    }));
}

fn note(file: &Path, panic: &PanicHookInfo) -> io::Result<()> {
    // The first one is the reason, the others come from it.
    let is_first = !HAS_CRASHED.swap(true, Ordering::SeqCst);
    let text = clean(&describe(panic));
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut options = OpenOptions::new();
    if is_first {
        options.write(true).truncate(true);
    } else {
        options.append(true);
    }
    let mut file = options.create(true).open(file)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

fn describe(panic: &PanicHookInfo) -> String {
    let said = panic
        .payload_as_str()
        .unwrap_or("something without a message");
    let place = panic.location().map(ToString::to_string);
    let thread = std::thread::current();
    let mut text = format!(
        "RGit {VERSION}, {} UTC\n{said}\nat {}\nin {}\n\n",
        time::moment(time::now(), 0),
        place.unwrap_or_default(),
        thread.name().unwrap_or("a thread without a name"),
    );
    let mut count = 0;
    backtrace::trace(|frame| {
        // From the beginning of its file: `tools/where.ps1` finds the name of the function.
        let base = frame.module_base_address().map_or(0, |base| base as usize);
        let _ = writeln!(text, "{:#x}", (frame.ip() as usize).wrapping_sub(base));
        count += 1;
        count < FRAMES
    });
    // The one that breaks may be writing just now.
    let lines = match LINES.try_lock() {
        Ok(lines) => Some(lines),
        Err(TryLockError::Poisoned(lines)) => Some(lines.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    };
    if let Some(lines) = lines {
        text.push('\n');
        text.extend(lines.iter().map(String::as_str));
    }
    text
}

/// Without passwords, and without the name in the path of the home folder.
fn clean(text: &str) -> String {
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME"));
    without_home(&without_secrets(text), &home.unwrap_or_default())
}

fn without_home(text: &str, home: &str) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    if home.len() < 4 {
        return text.to_owned();
    }
    // As Windows writes it, as Git does, and as it looks in quotes.
    let ways = [
        home.replace('\\', "\\\\"),
        home.to_owned(),
        home.replace('\\', "/"),
    ];
    let mut text = text.to_owned();
    for way in ways {
        // Capital letters make no difference in a path. Only ASCII ones change here, so all
        // places stay where they are.
        let (lower, way) = (text.to_ascii_lowercase(), way.to_ascii_lowercase());
        let mut clean = String::with_capacity(text.len());
        let mut from = 0;
        for (at, _) in lower.match_indices(&way) {
            clean.push_str(&text[from..at]);
            clean.push('~');
            from = at + way.len();
        }
        clean.push_str(&text[from..]);
        text = clean;
    }
    text
}

/// The crash of the last time, once.
pub fn last_crash(files: &Files) -> Option<String> {
    let text = std::fs::read(&files.crash).ok()?;
    if let Err(error) = std::fs::rename(&files.crash, &files.crash_told) {
        tracing::warn!(%error, "could not put the crash away");
    }
    Some(String::from_utf8_lossy(&text).into_owned())
}

/// Tells about a crash of the last time, and offers to report it.
pub fn tell(files: Files, window: &mut Window, cx: &mut App) {
    let reading = cx.background_spawn(async move { last_crash(&files) });
    window
        .spawn(cx, async move |cx| {
            let Some(crash) = reading.await else {
                return;
            };
            let _ = cx.update(|window, cx| {
                cx.set_global(LastCrash(crash));
                let note = Notification::warning("RGit crashed last time")
                    .autohide(false)
                    .action(|_, _, cx| {
                        Button::new("report the crash")
                            .link()
                            .label("Look at the report")
                            .on_click(cx.listener(|note, _, window, cx| {
                                note.dismiss(window, cx);
                                open(window, cx);
                            }))
                    });
                window.push_notification(note, cx);
            });
        })
        .detach();
}

struct LastCrash(String);

impl gpui_kit::Global for LastCrash {}

struct Report {
    text: Entity<TextareaState>,
    is_copied: bool,
}

/// Shows everything a report contains. It can be changed, and only the clipboard gets it.
pub fn open(window: &mut Window, cx: &mut App) {
    // "About" makes room for it. Actions from a dialog do not reach the window below.
    window.close_all_dialogs(cx);
    let git = cx.background_spawn(async { GitCommand::version() });
    window
        .spawn(cx, async move |cx| {
            let git = git.await.unwrap_or_else(|_| "not found".to_owned());
            let _ = cx.update(|window, cx| {
                if window.has_active_dialog(cx) {
                    return;
                }
                let words = words(&git, window, cx);
                let view = cx.new(|cx| Report {
                    text: cx.new(|cx| TextareaState::new(window, cx).default_value(words)),
                    is_copied: false,
                });
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog
                        .title("Report a problem")
                        .w(theme::WIDE_DIALOG_WIDTH)
                        .child(view.clone())
                });
            });
        })
        .detach();
}

fn words(git: &str, window: &Window, cx: &App) -> String {
    let mut text = format!(
        "What happened, and what did you do before?\n\n\n\nRGit {VERSION}\nGit {git}\n\
         {} {}, scale {}, animations {:?}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        window.scale_factor(),
        motion::level(cx),
    );
    let mut part = |title: &str, lines: &str| {
        let _ = write!(text, "\n{title}\n```\n{}\n```\n", lines.trim());
    };
    if let Some(LastCrash(crash)) = cx.try_global::<LastCrash>() {
        part("The crash", crash);
    }
    let lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
    if !lines.is_empty() {
        let recent: String = lines.iter().map(String::as_str).collect();
        part("The last lines of the log", &recent);
    }
    text
}

impl Report {
    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value().to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.is_copied = true;
        cx.notify();
    }
}

impl Render for Report {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let quiet = cx.theme().muted_foreground;
        let files = crate::session::default_file().map(|session| Files::beside(&session));
        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(quiet).child(
                "This is all the report contains, and RGit sends it nowhere. Issues on GitHub are \
                 public: take out what others should not read.",
            ))
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(Textarea::new(&self.text).h(theme::REPORT_HEIGHT)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .children(files.map(|files| {
                        controls::tool("report files")
                            .icon(IconName::FolderOpen)
                            .label("Show Log Files")
                            .on_click(move |_, _, cx| cx.reveal_path(&files.log))
                    }))
                    .child(div().flex_1())
                    .child(
                        controls::action("copy report")
                            .icon(if self.is_copied {
                                IconName::Check
                            } else {
                                IconName::Copy
                            })
                            .label("Copy")
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    )
                    .child(
                        controls::action("send report")
                            .primary()
                            .label("Copy and Open GitHub")
                            .tooltip("Paste it into the new issue there")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.copy(cx);
                                cx.open_url(&format!("{SOURCE}/issues/new"));
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_folder_has_no_name() {
        let home = r"C:\Users\Ada Lovelace";
        for (text, clean) in [
            (r"open C:\Users\Ada Lovelace\a.txt", r"open ~\a.txt"),
            ("open c:/users/ada lovelace/Привет", "open ~/Привет"),
            (r#""C:\\Users\\Ada Lovelace\\a""#, r#""~\\a""#),
            ("nothing here", "nothing here"),
        ] {
            assert_eq!(without_home(text, home), clean);
        }
        assert_eq!(without_home("a/b", "/"), "a/b");
        assert_eq!(without_home("a/b", ""), "a/b");
    }
}
