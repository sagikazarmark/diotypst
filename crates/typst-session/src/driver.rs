//! One ordered inbox, one session owner and a latest-value channel for all views.

mod packages;

use self::packages::{Completion, Packages};
use crate::{Generation, Layout, Session, Snapshot};
use std::sync::{Arc, Weak};
use tokio::sync::{mpsc, oneshot, watch};
use typst_embed::{PackageBundle, PackageResolveError, PackageSource, PackageSpec, ProjectWorld};

/// One observation of the driver. Use this state's freshness checks rather
/// than the enclosed snapshot's: an edit can still be waiting in the inbox.
#[derive(Clone, Debug, PartialEq)]
pub struct DriverState {
    /// Last published session state. Its revision counts applied input changes.
    pub snapshot: Snapshot,
    /// Number of submitted updates and retries, including no-ops.
    pub requested: u64,
    /// Initial compile or a submitted change not yet reflected in `snapshot`.
    pub pending: bool,
    /// Exact outstanding requests, also listed in `snapshot.missing_packages`.
    pub fetching: Arc<[PackageSpec]>,
    /// Current missing imports that failed and need an explicit retry.
    pub failures: Arc<[(PackageSpec, PackageResolveError)]>,
    /// Driver-acquired bundles available for persistence, not just the last arrival.
    pub resolved: Arc<[PackageBundle]>,
    closed: bool,
}

impl DriverState {
    fn new(snapshot: Snapshot, resolve: bool) -> Self {
        Self {
            pending: snapshot.is_dirty() || (resolve && !snapshot.missing_packages.is_empty()),
            snapshot,
            requested: 0,
            fetching: Arc::default(),
            failures: Arc::default(),
            resolved: Arc::default(),
            closed: false,
        }
    }

    /// Whether more work is expected without further host input.
    pub fn is_busy(&self) -> bool {
        !self.closed && (self.pending || !self.fetching.is_empty())
    }

    /// Whether visible pages predate queued work or the last failed attempt.
    pub fn is_stale(&self) -> bool {
        self.snapshot.layout_generation.is_some() && (self.pending || self.snapshot.is_stale())
    }

    /// The only token suitable for a new layout query.
    pub fn current_generation(&self) -> Option<Generation> {
        if self.closed || self.is_busy() || self.snapshot.is_stale() {
            return None;
        }
        self.snapshot.layout_generation
    }
}

/// A separate latest-value subscription for each view. Does not keep the driver alive.
pub struct Updates(watch::Receiver<DriverState>);

impl Updates {
    /// Receive the current state first, then the newest publication. A batch
    /// notifies once on becoming pending; use [`Driver::state`] for the exact
    /// submission count. Intermediate states may be skipped. `None` means shutdown.
    pub async fn next(&mut self) -> Option<DriverState> {
        self.0.changed().await.ok()?;
        let state = self.0.borrow_and_update();
        (!state.closed).then(|| state.clone())
    }
}

/// The driver no longer accepts requests.
#[derive(Debug, thiserror::Error)]
#[error("live driver shut down")]
pub struct Closed;

enum Job {
    Wake,
    Update(Box<dyn FnOnce(&mut Session) + Send>),
    Read(Box<dyn FnOnce(&Session) + Send>),
    Retry(PackageSpec),
    Fetched(Completion),
}

/// A cloneable handle to a single owner. Dropping the last handle stops it.
/// The worker owns the publisher; neither subscriptions nor resolution tasks
/// own the job sender.
#[derive(Clone)]
pub struct Driver {
    jobs: mpsc::UnboundedSender<Job>,
    publisher: Weak<watch::Sender<DriverState>>,
    state: watch::Receiver<DriverState>,
}

// Identity, independent of the constantly changing preview state.
impl PartialEq for Driver {
    fn eq(&self, other: &Self) -> bool {
        self.jobs.same_channel(&other.jobs)
    }
}

impl Eq for Driver {}

impl Driver {
    /// Drive a session without acquiring missing packages. A precompiled
    /// session is immediately usable; a dirty one is compiled on startup.
    pub fn new(session: Session) -> Self {
        Self::start(session, None)
    }

