//! HA and joint 5/7/9. All transitions are driven by the real Runtime.
#[path = "astra_sdk/build.rs"]
mod build;
#[path = "astra_native/callback.rs"]
mod callback;
#[path = "astra_native/guest.rs"]
mod guest;
#[path = "astra_native/ownership.rs"]
mod ownership;
#[path = "astra_native/work.rs"]
mod work;

use event_listener::Event;
use futures::{FutureExt, future::BoxFuture};
use ostler::{CompilationLimits, Engine, EngineConfig, runtime::*};
use ostler_contract::{
    CapabilityId, ContractLimits, ExportDecl, ImportDecl, PluginContract, PluginDescriptor,
    Requirement,
};
use std::{
    cell::Cell,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

const VERSION: &str = "1.0.0+one";
fn store() -> CapabilityId {
    CapabilityId::new(&ContractLimits::default(), "store", VERSION).unwrap()
}

fn descriptor(version: &str, methods: &[&str], imports: Vec<ImportDecl>) -> PluginDescriptor {
    let limits = ContractLimits::default();
    let export = ExportDecl {
        name: "store".into(),
        version: version.into(),
        methods: methods.iter().map(|s| s.to_string()).collect(),
    };
    let contract = PluginContract::new(&limits, [export], imports).unwrap();
    PluginDescriptor::new(&limits, contract, None).unwrap()
}

fn spec(p: impl HostProvider) -> ProviderSpec {
    ProviderSpec::new(descriptor(VERSION, &["read-key", "write"], vec![]), p)
}

#[derive(Clone)]
struct Time(Arc<Mutex<Instant>>, Arc<Event>);

impl Time {
    fn advance(&self, n: u64) {
        *self.0.lock().unwrap() += Duration::from_secs(n);
        self.1.notify(usize::MAX);
    }
}
impl Clock for Time {
    fn now(&self) -> Instant {
        *self.0.lock().unwrap()
    }
    fn sleep_until(&self, at: Instant) -> BoxFuture<'static, ()> {
        let time = self.clone();
        Box::pin(async move {
            loop {
                let tick = time.1.listen();
                if time.now() >= at {
                    break;
                }
                tick.await;
            }
        })
    }
}

#[derive(Default)]
struct Signal(AtomicBool);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

struct Pump {
    time: Time,
    driver: BoxFuture<'static, DriverOutcome>,
    signal: Arc<Signal>,
}

fn setup(engine: &Engine, configure: impl FnOnce(&mut Limits)) -> (Runtime, Pump) {
    let time = Time(Arc::new(Mutex::new(Instant::now())), Arc::new(Event::new()));
    let mut config = RuntimeConfig::new(Arc::new(time.clone()));
    configure(&mut config.limits);
    let (runtime, driver) = engine.runtime(config).unwrap();
    (
        runtime,
        Pump {
            time,
            driver: Box::pin(driver.run()),
            signal: Arc::default(),
        },
    )
}
fn domain() -> (Runtime, Pump) {
    setup(&Engine::new().unwrap(), |_| {})
}

impl Pump {
    // Allow an initial poll, then require genuine wakes. A permanently
    // pending provider must quiesce without spinning the driver.
    fn settle(&mut self) -> Option<DriverOutcome> {
        let waker = Waker::from(self.signal.clone());
        for _ in 0..10_000 {
            self.signal.0.store(false, Ordering::SeqCst);
            if let Poll::Ready(report) = self.driver.as_mut().poll(&mut Context::from_waker(&waker))
            {
                return Some(report);
            }
            if !self.signal.0.load(Ordering::SeqCst) {
                return None;
            }
        }
        panic!("Driver never yielded")
    }
    fn idle(&mut self) {
        assert!(self.settle().is_none())
    }
    #[track_caller]
    fn run<F: Future>(&mut self, op: F) -> F::Output {
        let mut op = std::pin::pin!(op);
        if let Some(out) = op.as_mut().now_or_never() {
            return out;
        }
        self.idle();
        op.now_or_never().expect("operation stalled")
    }
    fn finish(mut self, rt: &Runtime) -> Arc<ShutdownReport> {
        let mut stop = std::pin::pin!(rt.shutdown());
        assert!(stop.as_mut().now_or_never().is_none());
        let report = self.settle().unwrap().unwrap();
        assert!(Arc::ptr_eq(&report, &stop.now_or_never().unwrap().unwrap()));
        report
    }
}

type Log = Arc<Mutex<Vec<&'static str>>>;
fn log() -> Log {
    Arc::default()
}

struct Echo(Log, Cell<u32>);
impl Echo {
    fn new(log: &Log) -> Self {
        Self(log.clone(), Cell::new(0))
    }
}
impl HostProvider for Echo {
    fn call<'a>(
        &'a mut self, request: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
        self.0.lock().unwrap().push("call");
        Box::pin(async move {
            self.1.set(self.1.get() + 1);
            Ok(request.payload.to_vec())
        })
    }
    fn stop(&mut self, _: StopContext) -> ProviderFuture<'_, ProviderResult<()>> {
        self.0.lock().unwrap().push("stop");
        Box::pin(async { Ok(()) })
    }
}
impl Drop for Echo {
    fn drop(&mut self) {
        self.0.lock().unwrap().push("drop");
    }
}

async fn call(i: &Instance, bytes: &[u8]) -> Result<Vec<u8>, CallError> {
    i.call(&store(), "write", bytes.to_vec()).await
}
