//! Compile the API in two independent dependency graphs. Only the host graph
//! enables the SDK host feature. Child Cargo inherits scripts/cargo-safe limits.
use std::{
    fs,
    path::Path,
    process::Command,
    sync::{Arc, LazyLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use api::{OtherStoreApi, ProbeApi, StoreApi};
use futures::{FutureExt, channel::oneshot, executor::block_on, future::BoxFuture, join};
use ostler::{
    CapabilityId, CompilationLimits, CompileError, ContractLimits, Engine, EngineConfig,
    runtime::{
        CallError, CleanupOutcome, Clock, FaultKind, GuestError, ReturnedError, RuntimeConfig,
    },
};
use ostler_build::{BuildOptions, componentize};
use ostler_sdk::{
    Json, capability,
    host::{ApplicationSource, TypedCallError},
};

struct Guests {
    provider: Vec<u8>,
    consumer: Vec<u8>,
}

static GUESTS: LazyLock<Guests> = LazyLock::new(|| {
    const TARGET: &str = "wasm32-unknown-unknown";
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let output = root.join("target/astra-guest");
    assert!(
        Command::new(env!("CARGO"))
            .current_dir(root.join("crates/ostler/tests/astra_sdk"))
            .args([
                "build",
                "--locked",
                "--workspace",
                "--release",
                "--target",
                TARGET,
                "--target-dir"
            ])
            .arg(&output)
            .status()
            .unwrap()
            .success()
    );
    let build = |name| {
        let core = fs::read(output.join(TARGET).join("release").join(name)).unwrap();
        componentize(&core, &BuildOptions::default()).unwrap()
    };
    Guests {
        provider: build("astra_provider.wasm"),
        consumer: build("astra_consumer.wasm"),
    }
});

struct HostClock;

impl Clock for HostClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep_until(&self, at: Instant) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let (wake, timer) = oneshot::channel();
            // Dropping the sleeping future disconnects the cancellation channel.
            let (cancel, cancelled) = mpsc::channel::<()>();
            thread::spawn(move || {
                let remaining = at.saturating_duration_since(Instant::now());
                if let Err(mpsc::RecvTimeoutError::Timeout) = cancelled.recv_timeout(remaining) {
                    let _ = wake.send(());
                }
            });
            timer.await.unwrap();
            drop(cancel);
        })
    }
}

fn config() -> RuntimeConfig {
    RuntimeConfig::new(Arc::new(HostClock))
}