    /// Resolve missing imports through this source for the driver's lifetime.
    /// Use a world without synchronous lazy package resolution.
    pub fn with_packages(session: Session, source: Arc<dyn PackageSource>) -> Self {
        Self::start(session, Some(source))
    }

    fn start(session: Session, source: Option<Arc<dyn PackageSource>>) -> Self {
        let initial = DriverState::new(session.snapshot(), source.is_some());
        let (publisher, state) = watch::channel(initial);
        let publisher = Arc::new(publisher);
        let (jobs, inbox) = mpsc::unbounded_channel();
        if publisher.borrow().pending {
            jobs.send(Job::Wake).unwrap();
        }
        let driver = Self {
            publisher: Arc::downgrade(&publisher),
            state,
            jobs,
        };
        let worker = Worker {
            session,
            publisher,
            applied: 0,
            packages: Packages::new(source, driver.jobs.downgrade()),
        };
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::Builder::new()
            .name("typst-session".into())
            .spawn(move || pollster::block_on(worker.run(inbox)))
            .expect("spawn typst-session worker");
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(worker.run(inbox));
        driver
    }

    /// Read the latest state without waiting for compilation.
    pub fn state(&self) -> DriverState {
        self.state.borrow().clone()
    }

    /// Subscribe without consuming updates intended for other views.
    pub fn subscribe(&self) -> Updates {
        let mut receiver = self.state.clone();
        receiver.mark_changed();
        Updates(receiver)
    }

    /// Submit input changes in FIFO order. Only mutate inputs here; let the
    /// driver compile once after draining the queue. Do not block on the driver.
    pub fn update(&self, edit: impl FnOnce(&mut Session) + Send + 'static) -> Result<(), Closed> {
        self.submit(Job::Update(Box::new(edit)))
    }

    /// Retry this exact failed import if still needed. Repeated requests coalesce.
    pub fn retry_package(&self, spec: PackageSpec) -> Result<(), Closed> {
        self.submit(Job::Retry(spec))
    }

    fn submit(&self, job: Job) -> Result<(), Closed> {
        let publisher = self.publisher.upgrade().ok_or(Closed)?;
        // Reserve before enqueueing. Publication uses the same watch lock, so
        // a racing compile cannot mark a newer submission complete.
        let mut accepted = false;
        publisher.send_if_modified(|state| {
            if state.closed {
                return false;
            }
            accepted = true;
            state.requested += 1;
            // Keep state() exact, but wake views only on the transition to
            // pending. The completed publication carries the final count.
            let notify = !state.pending;
            state.pending = true;
            notify
        });
        if !accepted {
            return Err(Closed);
        }
        self.jobs.send(job).map_err(|_| Closed)
    }

    /// Query the displayed layout, rejecting superseded answers even if the
    /// edit arrived while the callback ran or before the answer was polled.
    pub async fn query<R: Send + 'static>(
        &self,
        generation: Generation,
        f: impl FnOnce(Layout<'_>) -> R + Send + 'static,
    ) -> Option<R> {
        if self.state.borrow().current_generation() != Some(generation) {
            return None;
        }
        let answer = self.ask(move |s| s.layout(generation).map(f)).await??;
        (self.state.borrow().current_generation() == Some(generation)).then_some(answer)
    }

    /// Read current inputs in queue order, even while dirty or after errors.
    /// This does not wait for a matching layout. Use [`Self::query`] for that.
    pub async fn read<R: Send + 'static>(
        &self,
        f: impl FnOnce(&ProjectWorld) -> R + Send + 'static,
    ) -> Option<R> {
        self.ask(move |s| f(s.world())).await
    }

    async fn ask<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Session) -> R + Send + 'static,
    ) -> Option<R> {
        if self.state.borrow().closed {
            return None;
        }
        let (tx, rx) = oneshot::channel();
        self.jobs
            .send(Job::Read(Box::new(move |session| {
                if !tx.is_closed() {
                    let _ = tx.send(f(session));
                }
            })))
            .ok()?;
        let answer = rx.await.ok()?;
        (!self.state.borrow().closed).then_some(answer)
    }

    /// Stop all handles and subscriptions. Already-running synchronous work
    /// may finish, but its results will not be published. Safe to repeat.
    pub fn shutdown(&self) {
        if let Some(publisher) = self.publisher.upgrade() {
            publisher.send_modify(|state| state.closed = true);
            let _ = self.jobs.send(Job::Wake);
        }
    }
}

