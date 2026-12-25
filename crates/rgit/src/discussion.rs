//! What is said about the pull request on the screen.

use gpui_kit::{Context, SharedString, Task};
use rgit_core::Comparison;
use rgit_hosting::{Project, Request, Result, Review, Thread};

use crate::{actions::Saying, hosting, session::Account, time};

/// Remarks are read again when they are older than this, in seconds.
const FRESH: i64 = 60;

/// The request, and where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct About {
    pub project: Project,
    pub account: Account,
    pub request: Request,
    /// Its changes on this computer.
    pub comparison: Comparison,
    /// Only what is new in it since the last look.
    pub news: Option<Comparison>,
}

#[derive(Default)]
pub struct Discussion {
    about: Option<About>,
    review: Option<Review>,
    trouble: Option<SharedString>,
    read_at: i64,
    reading: Option<Task<()>>,
    /// Something is on its way to the service.
    is_sending: bool,
}

impl Discussion {
    /// Turns to a request. What is known about it stays until it has been read again.
    pub fn begin(&mut self, about: About, cx: &mut Context<Self>) {
        let is_same = self.about.as_ref().is_some_and(|known| {
            known.project == about.project && known.request.number == about.request.number
        });
        if !is_same {
            self.review = None;
            self.trouble = None;
        }
        self.reading = None;
        self.about = Some(about);
        cx.notify();
    }

    pub fn read(&mut self, cx: &mut Context<Self>) {
        let Some(about) = self.about.clone() else {
            return;
        };
        self.read_at = time::now();
        let read = hosting::call(about.account, cx, move |client| {
            client.review(&about.project, &about.request)
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| this.arrived(result, cx));
        }));
    }

    /// Reads it again when it may have changed.
    pub fn look_around(&mut self, cx: &mut Context<Self>) {
        if self.reading.is_none() && time::now() - self.read_at >= FRESH {
            self.read(cx);
        }
    }

    pub fn arrived(&mut self, result: Result<Review, SharedString>, cx: &mut Context<Self>) {
        self.reading = None;
        match result {
            Ok(review) => {
                self.review = Some(review);
                self.trouble = None;
            }
            Err(problem) => self.trouble = Some(problem),
        }
        cx.notify();
    }

    /// The request whose changes these are.
    pub fn about(&self, comparison: Comparison) -> Option<&About> {
        let about = self.about.as_ref();
        about.filter(|about| about.comparison == comparison || about.news == Some(comparison))
    }

    /// Whether these are only its new changes. Their old lines are not those of the request.
    pub fn is_news(&self, comparison: Comparison) -> bool {
        let about = self.about(comparison);
        about.is_some_and(|about| about.comparison != comparison)
    }

    /// Which request it is about.
    pub fn subject(&self) -> Option<(Project, u64)> {
        let about = self.about.as_ref()?;
        Some((about.project.clone(), about.request.number))
    }

    pub fn review(&self, comparison: Comparison) -> Option<&Review> {
        self.about(comparison)?;
        self.review.as_ref()
    }

    /// Why the remarks could not be read.
    pub fn trouble(&self) -> Option<&SharedString> {
        self.trouble.as_ref()
    }

    pub fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// Whoever clicks twice should not say it twice.
    pub fn is_sending(&self) -> bool {
        self.is_sending
    }

    pub fn thread(&self, id: &str) -> Option<&Thread> {
        let threads = &self.review.as_ref()?.threads;
        threads.iter().find(|thread| thread.id == id)
    }

    /// Sends it. What others have said meanwhile comes back with it.
    pub fn say(
        &mut self,
        saying: &Saying,
        text: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), SharedString>> {
        let Some(About {
            project,
            account,
            request,
            ..
        }) = self.about.clone()
        else {
            return Task::ready(Err("The request is closed".into()));
        };
        let thread = match saying {
            Saying::Answer(id) | Saying::Settle(id, _) => match self.thread(id) {
                Some(thread) => Some(thread.clone()),
                None => return Task::ready(Err("This remark is not there any more".into())),
            },
            _ => None,
        };
        let saying = saying.clone();
        let sent = hosting::call(account, cx, move |client| match (&saying, &thread) {
            (Saying::Approve, _) => client.approve(&project, &request),
            (Saying::Refuse, _) => client.refuse(&project, &request, &text),
            (Saying::Settle(_, is_resolved), Some(thread)) => {
                client.settle(&project, &request, thread, *is_resolved)
            }
            (_, Some(thread)) => client.reply(&project, &request, thread, &text),
            (Saying::Remark(place), _) => client.comment(&project, &request, place.as_ref(), &text),
            (Saying::Answer(_) | Saying::Settle(..), None) => Ok(()),
        });
        self.is_sending = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = sent.await;
            let _ = this.update(cx, |this, cx| {
                this.is_sending = false;
                if result.is_ok() {
                    this.read(cx);
                }
                cx.notify();
            });
            result
        })
    }
}
