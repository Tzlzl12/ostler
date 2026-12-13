//! EO, joint 11. The Driver must progress without Receiver activity.
#[path = "astra_sdk/build.rs"]
mod build;
#[path = "astra_observation/delivery.rs"]
mod delivery;
#[path = "astra_observation/guest.rs"]
mod guest;

use event_listener::Event as Tick;
use futures::{FutureExt, future::BoxFuture};
use ostler::{CompilationLimits, Engine, EngineConfig, runtime::*};
use ostler_contract::{
    CapabilityId, ContractLimits, ExportDecl, ImportDecl, PluginContract, PluginDescriptor,
};
use std::{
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
struct Time(Arc<Mutex<Instant>>, Arc<Tick>);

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

fn setup(engine: &Engine, configure: impl FnOnce(&mut RuntimeConfig)) -> (Runtime, Pump) {
    let time = Time(Arc::new(Mutex::new(Instant::now())), Arc::new(Tick::new()));
    let mut config = RuntimeConfig::new(Arc::new(time.clone()));
    configure(&mut config);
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
fn observed(
    engine: &Engine, options: ObservationOptions, configure: impl FnOnce(&mut Limits),
) -> (Runtime, Pump, ObservationReceiver) {
    let (tx, rx) = observation_channel(options).unwrap();
    let (rt, pump) = setup(engine, |cfg| {
        cfg.observation = Some(tx);
        configure(&mut cfg.limits);
    });
    assert_eq!(rx.stats().end, ObservationEnd::Active);
    (rt, pump, rx)
}
fn detailed() -> ObservationOptions {
    ObservationOptions {
        level: ObservationLevel::Detailed,
        ..Default::default()
    }
}
// No prior reads in these cases, so enqueued events must be a FIFO prefix.
fn drain(mut rx: ObservationReceiver, runtime: RuntimeId, end: ObservationEnd) -> Vec<Event> {
    let stats = rx.stats();
    assert_eq!(stats.end, end);
    assert!(!stats.saturated);
    assert_eq!(stats.attempted, stats.enqueued + stats.dropped_full);
    let mut events = Vec::new();
    for seq in 1..=stats.enqueued {
        let event = rx.recv().now_or_never().unwrap().unwrap();
        assert_eq!(event.runtime, runtime);
        assert_eq!(event.seq, seq);
        events.push(event);
    }
    assert!(rx.recv().now_or_never().unwrap().is_none());
    assert_eq!(rx.stats(), stats);
    events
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

#[derive(Default)]
struct Leaf {
    gate: Option<futures::channel::oneshot::Receiver<()>>,
    dropped: Arc<AtomicBool>,
}
impl HostProvider for Leaf {
    fn call<'a>(
        &'a mut self, req: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
        Box::pin(async move {
            if let Some(gate) = self.gate.take() {
                gate.await.unwrap();
            }
            match req.payload {
                b"panic" => panic!("{}", "语".repeat(512)),
                b"1" | br#"["current"]"# => Ok(b"1".to_vec()),
                bytes => Err(bytes.to_vec()),
            }
        })
    }
}
impl Drop for Leaf {
    fn drop(&mut self) {
        assert!(!self.dropped.swap(true, Ordering::SeqCst));
    }
}
