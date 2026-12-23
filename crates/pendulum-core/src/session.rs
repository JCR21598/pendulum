//! What belongs to one opening of a project: its id, and the background work done for it.
//!
//! A command answers whoever sent it. Work that takes longer runs as a task of the session instead,
//! and the UI hears about it through [`SessionEvent`]s. A task is cancelled when its session ends,
//! or when a newer task of the same kind takes its place, and from that moment nothing it finds out
//! is sent any more: cancelling and sending take turns under one lock.

use crate::contract::{ProjectEvent, SessionEvent, SessionId};
use crate::error::{CoreError, ErrorCode};
use crate::process::CancelToken;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Hands an event to the UI. It must not wait for the UI, or call the core.
pub type EventSink = Box<dyn Fn(&SessionEvent) + Send + Sync>;

/// The background work of the whole app: where its events go, and how many tasks are running.
#[derive(Default)]
pub(crate) struct Background {
    sink: Option<EventSink>,
    running: Mutex<usize>,
    /// Told whenever a task is done.
    done: Condvar,
}

impl Background {
    pub fn new(sink: EventSink) -> Self {
        Self { sink: Some(sink), ..Self::default() }
    }

    /// Tasks that have not finished, including cancelled ones that are still stopping.
    pub fn running(&self) -> usize {
        *lock(&self.running)
    }

    /// Wait until no task is running, but no longer than `limit`. Returns whether none is.
    pub fn wait_until_idle(&self, limit: Duration) -> bool {
        let waited = self.done.wait_timeout_while(lock(&self.running), limit, |running| *running > 0);
        *waited.unwrap_or_else(PoisonError::into_inner).0 == 0
    }
}

/// Counts a task as running until its thread is done with it, however that ends.
struct Counted(Arc<Background>);

impl Counted {
    fn new(background: &Arc<Background>) -> Self {
        *lock(&background.running) += 1;
        Self(Arc::clone(background))
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        *lock(&self.0.running) -= 1;
        self.0.done.notify_all();
    }
}

/// What a task is for. A session runs one of each kind at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskKind {
    Toolchain,
    /// Doesn't finish by itself.
    Watch,
    Build,
}

impl TaskKind {
    /// The event that says a task of this kind came to nothing.
    fn failed(self, error: CoreError) -> ProjectEvent {
        match self {
            TaskKind::Toolchain => ProjectEvent::ToolchainFailed(error),
            TaskKind::Watch => ProjectEvent::FilesWatchFailed(error),
            TaskKind::Build => ProjectEvent::BuildFailed(error),
        }
    }
}

#[derive(Default)]
struct State {
    ended: bool,
    /// The latest task of each kind, until it finishes.
    tasks: Vec<Running>,
}

struct Running {
    kind: TaskKind,
    /// The UI's name for it.
    number: u32,
    cancel: CancelToken,
}

impl State {
    fn cancel(&mut self, which: impl Fn(&Running) -> bool) {
        self.tasks.retain(|task| {
            let cancel = which(task);
            if cancel {
                task.cancel.cancel();
            }
            !cancel
        });
    }
}

/// One opening of a project. Dropping it ends it.
pub(crate) struct Session {
    id: SessionId,
    state: Arc<Mutex<State>>,
    background: Arc<Background>,
}

impl Session {
    pub fn new(id: SessionId, background: Arc<Background>) -> Self {
        Self { id, state: Arc::default(), background }
    }

    pub fn id(&self) -> SessionId {
        self.id
    }

    /// Do `work` on a thread of its own, in place of an earlier task of the same kind. `number` is
    /// the UI's name for the task, which its events carry. The last of them is what `work` returns,
    /// or that it failed: a task that isn't cancelled always ends with one or the other.
    pub fn start(
        &self,
        kind: TaskKind,
        number: u32,
        work: impl FnOnce(&Task) -> Result<ProjectEvent, CoreError> + Send + 'static,
    ) -> Result<(), CoreError> {
        let cancel = CancelToken::default();
        let mut state = lock(&self.state);
        if state.ended {
            return Err(CoreError::new(ErrorCode::SessionEnded, "the project is closed"));
        }
        let task = Task {
            session: self.id,
            number,
            cancel: cancel.clone(),
            state: Arc::clone(&self.state),
            background: Arc::clone(&self.background),
        };
        let counted = Counted::new(&self.background);
        std::thread::Builder::new()
            .name(format!("{kind:?} task"))
            .spawn(move || {
                let _counted = counted;
                let result = catch_unwind(AssertUnwindSafe(|| work(&task)))
                    .unwrap_or_else(|_| Err(CoreError::new(ErrorCode::Io, "a background task crashed")));
                task.finish(result.unwrap_or_else(|error| kind.failed(error)));
            })
            .map_err(|_| CoreError::new(ErrorCode::Io, "a background task could not be started"))?;
        // It can't have sent anything yet: that takes the lock held here.
        state.cancel(|task| task.kind == kind);
        state.tasks.push(Running { kind, number, cancel });
        Ok(())
    }

