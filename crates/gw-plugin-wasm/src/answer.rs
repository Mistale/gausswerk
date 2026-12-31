//! Answers from a plugin, done after the call that asked for them.
//!
//! No call into a plugin is waited for: each is made on the plugin's
//! thread (see `calls.rs`), which sends its answer to a channel and wakes
//! the UI, and what asked checks the channel each frame.
//!
//! - A menu item's or a panel's event's answer (what it returned, and the
//!   edits and job it asked for while it ran) goes to the plugin's frame
//!   hook ([`WasmFrameHook`]), which makes its edits, as it does a tool's
//!   hits'.
//! - A view, an overlay, a tool's options and the plugin's settings are
//!   asked for again when what they show may have changed ([`Asking`]),
//!   and the last answer is used meanwhile.
//! - A tool takes its own answers while it's active (it alone can draw
//!   its marks, start its stroke), and leaves those still to come to the
//!   frame hook when it's deactivated, which makes their edits only.
//!
//! The user may edit while a plugin works, so an answer may come for an
//! older revision of the document. Its edits are made against the document
//! as it is then, with the revision the call saw as their base: one an undo since made stale is
//! refused (`History::apply`). One made on another document (a file opened
//! since) is dropped.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Weak, mpsc};

use gw_plugin_api::gw_core::{Base, Document};
use gw_plugin_api::{EditorContext, FrameHook, Notice, Request, RequestId, egui};

use crate::cause::Cause;
use crate::engine::Store;
use crate::host::State;
use crate::job::JobRequest;
use crate::requests::{Answered, Ask};
use crate::seen::Seen;
use crate::views::DrawnViews;
use crate::{Action, CallError, Instance, Owner, app_control, edit, job};

/// What a call that may edit gave: what it returned, and what it asked of
/// the host while it ran.
pub(crate) struct Reply {
    pub actions: Vec<Action>,
    pub edits: Vec<edit::Labeled>,
    /// What the preview it opened shows (see `preview.rs`).
    pub preview: Option<edit::Shown>,
    pub job: Option<JobRequest>,
    /// What it asked of the app.
    pub requests: Vec<app_control::Request>,
    /// The GPU work, views and dialogs it asked for, with the ids the plugin
    /// was given.
    pub asks: Vec<(u64, Ask)>,
    /// The document the call was made on, as it was.
    pub base: Base,
}

impl Reply {
    /// What the call made on `base` asked for, taken out of `store`, so the
    /// next call starts with none.
    pub(crate) fn take(base: Base, store: &mut Store<State>) -> Self {
        Self {
            actions: edit::take_actions(store),
            edits: edit::take(store),
            preview: edit::take_preview(store),
            job: job::take(store),
            requests: app_control::take(store),
            asks: crate::requests::take(store),
            base,
        }
    }

    /// Makes its edits one undo step named `name` (or the one edit's own,
    /// if there's one).
    pub(crate) fn one_step(&mut self, name: &str) {
        let edits = std::mem::take(&mut self.edits);
        self.edits.extend(edit::together(name, edits));
    }

    /// Whether some of what it asks for is turned away while edits can't be
    /// made. A selection by a filter goes on with the one previewed.
    pub(crate) fn needs_edits(&self) -> bool {
        let replaces = |shown: &edit::Shown| {
            shown.replaces.is_some() && matches!(shown.what, edit::What::Edits(_))
        };
        !self.edits.is_empty()
            || self.job.is_some()
            || self.preview.as_ref().is_some_and(replaces)
            || self.requests.iter().any(app_control::Request::needs_edits)
    }

    /// Whether it's for `doc`: not made on a document since closed. Its
    /// edits would be worked out on another scene.
    pub(crate) fn is_for(&self, doc: &Document) -> bool {
        self.base.document == doc.id()
    }
}

/// Whose call it was.
#[derive(Clone, Debug)]
pub(crate) struct Caller {
    /// The panel or tool, which what's kept for it (a preview, a run) goes
    /// by: a tool, a panel and a menu item may share a name. `None` for a
    /// menu item or `on-event`, for which nothing is kept.
    pub owner: Option<Owner>,
    /// A menu item's label, a panel's title or a tool's name: it tags a
    /// failure, and names the undo step of a `one_step` answer.
    pub name: String,
    /// What had it made, which goes on to the `answered` of what it asks.
    pub cause: Cause,
}

impl Caller {
    pub(crate) fn menu_item(label: &str) -> Self {
        Self {
            owner: None,
            name: label.to_owned(),
            cause: Cause::User,
        }
    }

