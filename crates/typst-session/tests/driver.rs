#![cfg(feature = "driver")]

use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use typst_session::typst_embed::{
    FontSet, GatedPackages, PackageBundle, PackageBundleSet, PackagePolicy, PackageResolveError,
    PackageResolveFuture, PackageSource, PackageSpec, Project, RenderEnvironment,
};
use typst_session::{Driver, DriverState, Session, Updates};

const MAIN: &str = "main.typ";
const IMPORT: &str = "#import \"@preview/outer:1.0.0\": value\n#value";

fn session(text: &str) -> Session {
    let env = RenderEnvironment::builder()
        .font_set(FontSet::from_font_files(typst_assets::fonts()))
        .build()
        .unwrap();
    Session::new(env.world(Project::from_source(text)).unwrap())
}

async fn settled(updates: &mut Updates) -> DriverState {
    loop {
        let state = updates.next().await.unwrap();
        if !state.is_busy() {
            return state;
        }
    }
}

// These async scenarios can also run from a wasm-bindgen browser harness.
pub async fn burst() {
    let mut s = session("a");
    let first = s.compile().generation;
    let d = Driver::new(s);
    let mut fast = d.subscribe();
    let mut slow = d.subscribe();
    assert_eq!(fast.next().await.unwrap().current_generation(), Some(first));
    let editor = d.clone();
    // Queue the entire burst from the owner, so even a fast native worker
    // cannot start compiling between submissions.
    d.update(move |_| {
        for i in 1..=64 {
            editor
                .update(move |s| s.edit(MAIN, i..i, "x").unwrap())
                .unwrap();
        }
        let pending = editor.state();
        assert!(pending.is_busy() && pending.is_stale());
        assert!(pending.current_generation().is_none());
    })
    .unwrap();
    let state = settled(&mut fast).await;
    let token = state.current_generation().unwrap();
    assert_eq!(token.number(), first.number() + 1);
    assert_eq!(state.snapshot.revision, 65);
    assert_eq!(slow.next().await.unwrap(), state);
    assert!(d.query(first, |_| panic!("old token")).await.is_none());
    let text = d
        .query(token, |l| l.source(MAIN).unwrap().text().to_owned())
        .await;
    assert_eq!(text.unwrap(), format!("a{}", "x".repeat(64)));

    // A valid query becomes obsolete while its callback runs.
    let editor = d.clone();
    let late = d
        .query(token, move |l| {
            editor
                .update(|s| s.set_file(MAIN, "#oops()").unwrap())
                .unwrap();
            l.pages().len()
        })
        .await;
    assert_eq!(late, None);
    let failed = settled(&mut fast).await;
    assert!(failed.is_stale());
    assert_eq!(failed.snapshot.pages, state.snapshot.pages);
    assert!(d.query(token, |_| ()).await.is_none());
    assert_eq!(
        d.read(|w| w.project().file_bytes(MAIN).unwrap().to_vec())
            .await
            .unwrap(),
        b"#oops()"
    );
    d.update(|s| s.set_file(MAIN, "Recovered").unwrap())
        .unwrap();
    let fixed = settled(&mut fast).await;
    assert!(fixed.current_generation().is_some() && !fixed.is_stale());
    assert_eq!(slow.next().await.unwrap(), fixed);
    drop(fast);
    let view = d.clone();
    drop(d);
    assert!(view.read(|_| ()).await.is_some());
    drop(view);
    assert!(slow.next().await.is_none());

    #[cfg(target_arch = "wasm32")]
    {
        let d = Driver::new(session("a"));
        let mut view = d.subscribe();
        for i in 1..=16 {
            d.update(move |s| s.edit(MAIN, i..i, "x").unwrap()).unwrap();
        }
        assert!(d.state().snapshot.report.is_none());
        let result = settled(&mut view).await;
        assert_eq!(result.snapshot.revision, 17);
        let before = result.current_generation().unwrap();
        assert_eq!(before.number(), 1);

        // Separate browser tasks, like keyboard input. A single zero-delay
        // yield batches same-turn edits but compiles repeatedly here.
        let keys = "quick brown fox jumps over it ";
        for (i, key) in keys.char_indices() {
            d.update(move |s| s.edit(MAIN, i..i, &key.to_string()).unwrap())
                .unwrap();
            assert!(d.state().is_stale());
            if i == 0 {
                // A save sees the edit without waiting for the preview.
                let saved = d.read(|w| w.project().file_bytes(MAIN).unwrap()[0]).await;
                assert_eq!(saved, Some(b'q'));
                assert!(d.state().pending);
            }
            gloo_timers::future::TimeoutFuture::new(0).await;
        }
        let result = settled(&mut view).await;
        let token = result.current_generation().unwrap();
        let attempts = token.number() - before.number();
        assert!(
            (1..=3).contains(&attempts),
            "{attempts} compilations for 30 keys"
        );
        assert_eq!(result.requested, 16 + keys.len() as u64);
        let text = d
            .query(token, |l| l.source(MAIN).unwrap().text().to_owned())
            .await;
        assert_eq!(text.unwrap(), format!("{keys}a{}", "x".repeat(16)));

        // Keep editing faster than the quiet period for longer than the
        // batch deadline. At least one preview must arrive before we stop.
        for _ in 0..40 {
            d.update(|s| s.edit(MAIN, 0..0, "x").unwrap()).unwrap();
            gloo_timers::future::TimeoutFuture::new(4).await;
        }
        assert_ne!(d.state().snapshot.layout_generation, Some(token));
        assert!(settled(&mut view).await.current_generation().is_some());
    }
}