    /// Cancel the task of this kind, if one is running. It sends no event after this returns.
    pub fn cancel(&self, kind: TaskKind) {
        lock(&self.state).cancel(|task| task.kind == kind);
    }

    /// [`Session::cancel`], only if it is the one called `number`: a newer one may have taken its place.
    pub fn cancel_task(&self, kind: TaskKind, number: u32) {
        lock(&self.state).cancel(|task| task.kind == kind && task.number == number);
    }

    /// Cancel every task. No event is sent for this session after this returns, and none can start.
    pub fn end(&self) {
        let mut state = lock(&self.state);
        state.ended = true;
        state.cancel(|_| true);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.end();
    }
}

/// A task's side of the session it works for.
pub(crate) struct Task {
    session: SessionId,
    number: u32,
    cancel: CancelToken,
    state: Arc<Mutex<State>>,
    background: Arc<Background>,
}

impl Task {
    /// Tells the task to stop, and the programs it runs.
    pub fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    /// Tell the UI how far the task is. Does nothing once it is cancelled.
    pub fn send(&self, event: ProjectEvent) {
        self.send_while(&lock(&self.state), event);
    }

    /// Do `work`, which must be quick, unless the task is cancelled. Cancelling waits for it, so what it
    /// changes never appears after that.
    pub fn commit<T>(&self, work: impl FnOnce() -> T) -> Option<T> {
        let _state = lock(&self.state);
        (!self.cancel.is_cancelled()).then(work)
    }

    fn finish(&self, event: ProjectEvent) {
        let mut state = lock(&self.state);
        self.send_while(&state, event);
        state.tasks.retain(|task| !task.cancel.same(&self.cancel));
    }

    /// Holding the state's lock is what keeps the task from being cancelled halfway.
    fn send_while(&self, _state: &MutexGuard<'_, State>, event: ProjectEvent) {
        if let Some(sink) = &self.background.sink
            && !self.cancel.is_cancelled()
        {
            sink(&SessionEvent { session: self.session, task: self.number, event });
        }
    }
}