    /// The `on-event` of the plugin called `name`, for what `cause` says.
    pub(crate) fn event(name: &str, cause: Cause) -> Self {
        Self {
            cause,
            ..Self::menu_item(name)
        }
    }

    /// The panel or tool `owner`, called `name`.
    pub(crate) fn of(owner: &Owner, name: &str) -> Self {
        Self {
            owner: Some(owner.clone()),
            name: name.to_owned(),
            cause: Cause::User,
        }
    }

    /// The panel's id, if it's one.
    pub(crate) fn panel_id(&self) -> Option<&str> {
        match &self.owner {
            Some(Owner::Panel(id)) => Some(id),
            _ => None,
        }
    }
}

/// An answer for the frame hook to do.
pub(crate) struct Answer {
    pub from: Caller,
    pub reply: Result<Reply, CallError>,
    /// Its edits and selections are made as one undo step, as a tool's
    /// hits are.
    pub one_step: bool,
    /// It's a command panel's run ([`Instance::ask_run`]).
    pub run: bool,
    /// Of a tool's hits: dropped with the answer, which tells the tool that
    /// it's done ([`Answers::deliver_hits`]).
    pub undone: Option<Arc<()>>,
}

/// The answers the frame hook hasn't done yet, in the order their calls
/// were made.
pub(crate) struct Answers {
    send: mpsc::Sender<Answer>,
    receive: mpsc::Receiver<Answer>,
    /// The oldest, put back until edits can be made.
    waiting: RefCell<Option<Answer>>,
}

impl Answers {
    pub(crate) fn new() -> Self {
        let (send, receive) = mpsc::channel();
        Self {
            send,
            receive,
            waiting: RefCell::default(),
        }
    }

    pub(crate) fn send(&self, answer: Answer) {
        // The receiver lives as long as the sender: it's in `self` too.
        let _ = self.send.send(answer);
    }

    /// What sends the reply to a call (from `from`) as an answer, on the
    /// plugin's thread.
    pub(crate) fn deliver(
        &self,
        from: &Caller,
        one_step: bool,
    ) -> impl FnOnce(Result<Reply, CallError>) + Send + 'static {
        self.deliver_as(from, one_step, false, None)
    }

    /// As [`Self::deliver`], for the hits given to the tool `from`, made one
    /// step. What's returned beside it can be upgraded until the answer is
    /// done, or won't come.
    pub(crate) fn deliver_hits(
        &self,
        from: &Caller,
    ) -> (
        impl FnOnce(Result<Reply, CallError>) + Send + 'static,
        Weak<()>,
    ) {
        let undone = Arc::new(());
        let until_done = Arc::downgrade(&undone);
        (self.deliver_as(from, true, false, Some(undone)), until_done)
    }

    /// As [`Self::deliver`], for the run of the command `from`.
    pub(crate) fn deliver_run(
        &self,
        from: &Caller,
    ) -> impl FnOnce(Result<Reply, CallError>) + Send + 'static {
        self.deliver_as(from, false, true, None)
    }

    fn deliver_as(
        &self,
        from: &Caller,
        one_step: bool,
        run: bool,
        undone: Option<Arc<()>>,
    ) -> impl FnOnce(Result<Reply, CallError>) + Send + 'static {
        let (send, from) = (self.send.clone(), from.clone());
        move |reply| {
            // Dropped if the instance has gone meanwhile.
            let _ = send.send(Answer {
                from,
                reply,
                one_step,
                run,
                undone,
            });
        }
    }

    /// The oldest answer not done yet, if one has come. Never waits.
    fn next(&self) -> Option<Answer> {
        (self.waiting.take()).or_else(|| self.receive.try_recv().ok())
    }

    /// Puts back `answer`, the last [`Self::next`] gave.
    fn put_back(&self, answer: Answer) {
        self.waiting.replace(Some(answer));
    }
}

/// The answer to one call, still to come: the receiving end of a channel
/// the call sends it to.
pub(crate) struct Pending<T>(mpsc::Receiver<T>);

/// A call's answer still to come, and what the call hands it to, which
/// goes with it to the plugin's thread.
pub(crate) fn pending<T: Send + 'static>() -> (impl FnOnce(T) + Send + 'static, Pending<T>) {
    let (send, receive) = mpsc::channel();
    // An answer no one waits for any more (its receiver dropped) is
    // dropped too.
    let deliver = move |answer| {
        let _ = send.send(answer);
    };
    (deliver, Pending(receive))
}