// SD-T04–07/10/56/59/60. The real Consumer checks that its read-only alias
// rejects a dynamic write, then reads the value written via its typed client.
#[test]
fn typed_and_dynamic_calls_share_state_and_preserve_full_wire_identity() {
    let engine = Engine::new().unwrap();
    let provider = engine.compile(&GUESTS.provider).unwrap();
    let consumer = engine.compile(&GUESTS.consumer).unwrap();
    let run = block_on(engine.run(config(), |runtime| async move {
        let instance = runtime.start(&provider).await.unwrap();
        let first = StoreApi::client(&instance).unwrap();
        let second = OtherStoreApi::client(&instance).unwrap();
        let id = CapabilityId::new(&ContractLimits::default(), "store", "1.0.0+one").unwrap();
        assert_eq!(first.write(17).await.unwrap(), 17);
        assert_eq!(
            instance
                .call(&id, "read-key", br#"["current"]"#.to_vec())
                .await
                .unwrap(),
            b"17"
        );
        instance.call(&id, "write", b"[23]".to_vec()).await.unwrap();
        assert_eq!(first.read("current".into()).await.unwrap(), 23);
        assert_eq!(second.read("current".into()).await.unwrap(), 200);
        let bound = runtime
            .instantiate(&consumer)
            .bind("ro", &instance)
            .unwrap()
            .bind("rw", &instance)
            .unwrap()
            .start()
            .await
            .unwrap();
        let probe = ProbeApi::client(&bound).unwrap();
        assert_eq!(probe.exercise(31).await.unwrap(), 31);
        assert_eq!(first.read("current".into()).await.unwrap(), 31);
        let stopped = bound.stop().await.unwrap();
        assert!(matches!(
            stopped.terminated[0].cleanup,
            CleanupOutcome::Completed
        ));
        assert!(matches!(
            probe.exercise(32).await,
            Err(TypedCallError::Call(CallError::NotStarted(_)))
        ));
        Ok::<_, ()>(first.read("current".into()).await.unwrap())
    }))
    .unwrap();
    assert_eq!(run.value, 31);
    assert!(run.shutdown.is_clean());
    assert_eq!(run.shutdown.terminated.len(), 1);
    assert!(matches!(
        run.shutdown.terminated[0].cleanup,
        CleanupOutcome::Completed
    ));
}

// A business type in the interface crate must survive host feature unification.
pub struct IncompatibleHostClient;
pub type HostClient = String;

// The relative trait path grows when moved into generated submodules, but
// the associated item must stay outside the qualified trait path.
pub trait Wire {
    type Reply;
}
impl Wire for HostClient {
    type Reply = String;
}

// Deliberately incompatible peer. The contract only describes names, so the
// Guest must handle a wrong request and the Host must handle wrong reply types.
#[capability(name = "store", version = "1.0.0+one", codec = Json)]
pub trait Incompatible {
    #[wire("read-key")]
    fn read(&mut self, key: HostClient) -> Result<<HostClient as self::Wire>::Reply, u32>;
    fn write(&mut self, value: String) -> Result<u32, String>;
}

// SD-T20–22/29. A peer can report provider-fault without trapping.
#[test]
fn guest_reports_keep_the_store_but_a_real_trap_ends_it() {
    let engine = Engine::new().unwrap();
    let component = engine.compile(&GUESTS.provider).unwrap();
    let run = block_on(engine.run(config(), |runtime| async move {
        let instance = runtime.start(&component).await.unwrap();
        let client = StoreApi::client(&instance).unwrap();
        let wrong: IncompatibleApi::HostClient = IncompatibleApi::client(&instance).unwrap();
        client.write(41).await.unwrap();
        assert!(matches!(
            client.read("error".into()).await,
            Err(TypedCallError::Application {source: ApplicationSource::Guest, error}) if error == "application"
        ));
        assert!(matches!(
            wrong.read("error".into()).await,
            Err(TypedCallError::DecodeApplication {source: ApplicationSource::Guest, bytes}) if bytes == br#""application""#
        ));
        assert!(matches!(
            wrong.read("current".into()).await,
            Err(TypedCallError::Decode(bytes)) if bytes == b"41"
        ));
        assert!(matches!(
            wrong.write("invalid".into()).await,
            Err(TypedCallError::Call(CallError::Returned(ReturnedError::GuestReported(GuestError::ProviderFault))))
        ));
        assert_eq!(client.read("current".into()).await.unwrap(), 41);
        let error = client.read("trap".into()).await.unwrap_err();
        let TypedCallError::Call(CallError::ExecutionFault(summary)) = error else {
            panic!("{error:?}")
        };
        assert_eq!(summary.id, instance.id());
        assert!(matches!(summary.fault.kind, FaultKind::WasmTrap));
        assert!(matches!(
            client.read("current".into()).await,
            Err(TypedCallError::Call(CallError::NotStarted(_)))
        ));
        Ok::<_, ()>(())
    })).unwrap();
    assert!(run.shutdown.terminated.is_empty());
}

// SD-T24/25/33/61. Engine::run explicitly closes its Runtime, so use manual
// Drivers here to distinguish dropping the last control from explicit shutdown.
#[test]
fn retained_clients_do_not_pin_a_runtime_or_the_shared_compilation_permit() {
    let engine = Engine::with_config(EngineConfig {
        compilation: CompilationLimits {
            max_compiled_components: 1,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let component = engine.compile(&GUESTS.provider).unwrap();
    let (a, da) = engine.runtime(config()).unwrap();
    let (b, db) = engine.runtime(config()).unwrap();
    let exercise = async {
        let first = async {
            let left = async {
                let ia = a.start(&component).await.unwrap();
                let ib = b.start(&component).await.unwrap();
                drop(component);
                let ca = StoreApi::client(&ia).unwrap();
                let cb = StoreApi::client(&ib).unwrap();
                drop(ia);
                drop(ib);
                ca.write(13).await.unwrap();
                assert_eq!(cb.read("current".into()).await.unwrap(), 0);
                cb.write(27).await.unwrap();
                assert_eq!(ca.read("current".into()).await.unwrap(), 13);
                drop(a);
                (ca, cb)
            };
            let (report, (ca, cb)) = join!(da.run(), left);
            let report = report.unwrap();
            assert!(report.is_clean());
            assert_eq!(report.terminated.len(), 1);
            assert!(matches!(
                engine.compile(&GUESTS.provider),
                Err(CompileError::ObjectLimit)
            ));
            assert_eq!(cb.read("current".into()).await.unwrap(), 27);
            drop(b);
            (ca, cb)
        };
        let (report, (ca, cb)) = join!(db.run(), first);
        let report = report.unwrap();
        assert!(report.is_clean());
        assert_eq!(report.terminated.len(), 1);
        let _replacement = engine.compile(&GUESTS.provider).unwrap();
        for client in [ca, cb] {
            assert!(matches!(
                client.read("current".into()).now_or_never(),
                Some(Err(TypedCallError::Call(CallError::NotStarted(_))))
            ));
        }
    };
    // A client accidentally retaining control must fail instead of hanging CI.
    let timeout = HostClock.sleep_until(Instant::now() + Duration::from_secs(30));
    assert!(
        matches!(
            block_on(futures::future::select(Box::pin(exercise), timeout)),
            futures::future::Either::Left(_)
        ),
        "Driver failed to shut down with only clients retained"
    );
}