/// Nothing here is left half-changed by a panic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ToolchainProgress;
    use std::sync::mpsc::{Receiver, channel};

    const LIMIT: Duration = Duration::from_secs(10);

    fn background() -> (Arc<Background>, Receiver<SessionEvent>) {
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        (Arc::new(Background::new(Box::new(move |event| lock(&tx).send(event.clone()).unwrap()))), rx)
    }

    fn step(checked: u32) -> ProjectEvent {
        ProjectEvent::ToolchainProgress(ToolchainProgress { checked, total: 9 })
    }

    fn sent(session: SessionId, task: u32, event: ProjectEvent) -> SessionEvent {
        SessionEvent { session, task, event }
    }

    /// A task that says it started, waits to be let go, and then reports `last` whether it was
    /// cancelled or not, as work that can't be interrupted would.
    fn stubborn(
        session: &Session,
        number: u32,
        last: Result<ProjectEvent, CoreError>,
    ) -> (std::sync::mpsc::Sender<()>, Receiver<bool>) {
        let (go, wait) = channel::<()>();
        let (tell, cancelled) = channel();
        session
            .start(TaskKind::Toolchain, number, move |task| {
                task.send(step(number));
                wait.recv().unwrap();
                tell.send(task.cancel_token().is_cancelled()).unwrap();
                task.send(step(99));
                last
            })
            .unwrap();
        (go, cancelled)
    }

    #[test]
    fn events_carry_the_session_and_task_they_are_from() {
        let (background, events) = background();
        let session = Session::new(4, Arc::clone(&background));
        let (go, _cancelled) = stubborn(&session, 7, Ok(step(9)));
        go.send(()).unwrap();
        for event in [step(7), step(99), step(9)] {
            assert_eq!(events.recv_timeout(LIMIT).unwrap(), sent(4, 7, event));
        }
        assert!(background.wait_until_idle(LIMIT));
    }

    #[test]
    fn nothing_is_sent_once_the_session_has_ended_whether_the_task_works_or_fails() {
        let failure = CoreError::new(ErrorCode::Io, "late");
        for last in [Ok(step(9)), Err(failure)] {
            let (background, events) = background();
            let session = Session::new(1, Arc::clone(&background));
            let (go, cancelled) = stubborn(&session, 1, last);
            assert_eq!(events.recv_timeout(LIMIT).unwrap(), sent(1, 1, step(1)));
            session.end();
            assert_eq!(background.running(), 1);
            go.send(()).unwrap();
            assert!(cancelled.recv_timeout(LIMIT).unwrap(), "the task can tell it should stop");
            assert!(background.wait_until_idle(LIMIT));
            assert!(events.try_recv().is_err());
            let refused = session.start(TaskKind::Toolchain, 2, |_| Ok(step(2)));
            assert_eq!(refused.unwrap_err().code, ErrorCode::SessionEnded);
        }
    }

    #[test]
    fn dropping_a_session_ends_it() {
        let (background, events) = background();
        let session = Session::new(1, Arc::clone(&background));
        let (go, cancelled) = stubborn(&session, 1, Ok(step(9)));
        events.recv_timeout(LIMIT).unwrap();
        drop(session);
        go.send(()).unwrap();
        assert!(cancelled.recv_timeout(LIMIT).unwrap());
        assert!(background.wait_until_idle(LIMIT));
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn a_newer_task_takes_the_place_of_an_earlier_one() {
        let (background, events) = background();
        let session = Session::new(1, Arc::clone(&background));
        let (go_first, first_cancelled) = stubborn(&session, 1, Ok(step(9)));
        assert_eq!(events.recv_timeout(LIMIT).unwrap(), sent(1, 1, step(1)));
        let (go_second, second_cancelled) = stubborn(&session, 2, Ok(step(9)));
        go_first.send(()).unwrap();
        assert!(first_cancelled.recv_timeout(LIMIT).unwrap());
        go_second.send(()).unwrap();
        assert!(!second_cancelled.recv_timeout(LIMIT).unwrap(), "the first one finishing leaves it alone");
        for event in [step(2), step(99), step(9)] {
            assert_eq!(events.recv_timeout(LIMIT).unwrap(), sent(1, 2, event));
        }
        assert!(background.wait_until_idle(LIMIT));
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn a_task_commits_nothing_once_it_is_cancelled_and_only_by_its_own_number() {
        let (background, _events) = background();
        let session = Session::new(1, Arc::clone(&background));
        let (go, wait) = channel::<()>();
        let (tell, committed) = channel();
        let work = move |task: &Task| {
            for () in wait {
                tell.send(task.commit(|| ()).is_some()).unwrap();
            }
            Ok(step(9))
        };
        session.start(TaskKind::Build, 2, work).unwrap();
        let commits = || {
            go.send(()).unwrap();
            committed.recv_timeout(LIMIT).unwrap()
        };
        assert!(commits());
        session.cancel_task(TaskKind::Build, 1); // late, for the one before
        assert!(commits());
        session.cancel_task(TaskKind::Build, 2);
        assert!(!commits());
    }

    #[test]
    fn a_task_that_fails_or_crashes_says_so() {
        let (background, events) = background();
        let session = Session::new(1, Arc::clone(&background));
        let failure = CoreError::new(ErrorCode::ProcessFailed, "no");
        let reported = failure.clone();
        session.start(TaskKind::Toolchain, 1, move |_| Err(reported)).unwrap();
        assert_eq!(events.recv_timeout(LIMIT).unwrap(), sent(1, 1, ProjectEvent::ToolchainFailed(failure)));
        session.start(TaskKind::Toolchain, 2, |_| panic!("a bug")).unwrap();
        let SessionEvent { task: 2, event: ProjectEvent::ToolchainFailed(error), .. } =
            events.recv_timeout(LIMIT).unwrap()
        else {
            panic!("expected a failure")
        };
        assert_eq!(error.code, ErrorCode::Io);
        assert!(background.wait_until_idle(LIMIT));
    }

    #[test]
    fn many_openings_leave_no_task_running() {
        let (background, events) = background();
        for id in 1..=50 {
            let session = Session::new(id, Arc::clone(&background));
            session
                .start(TaskKind::Toolchain, 1, |task| {
                    while !task.cancel_token().is_cancelled() {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Ok(step(9))
                })
                .unwrap();
        }
        assert!(background.wait_until_idle(LIMIT));
        assert_eq!(background.running(), 0);
        assert!(events.try_recv().is_err());
    }
}