impl<T> Pending<T> {
    /// An answer that's there at once.
    pub(crate) fn ready(answer: T) -> Self {
        let (send, receive) = mpsc::channel();
        let _ = send.send(answer);
        Self(receive)
    }

    /// The answer, if it has come (and wasn't taken). Never waits.
    pub(crate) fn try_take(&self) -> Option<T> {
        self.0.try_recv().ok()
    }

    /// Waits for the answer: only for [`crate::WasmPlugin`]'s calls that
    /// return one, not the app's. `None` if it never comes (the plugin's
    /// thread stopped).
    pub(crate) fn wait(self) -> Option<T> {
        self.0.recv().ok()
    }
}

/// A call asked again whenever what its answer depends on (its key: the
/// document's revision, the plugin's changes) moves on, one at a time: a
/// panel's view, its overlay, a tool's options, the plugin's settings.
pub(crate) struct Asking<K, T> {
    /// The key of the last call asked.
    asked: Option<K>,
    waiting: Option<Pending<T>>,
}

impl<K: PartialEq, T> Default for Asking<K, T> {
    fn default() -> Self {
        Self {
            asked: None,
            waiting: None,
        }
    }
}

impl<K: PartialEq, T> Asking<K, T> {
    /// Asks (`ask`) for `key`, unless the last call was for it or one is
    /// still waiting: then it's asked once that one's answer has come.
    pub(crate) fn ask_for(&mut self, key: K, ask: impl FnOnce() -> Pending<T>) {
        if self.waiting.is_none() && self.asked.as_ref() != Some(&key) {
            self.asked = Some(key);
            self.waiting = Some(ask());
        }
    }

    /// The answer of the call waiting, once it has come.
    pub(crate) fn answer(&mut self) -> Option<T> {
        let answer = self.waiting.as_ref()?.try_take()?;
        self.waiting = None;
        Some(answer)
    }

    /// Asks again at the next [`Self::ask_for`], whatever its key. An
    /// answer still to come is dropped.
    pub(crate) fn again(&mut self) {
        self.asked = None;
        self.waiting = None;
    }
}

impl Instance {
    /// Does the answers that have come, in the order their calls were made.
    /// They wait while edits can't be made (they'd be dropped), and after
    /// one that starts a job, which keeps them from being made until it
    /// ends. View-only menu items' don't wait, nor what goes on with a
    /// filter's preview ([`Self::next_answer`]).
    ///
    /// From the frame hook, or from a tool with a preview: that of a tool
    /// made a command keeps everyone else's edits from being made, the
    /// hook's too, so the run that ends it would wait for good.
    pub(crate) fn do_answers(&self, ui: &egui::Context, ctx: &mut EditorContext<'_>) {
        // A copy of the reference, so `doc` doesn't borrow `ctx`. The
        // frame's edits are made after it, one after the other, each against
        // the document as those before it left it.
        let doc = ctx.document();
        while let Some(answer) = self.next_answer(ui, ctx) {
            let from = &answer.from;
            if answer.run {
                let failed = answer.reply.as_ref().err();
                // As the app words a command's failed job.
                let failed =
                    failed.map(|e| format!("{} failed; nothing was changed. {e}", from.name));
                if let Some(why) = &failed {
                    ctx.notify(Notice::Error, why.clone());
                }
                self.run_answered(from, failed);
            }
            match answer.reply {
                Ok(reply) if !reply.is_for(doc) => {
                    log::info!("{}: dropped an answer for a closed document", from.name);
                }
                Ok(mut reply) if answer.one_step => {
                    self.hear_preview(from, &mut reply);
                    self.keep_tints(Some(from), doc, &mut reply.actions);
                    let Reply {
                        actions,
                        edits,
                        requests,
                        base,
                        ..
                    } = reply;
                    let done = edit::outcome(&from.name, actions, edits);
                    if let Some(edit) = done.edit {
                        self.make(edit, base, ctx);
                    }
                    if let Some(status) = done.status {
                        ctx.say(status);
                    }
                    // After the edit, as the GPU work is about the
                    // document it leaves.
                    for action in done.gpu {
                        self.apply_gpu(action, ctx);
                    }
                    for request in requests {
                        app_control::apply(request, ctx);
                    }
                }
                Ok(mut reply) => {
                    self.hear_preview(from, &mut reply);
                    self.keep_tints(Some(from), doc, &mut reply.actions);
                    // Asked for by the frame hook, after the answers.
                    self.keep_asks(from, &mut reply);
                    // Set by the panel, next frame.
                    if self.keep_panel_colors(from, &mut reply) {
                        ui.request_repaint();
                    }
                    if self.finish(from, reply, ctx) {
                        break;
                    }
                }
                Err(_) if answer.run => {}
                Err(e) => ctx.say(format!("{}: {e}", from.name)),
            }
            drop(answer.undone);
        }
        // After the edits, so that framing the selection frames what a call
        // before it selected.
        while let Some(Answer { from, reply, .. }) = self.shows.next() {
            match reply {
                Ok(mut reply) if reply.is_for(doc) => {
                    self.keep_tints(Some(&from), doc, &mut reply.actions);
                    self.finish(&from, reply, ctx);
                }
                Ok(_) => log::info!("{}: dropped an answer for a closed document", from.name),
                Err(e) => ctx.say(format!("{}: {e}", from.name)),
            }
        }
    }

