use super::{DriverState, Job};
use crate::Session;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use typst_embed::{PackageBundle, PackageResolveError, PackageSource, PackageSpec};

pub(super) struct Completion {
    spec: PackageSpec,
    ticket: u64,
    result: Result<PackageBundle, PackageResolveError>,
}

pub(super) struct Request {
    spec: PackageSpec,
    ticket: u64,
    cancelled: oneshot::Receiver<()>,
}

pub(super) struct Packages {
    source: Option<Arc<dyn PackageSource>>,
    jobs: mpsc::WeakUnboundedSender<Job>,
    next_ticket: u64,
    // Dropping a sender cancels its task. A blocking source may still
    // complete, so check the ticket too, even for an identical re-import.
    pending: HashMap<PackageSpec, (u64, oneshot::Sender<()>)>,
    replies: Vec<Completion>,
    failures: HashMap<PackageSpec, PackageResolveError>,
    retries: Vec<PackageSpec>,
    resolved: Vec<PackageBundle>,
}

impl Packages {
    pub(super) fn new(
        source: Option<Arc<dyn PackageSource>>,
        jobs: mpsc::WeakUnboundedSender<Job>,
    ) -> Self {
        Self {
            source,
            jobs,
            next_ticket: 0,
            pending: HashMap::new(),
            replies: Vec::new(),
            failures: HashMap::new(),
            retries: Vec::new(),
            resolved: Vec::new(),
        }
    }

    pub(super) fn retry(&mut self, spec: PackageSpec) {
        if self.failures.contains_key(&spec) {
            self.retries.push(spec);
        }
    }

    pub(super) fn complete(&mut self, reply: Completion) -> bool {
        if self
            .pending
            .get(&reply.spec)
            .is_none_or(|(id, _)| *id != reply.ticket)
        {
            return false;
        }
        self.replies.push(reply);
        true
    }

    /// Install only responses for imports still missing in this revision.
    pub(super) fn install(&mut self, session: &mut Session) -> bool {
        let missing = &session.state.missing_packages;
        self.pending.retain(|spec, _| missing.contains(spec));
        let env = session.world().environment();
        self.resolved.retain(|bundle| {
            env.package_bundle(bundle.spec()) == Some(bundle)
                && session
                    .world()
                    .package_overrides()
                    .get(bundle.spec())
                    .is_none()
        });
        for spec in self.retries.drain(..) {
            if missing.contains(&spec) {
                self.failures.remove(&spec);
            }
        }
        let mut builder = None;
        for Completion { spec, result, .. } in self.replies.drain(..) {
            if self.pending.remove(&spec).is_none() {
                continue;
            }
            let error = match result {
                Ok(bundle) if bundle.spec() == &spec => {
                    let base = builder.unwrap_or_else(|| env.to_builder());
                    builder = Some(base.package_bundle(bundle.clone()));
                    self.resolved.push(bundle);
                    continue;
                }
                Ok(other) => PackageResolveError::Malformed {
                    message: format!("source returned {} instead", other.spec()),
                    spec: spec.clone(),
                },
                Err(error) => error,
            };
            self.failures.insert(spec, error);
        }
        if let Some(builder) = builder {
            session.replace_environment(builder.build().expect("only missing packages added"));
            return true;
        }
        false
    }

    /// Reserve each request before publishing progress. Start I/O outside
    /// the publication lock, and only for a non-superseded compilation.
    pub(super) fn observe(&mut self, state: &mut DriverState) -> Vec<Request> {
        let mut requests = Vec::new();
        if self.source.is_none() {
            return requests;
        }
        let missing = &state.snapshot.missing_packages;
        self.pending.retain(|spec, _| missing.contains(spec));
        let mut fetching = Vec::new();
        let mut failures = Vec::new();
        for spec in missing.iter() {
            if let Some(error) = self.failures.get(spec) {
                failures.push((spec.clone(), error.clone()));
                continue;
            }
            fetching.push(spec.clone());
            if !self.pending.contains_key(spec) {
                self.next_ticket += 1;
                let ticket = self.next_ticket;
                let (cancel, cancelled) = oneshot::channel();
                self.pending.insert(spec.clone(), (ticket, cancel));
                requests.push(Request {
                    spec: spec.clone(),
                    ticket,
                    cancelled,
                });
            }
        }
        state.fetching = fetching.into();
        state.failures = failures.into();
        state.resolved = self.resolved.clone().into();
        requests
    }