type Reply = oneshot::Sender<Result<PackageBundle, PackageResolveError>>;
struct Controlled(mpsc::UnboundedSender<(PackageSpec, Reply)>);

impl PackageSource for Controlled {
    fn resolve<'a>(&'a self, spec: &'a PackageSpec) -> PackageResolveFuture<'a> {
        let (tx, rx) = oneshot::channel();
        self.0.send((spec.clone(), tx)).unwrap();
        Box::pin(async move { rx.await.unwrap() })
    }
}

fn bundle(name: &str, lib: &str) -> PackageBundle {
    PackageBundle::builder(format!("@preview/{name}:1.0.0").parse().unwrap())
        .file(
            "typst.toml",
            format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nentrypoint = \"lib.typ\""),
        )
        .file("lib.typ", lib)
        .build()
        .unwrap()
}

pub async fn packages() {
    let (tx, mut calls) = mpsc::unbounded_channel();
    let d = Driver::with_packages(session(IMPORT), Arc::new(Controlled(tx)));
    let mut updates = d.subscribe();
    let (pin, first) = calls.recv().await.unwrap();
    assert_eq!(pin.to_string(), "@preview/outer:1.0.0");
    assert_eq!(&*d.state().fetching, std::slice::from_ref(&pin));
    d.update(|s| s.edit(MAIN, 0..0, "Hi ").unwrap()).unwrap();
    loop {
        let state = updates.next().await.unwrap();
        if !state.pending {
            assert_eq!(state.snapshot.revision, 2);
            assert!(state.is_busy());
            break;
        }
    }
    let error = PackageResolveError::Retrieval {
        spec: pin.clone(),
        message: "offline".into(),
    };
    first.send(Err(error.clone())).unwrap();
    let failed = settled(&mut updates).await;
    assert_eq!(&*failed.failures, &[(pin.clone(), error)]);
    d.update(|s| s.edit(MAIN, 0..3, "").unwrap()).unwrap();
    assert_eq!(settled(&mut updates).await.failures, failed.failures);
    assert!(calls.try_recv().is_err());
    d.retry_package(pin.clone()).unwrap();
    d.retry_package(pin.clone()).unwrap();
    let (retried, retry) = calls.recv().await.unwrap();
    assert_eq!(retried, pin);
    let outer = bundle(
        "outer",
        "#import \"@preview/inner:1.0.0\": inner\n#let value = inner",
    );
    retry.send(Ok(outer.clone())).unwrap();
    let (nested, next) = calls.recv().await.unwrap();
    let inner = bundle("inner", "#let inner = [Success]");
    assert_eq!(&nested, inner.spec());
    next.send(Ok(inner.clone())).unwrap();
    let ready = settled(&mut updates).await;
    assert!(ready.current_generation().is_some());
    assert!(ready.failures.is_empty() && ready.snapshot.missing_packages.is_empty());
    assert_eq!(&*ready.resolved, &[outer, inner]);
    assert!(calls.try_recv().is_err());
}