    /// The next answer to do now: none while edits can't be made, unless
    /// what keeps them from it is a filter the plugin previews. Then one that
    /// needs them ends the preview, and waits for the frame after the app
    /// has let go of the selection.
    fn next_answer(&self, ui: &egui::Context, ctx: &EditorContext<'_>) -> Option<Answer> {
        if ctx.can_edit() {
            return self.answers.next();
        }
        let by = self.previews.selecting()?;
        let answer = self.answers.next()?;
        if !answer.reply.as_ref().is_ok_and(Reply::needs_edits) {
            return Some(answer);
        }
        self.previews.end(&by);
        self.answers.put_back(answer);
        ui.request_repaint();
        None
    }
}

/// A plugin's frame hook: does its answers, keeps its settings up to date,
/// and asks the app for what the plugin's calls requested (GPU work, a
/// job's end), whoever made them.
pub(crate) struct WasmFrameHook {
    instance: Rc<Instance>,
    /// What it asked the app for and waits for: the id the app knows, the
    /// one the plugin knows, and the caller.
    asked: Vec<(RequestId, u64, Caller)>,
    /// The GPU work finished jobs handed back, to do once edits can be
    /// made.
    gpu: Vec<Action>,
    /// What finished jobs handed back, by the id of their end, until the
    /// app says they ended.
    results: HashMap<u64, Vec<u8>>,
    /// The views the app is drawing, by the id of their request.
    drawing: HashMap<u64, Pending<DrawnViews>>,
    /// The document's revision last frame.
    revision: u64,
}

impl WasmFrameHook {
    pub(crate) fn new(instance: Rc<Instance>) -> Self {
        Self {
            instance,
            asked: Vec::new(),
            gpu: Vec::new(),
            results: HashMap::new(),
            drawing: HashMap::new(),
            revision: 0,
        }
    }

    /// Takes what finished jobs handed back, and does their GPU work if
    /// edits can be made: about the document their edit left.
    fn take_ended_jobs(&mut self, ctx: &mut EditorContext<'_>) {
        for ended in self.instance.after_jobs.take() {
            self.gpu.extend(ended.gpu);
            if let Some(id) = ended.ended {
                self.results.insert(id, ended.result);
            }
        }
        if ctx.can_edit() {
            // A job's are nobody's in particular: its tints stay.
            (self.instance).keep_tints(None, ctx.document(), &mut self.gpu);
            for action in self.gpu.drain(..) {
                self.instance.apply_gpu(action, ctx);
            }
        }
    }

    /// Asks the app for the ends of the jobs the plugin waits for, and for
    /// the GPU work its calls asked for (once edits can be made, as a
    /// selection's would be turned away). Views are drawn by a job, and the
    /// app fails one started while another runs: they wait their turn.
    fn ask(&mut self, ui: &egui::Context, ctx: &mut EditorContext<'_>) {
        let watching = std::mem::take(&mut *self.instance.watching.borrow_mut());
        for (asked, from, handle) in watching {
            let id = RequestId::new();
            ctx.ask(id, Request::JobEnded(handle));
            self.asked.push((id, asked, from));
        }
        let mut busy = self.instance.started_job.take();
        if ctx.can_edit() {
            let mut held = Vec::new();
            let asks = std::mem::take(&mut *self.instance.hook_asks.borrow_mut());
            for (from, asked, ask) in asks {
                let id = RequestId::new();
                match ask {
                    Ask::App(request) => ctx.ask(id, request),
                    Ask::Views(_) if busy => {
                        held.push((from, asked, ask));
                        continue;
                    }
                    Ask::Views(views) => {
                        busy = true;
                        let (handle, drawn) = views.start(ctx);
                        self.drawing.insert(asked, drawn);
                        ctx.ask(id, Request::JobEnded(handle));
                    }
                }
                self.asked.push((id, asked, from));
            }
            if !held.is_empty() {
                self.instance.hook_asks.replace(held);
                ui.request_repaint();
            }
        }
    }
}

