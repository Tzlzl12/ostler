//! Real SDK Guests, driven without a background executor or wall-clock races.
#[path = "astra_sdk/build.rs"]
mod build;

use event_listener::Event;
use futures::{FutureExt, future::poll_fn, join};
use ostler::{
    CapabilityId, CompilationLimits, CompileError, ContractLimits, Engine, EngineConfig, runtime::*,
};
use ostler_build::{BuildOptions, componentize};
use std::{
    cell::Cell,
    future::{Future, pending},
    pin::{Pin, pin},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

#[path = "astra_runtime/driver.rs"]
mod driver;
#[path = "astra_runtime/execution.rs"]
mod execution;
#[path = "astra_runtime/lifecycle.rs"]
mod lifecycle;
#[path = "astra_runtime/run.rs"]
mod run;

static PROVIDER: LazyLock<Vec<u8>> = LazyLock::new(|| {
    build::build_guests();
    componentize(&build::guest("provider"), &BuildOptions::default()).unwrap()
});
static CONSUMER: LazyLock<Vec<u8>> = LazyLock::new(|| {
    LazyLock::force(&PROVIDER);
    componentize(&build::guest("consumer"), &BuildOptions::default()).unwrap()
});

static ROLLBACK: LazyLock<Vec<u8>> = LazyLock::new(|| {
    assert!(
        build::cargo("build")
            .current_dir(build::fixture().join("../astra_runtime"))
            .status()
            .unwrap()
            .success()
    );
    componentize(&build::guest("rollback"), &BuildOptions::default()).unwrap()
});

fn engine_with_one_slot() -> Engine {
    Engine::with_config(EngineConfig {
        compilation: CompilationLimits {
            max_compiled_components: 1,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap()
}

fn full(engine: &Engine) {
    assert!(matches!(
        engine.compile(&PROVIDER),
        Err(CompileError::ObjectLimit)
    ));
}

fn store() -> CapabilityId {
    CapabilityId::new(&ContractLimits::default(), "store", "1.0.0+one").unwrap()
}

async fn read(instance: &Instance) -> Vec<u8> {
    instance
        .call(&store(), "read-key", br#"["current"]"#.to_vec())
        .await
        .unwrap()
}

async fn write(instance: &Instance, n: u32) {
    let result = instance
        .call(&store(), "write", format!("[{n}]").into_bytes())
        .await
        .unwrap();
    assert_eq!(result, n.to_string().as_bytes());
}

async fn exercise(consumer: &Instance, n: u32) {
    let probe = CapabilityId::new(&ContractLimits::default(), "probe", "1.0.0-rc.1+guest").unwrap();
    // The compiled Guest checks opt.is_bound(), writes via rw, requires a
    // MethodDenied response for ro.write(999), then reads through ro.
    let output = consumer
        .call(&probe, "exercise", format!("[{n}]").into_bytes())
        .await
        .unwrap();
    assert_eq!(output, n.to_string().as_bytes());
}

#[derive(Clone)]
struct ManualClock {
    now: Arc<Mutex<Instant>>,
    tick: Arc<Event>,
}

impl ManualClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            now: Arc::new(Mutex::new(Instant::now())),
            tick: Arc::new(Event::new()),
        })
    }

    fn advance(&self, duration: Duration) {
        *self.now.lock().unwrap() += duration;
        self.tick.notify(usize::MAX);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }

    fn sleep_until(&self, at: Instant) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let clock = self.clone();
        Box::pin(async move {
            loop {
                let listener = clock.tick.listen();
                if clock.now() >= at {
                    return;
                }
                listener.await;
            }
        })
    }
}

fn config() -> RuntimeConfig {
    RuntimeConfig::new(ManualClock::new())
}

#[derive(Default)]
struct Signal(AtomicBool);

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

// All wake sources here run synchronously on the test thread. A missing wake
// or unbounded self-wake must fail the test instead of hanging the workspace.
#[track_caller]
fn drive<F: Future>(future: F) -> F::Output {
    let signal = Arc::new(Signal::default());
    let waker = Waker::from(signal.clone());
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    for _ in 0..10_000 {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        assert!(
            signal.0.swap(false, Ordering::SeqCst),
            "stalled without a wake"
        );
    }
    panic!("driver made no bounded progress");
}

// Run until the caller can inspect an intermediate state, retaining the Driver.
fn while_open<F: Future>(mut driver: Pin<&mut impl Future>, operation: F) -> F::Output {
    let mut operation = pin!(operation);
    drive(poll_fn(|cx| {
        if let Poll::Ready(output) = operation.as_mut().poll(cx) {
            return Poll::Ready(output);
        }
        assert!(
            driver.as_mut().poll(cx).is_pending(),
            "premature driver exit"
        );
        Poll::Pending
    }))
}