pub async fn replacement_and_shutdown() {
    let (tx, mut calls) = mpsc::unbounded_channel();
    let d = Driver::with_packages(session(IMPORT), Arc::new(Controlled(tx)));
    let mut updates = d.subscribe();
    let (_, mut late) = calls.recv().await.unwrap();
    let manual = bundle("outer", "#let value = [Manual]");
    d.update(move |s| {
        s.replace_package_overrides(PackageBundleSet::from_bundles([manual]).unwrap());
    })
    .unwrap();
    let ready = settled(&mut updates).await;
    assert!(ready.current_generation().is_some() && ready.resolved.is_empty());
    late.closed().await;
    assert!(
        late.send(Ok(bundle("outer", "#let value = [Remote]")))
            .is_err()
    );
    d.update(|s| s.replace_package_overrides(PackageBundleSet::new()))
        .unwrap();
    let (_, mut pending) = calls.recv().await.unwrap();
    assert!(d.state().is_stale());
    d.shutdown();
    pending.closed().await;
    assert!(updates.next().await.is_none());
    assert!(d.update(|_| panic!("closed")).is_err());
    assert!(d.read(|_| ()).await.is_none());

    let (tx, mut calls) = mpsc::unbounded_channel();
    let source = GatedPackages::new(Controlled(tx), PackagePolicy::deny_all());
    let denied = Driver::with_packages(session(IMPORT), Arc::new(source));
    let result = settled(&mut denied.subscribe()).await;
    assert!(matches!(
        result.failures[0].1,
        PackageResolveError::Denied { .. }
    ));
    assert!(calls.try_recv().is_err());
    let closed = Driver::new(session(IMPORT));
    let result = settled(&mut closed.subscribe()).await;
    assert_eq!(result.snapshot.missing_packages.len(), 1);
    assert!(result.failures.is_empty());

    // Neither an unfinished source nor a waiting viewer owns the driver.
    let (tx, mut calls) = mpsc::unbounded_channel();
    let d = Driver::with_packages(session(IMPORT), Arc::new(Controlled(tx)));
    let (_, mut pending) = calls.recv().await.unwrap();
    let mut view = d.subscribe();
    assert!(view.next().await.unwrap().is_busy());
    drop(d);
    pending.closed().await;
    assert!(view.next().await.is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ordered_edits_checked_queries_and_latest_only_delivery() {
    pollster::block_on(burst());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pending_notifies_once_but_counts_every_submission() {
    let mut s = session("First");
    s.compile();
    let d = Driver::new(s);
    let mut view = d.subscribe();
    assert!(
        pollster::block_on(view.next())
            .unwrap()
            .current_generation()
            .is_some()
    );
    let (release, wait) = std::sync::mpsc::channel();
    d.update(move |_| {
        wait.recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    })
    .unwrap();
    let pending = pollster::block_on(view.next()).unwrap();
    assert!(pending.is_stale() && pending.current_generation().is_none());
    d.update(|s| s.set_file(MAIN, "Second").unwrap()).unwrap();
    assert_eq!(d.state().requested, 2);
    let mut next = std::pin::pin!(view.next());
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(next.as_mut().poll(&mut cx).is_pending());
    release.send(()).unwrap();
    let ready = pollster::block_on(next).unwrap();
    assert_eq!(ready.requested, 2);
    assert!(ready.current_generation().is_some());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn retry_once_then_acquire_transitive_imports() {
    pollster::block_on(packages());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn temporary_overrides_preserve_acquired_bundles_for_persistence() {
    pollster::block_on(async {
        let (tx, mut calls) = mpsc::unbounded_channel();
        let d = Driver::with_packages(session(IMPORT), Arc::new(Controlled(tx)));
        let mut updates = d.subscribe();
        let (_, reply) = calls.recv().await.unwrap();
        let remote = bundle("outer", "#let value = [Remote]");
        reply.send(Ok(remote.clone())).unwrap();
        let acquired = settled(&mut updates).await;
        assert_eq!(&*acquired.resolved, &[remote]);

        let manual = bundle("outer", "#let value = [Manual]");
        d.update(move |s| {
            s.replace_package_overrides(PackageBundleSet::from_bundles([manual]).unwrap());
        })
        .unwrap();
        assert_eq!(settled(&mut updates).await.resolved, acquired.resolved);

        d.update(|s| s.replace_package_overrides(PackageBundleSet::new()))
            .unwrap();
        let restored = settled(&mut updates).await;
        assert!(restored.current_generation().is_some());
        assert_eq!(restored.resolved, acquired.resolved);
        assert!(calls.try_recv().is_err());
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn manual_packages_and_shutdown_cancel_pending_resolution() {
    pollster::block_on(replacement_and_shutdown());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn superseded_success_is_never_delivered_even_if_the_next_compile_fails() {
    use std::sync::mpsc::{Sender, channel};
    use std::time::Duration;
    use typst_session::typst_embed::SyncPackageSource;

    // A test-only synchronous world lookup is a deterministic checkpoint
    // inside Typst, before the result is available to the driver.
    struct Pause(Sender<Sender<()>>);
    impl SyncPackageSource for Pause {
        fn resolve_sync(&self, _: &PackageSpec) -> Result<PackageBundle, PackageResolveError> {
            let (resume, wait) = channel();
            self.0.send(resume).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(bundle("outer", "#let value = [Intermediate]"))
        }
    }

    let (pause, paused) = channel();
    let world = session("")
        .world()
        .environment()
        .world_builder(Project::from_source("First"))
        .lazy_package_source(Arc::new(Pause(pause)))
        .build()
        .unwrap();
    let d = Driver::new(Session::new(world));
    let mut updates = d.subscribe();
    let first = pollster::block_on(settled(&mut updates));
    d.update(|s| s.set_file(MAIN, IMPORT).unwrap()).unwrap();
    let resume = paused.recv_timeout(Duration::from_secs(10)).unwrap();
    d.update(|s| s.set_file(MAIN, "#oops()").unwrap()).unwrap();
    resume.send(()).unwrap();
    let failed = pollster::block_on(settled(&mut updates));
    assert_eq!(failed.snapshot.report.unwrap().generation.number(), 3);
    assert_eq!(
        failed.snapshot.layout_generation,
        first.current_generation()
    );
    assert_eq!(failed.snapshot.pages, first.snapshot.pages);
    assert!(failed.is_stale());
}