impl FrameHook for WasmFrameHook {
    fn frame(&mut self, ui: &egui::Context, ctx: &mut EditorContext<'_>) {
        let instance = &self.instance;
        instance.calls.watch(ui);
        instance.refresh_settings();
        instance.adopt_left_answers();
        // A finished job's GPU work, before the answers that came while it
        // ran.
        self.take_ended_jobs(ctx);
        let instance = &self.instance;
        instance.do_answers(ui, ctx);
        let previews = &instance.previews;
        instance.tints.show(ctx, |panel| previews.is_shown(panel));
        previews.show_panels(ctx);
        // After the answers, which may have set the view: this frame's calls
        // are sent with it.
        let seen = Seen::of(ctx);
        let before = instance.seen.replace(seen);
        let revision = ctx.document().revision();
        let same_document = std::mem::replace(&mut self.revision, revision) == revision;
        if seen.shows_anew(&before, same_document) {
            // What the plugin shows may go by it.
            instance.changed();
            ui.request_repaint();
        }
        // After the answers, which may have started a job to hear the end of.
        self.ask(ui, ctx);
    }

    fn answered(
        &mut self,
        id: RequestId,
        answer: gw_plugin_api::Answer,
        ctx: &mut EditorContext<'_>,
    ) {
        // The job's GPU work and result are handed back when its edit is
        // made, before the app says it ended: done, and kept, first.
        self.take_ended_jobs(ctx);
        let Some(i) = self.asked.iter().position(|(asked, ..)| *asked == id) else {
            return;
        };
        let (_, asked, from) = self.asked.swap_remove(i);
        let drawn = self.drawing.remove(&asked);
        let answered = match answer.job() {
            Some(outcome) if let Some(drawn) = drawn => {
                // Handed back before the app says the job ended.
                Some(Answered::Views(outcome.clone(), drawn.try_take()))
            }
            Some(outcome) => {
                let result = self.results.remove(&asked).unwrap_or_default();
                Some(Answered::Job(outcome.clone(), result))
            }
            None => Answered::of(answer),
        };
        if let Some(answered) = answered {
            (self.instance).ask_answered(&from, asked, answered);
        }
    }

    /// Sends the calls the plugin's menu items, panels, tools and frame
    /// hook asked for this frame, with the document as its edits left it.
    fn after_frame(&mut self, ui: &egui::Context, doc: Option<&Document>) {
        self.instance.previews.end_frame();
        self.instance.send(doc);
        self.instance.calls.watch(ui);
    }

    /// Told to the plugin, if it hears events, with the next calls sent.
    fn on_events(&mut self, events: &[gw_plugin_api::AppEvent]) {
        self.instance.tell_events(events);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call whose answer comes when it's sent, as one made on another
    /// thread would.
    fn later<T>() -> (mpsc::Sender<T>, Pending<T>) {
        let (send, receive) = mpsc::channel();
        (send, Pending(receive))
    }

    #[test]
    fn a_call_is_asked_once_per_key_and_one_at_a_time() {
        let mut asking = Asking::<u32, &str>::default();
        let mut asked = 0;
        asking.ask_for(1, || {
            asked += 1;
            Pending::ready("one")
        });
        asking.ask_for(1, || unreachable!("asked for 1 already"));
        assert_eq!(asking.answer(), Some("one"));
        assert_eq!(asking.answer(), None, "taken");

        // While an answer is to come, a newer key waits for it.
        let (send, pending) = later();
        asking.ask_for(2, || pending);
        asking.ask_for(3, || unreachable!("one at a time"));
        assert_eq!(asking.answer(), None);
        send.send("two").unwrap();
        assert_eq!(asking.answer(), Some("two"));
        asking.ask_for(3, || Pending::ready("three"));
        assert_eq!(asking.answer(), Some("three"));

        // `again` asks for the same key once more, dropping what's to come.
        let (_send, pending) = later();
        asking.ask_for(4, || pending);
        asking.again();
        asking.ask_for(4, || Pending::ready("four"));
        assert_eq!(asking.answer(), Some("four"));
        assert_eq!(asked, 1);
    }
}
