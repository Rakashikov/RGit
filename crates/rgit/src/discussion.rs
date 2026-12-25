//! What is said about the pull request on the screen.

use gpui_kit::{Context, SharedString, Task};
use rgit_core::Comparison;
use rgit_hosting::{Decision, Place, Project, Request, Result, Review, Thread};

use crate::{
    actions::Saying,
    drafts::{self, Draft, Note},
    hosting,
    session::Account,
    time,
};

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
    /// Remarks that wait. The last one was written last.
    drafts: Vec<Draft>,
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

    /// Everything that is said, with what was not sent yet.
    pub fn threads(&self, comparison: Comparison) -> Vec<Thread> {
        let said = self.review(comparison).map(|review| review.threads.iter());
        let said = said.into_iter().flatten().cloned();
        // The lines of another version would be other lines.
        let draft = self.about(comparison).and_then(|about| {
            let Comparison::Between(base, head) = about.comparison else {
                return None;
            };
            self.draft().filter(|draft| draft.is_about(base, head))
        });
        said.chain(draft.into_iter().flat_map(Draft::threads))
            .collect()
    }

    pub fn drafts(&self) -> &[Draft] {
        &self.drafts
    }

    pub fn restore(&mut self, drafts: Vec<Draft>) {
        self.drafts = drafts;
    }

    fn draft_ix(&self) -> Option<usize> {
        let about = self.about.as_ref()?;
        let page = about.project.page();
        self.drafts
            .iter()
            .position(|draft| draft.project == page && draft.number == about.request.number)
    }

    /// What waits for the request on the screen.
    pub fn draft(&self) -> Option<&Draft> {
        self.drafts.get(self.draft_ix()?)
    }

    pub fn note(&self, id: u64) -> Option<&Note> {
        self.draft()?.remarks.iter().find(|note| note.id == id)
    }

    /// Keeps a remark for later. `false` when the lines it is about are those of another version.
    pub fn keep(&mut self, place: Place, text: String, cx: &mut Context<Self>) -> bool {
        let Some(about) = &self.about else {
            return false;
        };
        let Comparison::Between(base, head) = about.comparison else {
            return false;
        };
        let mut draft = match self.draft_ix() {
            Some(ix) if !self.drafts[ix].is_about(base, head) => return false,
            Some(ix) => self.drafts.remove(ix),
            None => Draft {
                project: about.project.page(),
                number: about.request.number,
                base: base.to_string(),
                head: head.to_string(),
                ..Draft::default()
            },
        };
        draft.add(place, text);
        self.drafts.push(draft);
        let surplus = self.drafts.len().saturating_sub(drafts::KEPT);
        self.drafts.drain(..surplus);
        cx.notify();
        true
    }

    /// Another text for a remark, or none at all.
    pub fn rewrite(&mut self, id: u64, text: Option<String>, cx: &mut Context<Self>) {
        let Some(ix) = self.draft_ix() else {
            return;
        };
        let draft = &mut self.drafts[ix];
        match text {
            Some(text) => {
                let note = draft.remarks.iter_mut().find(|note| note.id == id);
                if let Some(note) = note {
                    note.text = text;
                }
            }
            None => draft.remarks.retain(|note| note.id != id),
        }
        if draft.remarks.is_empty() && draft.text.is_empty() {
            self.drafts.remove(ix);
        }
        cx.notify();
    }

    /// The draft was carried over to another version, unless it has changed since then.
    pub fn moved(&mut self, before: &Draft, now: Draft, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.iter_mut().find(|draft| *draft == before) {
            *draft = now;
            cx.notify();
        }
    }

    /// Sends all remarks with a verdict. What did not arrive stays in the draft.
    pub fn finish(
        &mut self,
        text: String,
        verdict: Decision,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), SharedString>> {
        let Some(About {
            project,
            account,
            request,
            comparison,
            ..
        }) = self.about.clone()
        else {
            return Task::ready(Err("The request is closed".into()));
        };
        let draft = self.draft().cloned().unwrap_or_default();
        let is_ready = match comparison {
            Comparison::Between(base, head) => draft.number == 0 || draft.is_about(base, head),
            _ => false,
        };
        if !is_ready || self.is_sending {
            return Task::ready(Err(
                "Your remarks are still being prepared. Try again".into()
            ));
        }
        // Those without a line are in the text by now.
        let notes = draft.remarks.iter().filter(|note| note.has_line());
        let notes: Vec<_> = notes.cloned().collect();
        let whole = rgit_hosting::Draft {
            remarks: notes
                .iter()
                .map(|note| (note.place(), note.text.clone()))
                .collect(),
            text: text.clone(),
            verdict,
        };
        // Told by the commit the lines were read in, not by what the request has become since.
        let request = Request {
            head: match comparison {
                Comparison::Between(_, head) => head.to_string(),
                _ => request.head,
            },
            ..request
        };
        let (page, number) = (project.page(), request.number);
        let sent = hosting::call(account, cx, move |client| {
            Ok(client.submit(&project, &request, &whole))
        });
        self.is_sending = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let sent = sent.await;
            let (count, has_text, result) = match sent {
                Ok(sent) => (
                    sent.remarks,
                    sent.has_text,
                    sent.trouble
                        .map_or(Ok(()), |error| Err(error.to_string().into())),
                ),
                Err(problem) => (0, false, Err(problem)),
            };
            let _ = this.update(cx, |this, cx| {
                this.is_sending = false;
                let mut drafts = this.drafts.iter();
                let ix = drafts.position(|one| one.project == page && one.number == number);
                if let Some(ix) = ix {
                    let draft = &mut this.drafts[ix];
                    let arrived: Vec<_> = notes.iter().take(count).map(|note| note.id).collect();
                    draft.remarks.retain(|note| {
                        !arrived.contains(&note.id) && (note.has_line() || !has_text)
                    });
                    draft.text = if has_text {
                        String::new()
                    } else {
                        // Remarks without a line are added to it again the next time.
                        let own = draft.remarks.iter().all(Note::has_line);
                        if own {
                            text
                        } else {
                            std::mem::take(&mut draft.text)
                        }
                    };
                    if draft.remarks.is_empty() && draft.text.is_empty() {
                        this.drafts.remove(ix);
                    }
                }
                this.read(cx);
                cx.notify();
            });
            result
        })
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
            // These are settled on this computer, or sent another way.
            _ => Ok(()),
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