    pub(super) fn fetch(&self, requests: Vec<Request>) {
        let Some(source) = &self.source else { return };
        for Request {
            spec,
            ticket,
            cancelled,
        } in requests
        {
            let source = source.clone();
            let jobs = self.jobs.clone();
            let pin = spec.clone();
            let task = async move {
                let result = tokio::select! {
                    biased;
                    _ = cancelled => return,
                    result = async { source.resolve(&pin).await } => result,
                };
                if let Some(jobs) = jobs.upgrade() {
                    let _ = jobs.send(Job::Fetched(Completion {
                        spec: pin,
                        ticket,
                        result,
                    }));
                }
            };
            #[cfg(target_arch = "wasm32")]
            wasm_bindgen_futures::spawn_local(task);
            #[cfg(not(target_arch = "wasm32"))]
            if let Err(error) = std::thread::Builder::new()
                .name("typst-session-fetch".into())
                .spawn(move || pollster::block_on(task))
                && let Some(jobs) = self.jobs.upgrade()
            {
                let result = Err(PackageResolveError::Retrieval {
                    spec: spec.clone(),
                    message: format!("could not start package resolution: {error}"),
                });
                let _ = jobs.send(Job::Fetched(Completion {
                    spec,
                    ticket,
                    result,
                }));
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn blocking_source_finishes_after_cancellation_and_same_pin_reimport() {
    use std::sync::mpsc::channel;
    use std::time::Duration;
    use typst_embed::{Project, RenderEnvironment, SyncAdapter, SyncPackageSource};

    struct Blocking(std::sync::mpsc::Sender<std::sync::mpsc::Sender<&'static str>>);
    impl SyncPackageSource for Blocking {
        fn resolve_sync(&self, spec: &PackageSpec) -> Result<PackageBundle, PackageResolveError> {
            let (resume, wait) = channel();
            self.0.send(resume).unwrap();
            let lib = wait.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(PackageBundle::builder(spec.clone())
                .file("lib.typ", lib)
                .build()
                .unwrap())
        }
    }
    let (release, started) = channel();
    let (jobs, mut inbox) = mpsc::unbounded_channel();
    let source = SyncAdapter(Blocking(release));
    let mut packages = Packages::new(Some(Arc::new(source)), jobs.downgrade());
    let project = Project::from_source("#import \"@preview/test:1.0.0\": *");
    let mut session = Session::new(RenderEnvironment::default().world(project).unwrap());
    session.compile();
    let mut state = DriverState::new(session.snapshot(), true);
    let spec = state.snapshot.missing_packages[0].clone();
    let requests = packages.observe(&mut state);
    packages.fetch(requests);
    let resume = started.recv_timeout(Duration::from_secs(10)).unwrap();

    // A replacement cancels the request. Removing it starts a distinct
    // request for the very same spec before the blocking call returns.
    state.snapshot.missing_packages = Arc::default();
    assert!(packages.observe(&mut state).is_empty());
    state.snapshot = session.snapshot();
    let new = packages.observe(&mut state);
    assert_eq!(new[0].spec, spec);
    packages.fetch(new);
    started
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .send("current")
        .unwrap();
    let Some(Job::Fetched(current)) = inbox.blocking_recv() else {
        panic!()
    };
    assert!(packages.complete(current));
    resume.send("obsolete").unwrap();
    let Some(Job::Fetched(late)) = inbox.blocking_recv() else {
        panic!()
    };
    assert!(!packages.complete(late));
    assert!(packages.install(&mut session));
    let installed = session.world().environment().package_bundle(&spec).unwrap();
    assert_eq!(installed.file_bytes("lib.typ").unwrap(), b"current");
}