struct Worker {
    session: Session,
    publisher: Arc<watch::Sender<DriverState>>,
    applied: u64,
    packages: Packages,
}

impl Worker {
    async fn run(mut self, mut inbox: mpsc::UnboundedReceiver<Job>) {
        while let Some(first) = inbox.recv().await {
            if inbox.is_closed() || self.publisher.borrow().closed {
                return;
            }
            #[cfg(target_arch = "wasm32")]
            let editing = matches!(first, Job::Update(_));
            if !self.apply(first) {
                continue;
            }
            #[cfg(target_arch = "wasm32")]
            self.batch_input(&mut inbox, editing).await;
            while let Ok(job) = inbox.try_recv() {
                if inbox.is_closed() || self.publisher.borrow().closed {
                    return;
                }
                self.apply(job);
            }
            if !inbox.is_closed() && self.current() {
                self.render(&inbox);
            }
        }
    }

    // Browser input arrives across separate tasks. Wait for a short gap
    // between edits, with a fixed deadline so continuous typing still renders.
    // Service FIFO reads (e.g. save) throughout, without extending the wait.
    #[cfg(target_arch = "wasm32")]
    async fn batch_input(&mut self, inbox: &mut mpsc::UnboundedReceiver<Job>, editing: bool) {
        use gloo_timers::future::TimeoutFuture;

        const QUIET_MS: u32 = 8;
        const MAX_BATCH_MS: u32 = 100;
        let mut deadline = TimeoutFuture::new(MAX_BATCH_MS);
        let mut quiet = TimeoutFuture::new(if editing { QUIET_MS } else { 0 });
        loop {
            let job = tokio::select! {
                biased;
                _ = &mut deadline => return,
                _ = &mut quiet => return,
                job = inbox.recv() => job,
            };
            let Some(job) = job else { return };
            if inbox.is_closed() || self.publisher.borrow().closed {
                return;
            }
            if matches!(job, Job::Update(_)) {
                quiet = TimeoutFuture::new(QUIET_MS);
            }
            self.apply(job);
        }
    }

    fn current(&self) -> bool {
        let state = self.publisher.borrow();
        !state.closed && self.applied == state.requested
    }

    fn apply(&mut self, job: Job) -> bool {
        match job {
            Job::Wake => {}
            Job::Update(edit) => {
                edit(&mut self.session);
                self.applied += 1;
            }
            Job::Read(read) => {
                read(&self.session);
                return false;
            }
            Job::Retry(spec) => {
                self.packages.retry(spec);
                self.applied += 1;
            }
            Job::Fetched(reply) => return self.packages.complete(reply),
        }
        true
    }

    fn render(&mut self, inbox: &mpsc::UnboundedReceiver<Job>) {
        let before = self.session.snapshot();
        let document = self.session.document.clone();
        // Check completions against a fresh observation, never against the
        // imports from before a queued edit or manual package replacement.
        if self.session.state.is_dirty() {
            self.session.compile();
        }
        if self.current() && self.packages.install(&mut self.session) {
            self.session.compile();
        }
        let snapshot = self.session.snapshot();
        let mut requests = Vec::new();
        let published = self.publisher.send_if_modified(|state| {
            if state.closed || inbox.is_closed() || state.requested != self.applied {
                return false;
            }
            state.pending = false;
            state.snapshot = snapshot;
            requests = self.packages.observe(state);
            true
        });
        if published {
            self.packages.fetch(requests);
        } else {
            // If the superseding edit fails, retain the last *published*
            // pages, not an intermediate success that neither view saw.
            // Keep the new inputs and never reuse an attempt number.
            self.session.state = Snapshot {
                revision: self.session.state.revision,
                ..before
            };
            self.session.document = document;
        }
    }
}
