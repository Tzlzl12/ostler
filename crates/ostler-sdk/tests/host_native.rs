//! SD-T04, 18–21, 23, 31–33. All calls go through a real Driver and Native instance.
#![cfg(all(feature = "host", not(target_arch = "wasm32")))]

use futures::{FutureExt, channel::oneshot, future::BoxFuture};
use ostler::{
    CapabilityId, ContractLimits, Engine, ExportDecl, PluginContract, PluginDescriptor, runtime::*,
};
use ostler_sdk::{
    Codec, CodecError, capability,
    host::{ApplicationSource, ClientError, DispatchError, TypedCallError},
};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

#[capability(name="store", version="1.0.0+binary", codec=Binary)]
pub trait Store {
    #[wire("read-key")]
    fn read(&mut self, page: u8, key: u8) -> Result<u16, u8>;
}

struct Binary;
impl Codec<(u8, u8)> for Binary {
    fn encode(&(page, key): &(u8, u8)) -> Result<Vec<u8>, CodecError> {
        if page == 0 {
            return Err(CodecError);
        }
        Ok(vec![0xff, page, key])
    }
    fn decode(bytes: &[u8]) -> Result<(u8, u8), CodecError> {
        match *bytes {
            [0xff, page, key] if page != 0 => Ok((page, key)),
            _ => Err(CodecError),
        }
    }
}
impl Codec<u16> for Binary {
    fn encode(value: &u16) -> Result<Vec<u8>, CodecError> {
        Ok(value.to_be_bytes().to_vec())
    }
    fn decode(bytes: &[u8]) -> Result<u16, CodecError> {
        Ok(u16::from_be_bytes(
            bytes.try_into().map_err(|_| CodecError)?,
        ))
    }
}
impl Codec<u8> for Binary {
    fn encode(value: &u8) -> Result<Vec<u8>, CodecError> {
        Ok(vec![0xee, *value])
    }
    fn decode(bytes: &[u8]) -> Result<u8, CodecError> {
        match *bytes {
            [0xee, code] => Ok(code),
            _ => Err(CodecError),
        }
    }
}

fn capability() -> CapabilityId {
    CapabilityId::new(&ContractLimits::default(), "store", "1.0.0+binary").unwrap()
}

#[derive(Default)]
struct Native {
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    gate: Option<oneshot::Receiver<()>>,
    callback: Option<Box<dyn FnOnce() + Send>>,
    protocol_error: Option<DispatchError>,
}

impl Store for Native {
    fn read(&mut self, page: u8, key: u8) -> Result<u16, u8> {
        if page == 2 {
            Err(key)
        } else {
            Ok(u16::from_be_bytes([page, key]))
        }
    }
}

impl HostProvider for Native {
    fn call<'a>(
        &'a mut self, request: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request.payload.to_vec());
            assert_eq!(request.caller, Caller::Host);
            if let Some(expected) = self.protocol_error {
                assert_eq!(StoreApi::dispatch_native(self, &request), Err(expected));
                return Err(b"bad request".to_vec());
            }
            assert_eq!(request.capability, &capability());
            assert_eq!(request.method, "read-key");
            if let Some(callback) = self.callback.take() {
                callback();
            }
            if let Some(gate) = self.gate.take() {
                gate.await.unwrap();
            }
            match request.payload {
                [0xff, 3, _] => Ok(vec![1, 2, 3]),
                [0xff, 4, _] => Err(vec![0xee, 9, 8]),
                _ => StoreApi::dispatch_native(self, &request).unwrap(),
            }
        })
    }
}

struct Frozen(Instant);
impl Clock for Frozen {
    fn now(&self) -> Instant {
        self.0
    }
    fn sleep_until(&self, at: Instant) -> BoxFuture<'static, ()> {
        if at <= self.0 {
            Box::pin(async {})
        } else {
            Box::pin(std::future::pending())
        }
    }
}

struct Domain {
    runtime: Runtime,
    driver: BoxFuture<'static, DriverOutcome>,
}

impl Domain {
    fn new() -> Self {
        Self::with_limits(Limits::default())
    }
    fn with_limits(limits: Limits) -> Self {
        let mut config = RuntimeConfig::new(Arc::new(Frozen(Instant::now())));
        config.limits = limits;
        let (runtime, driver) = Engine::new().unwrap().runtime(config).unwrap();
        Self {
            runtime,
            driver: Box::pin(driver.run()),
        }
    }
    fn run<F: Future>(&mut self, op: F) -> F::Output {
        let mut op = std::pin::pin!(op);
        for _ in 0..100 {
            if let Some(value) = op.as_mut().now_or_never() {
                return value;
            }
            assert!(self.driver.as_mut().now_or_never().is_none());
        }
        panic!("operation stalled")
    }
    fn finish(self) {
        drop(self.runtime);
        let mut driver = self.driver;
        for _ in 0..100 {
            if let Some(report) = driver.as_mut().now_or_never() {
                report.unwrap();
                return;
            }
        }
        panic!("last control dropped but driver did not finish");
    }
    fn provide(&mut self, provider: impl HostProvider, export: ExportDecl) -> Instance {
        let limits = ContractLimits::default();
        let contract = PluginContract::new(&limits, [export], []).unwrap();
        let descriptor = PluginDescriptor::new(&limits, contract, None).unwrap();
        let rt = self.runtime.clone();
        self.run(rt.provide(ProviderSpec::new(descriptor, provider)))
            .unwrap()
    }
    fn client(&mut self, provider: Native) -> StoreApi::HostClient {
        StoreApi::client(&self.provide(provider, StoreApi::export())).unwrap()
    }
}

// SD-T04/18/19/20/21/31. The raw request and reply are independent wire oracles.
#[test]
fn binary_calls_preserve_the_execution_stage_and_native_origin() {
    let mut domain = Domain::new();
    let provider = Native::default();
    let requests = provider.requests.clone();
    let instance = domain.provide(provider, StoreApi::export());
    let client = StoreApi::client(&instance).unwrap();
    assert!(matches!(
        client.read(0, 7).now_or_never(),
        Some(Err(TypedCallError::Encode))
    ));
    assert_eq!(domain.run(client.read(1, 7)).unwrap(), 0x0107);
    assert!(matches!(
        domain.run(client.read(2, 9)),
        Err(TypedCallError::Application {
            source: ApplicationSource::Native,
            error: 9
        })
    ));
    let malformed = domain.run(client.read(3, 6));
    assert!(matches!(malformed, Err(TypedCallError::Decode(bytes)) if bytes == [1, 2, 3]));
    let malformed = domain.run(client.read(4, 5));
    assert!(matches!(
        malformed,
        Err(TypedCallError::DecodeApplication {
            source: ApplicationSource::Native, bytes
        }) if bytes == [0xee, 9, 8]
    ));
    let raw = domain.run(instance.call(&capability(), "read-key", vec![0xff, 2, 8]));
    assert!(matches!(
        raw,
        Err(CallError::Returned(ReturnedError::NativeApplication(bytes))) if *bytes == [0xee, 8]
    ));
    assert_eq!(
        *requests.lock().unwrap(),
        [
            [0xff, 1, 7],
            [0xff, 2, 9],
            [0xff, 3, 6],
            [0xff, 4, 5],
            [0xff, 2, 8]
        ]
    );
}

// SD-T31. The real descriptor can be broader than the selected dispatch
// helper. Protocol failures belong to the provider, which chooses the reply.
#[test]
fn exact_build_and_wire_method_are_checked_on_both_sides() {
    let mut domain = Domain::new();
    for (version, method, payload, client_error, protocol_error) in [
        (
            "1.0.0+other",
            "read-key",
            vec![0xff, 1, 2],
            Some(ClientError::MissingCapability),
            DispatchError::WrongCapability,
        ),
        (
            "1.0.0+binary",
            "read",
            vec![0xff, 1, 2],
            Some(ClientError::MissingMethod("read-key")),
            DispatchError::UnknownMethod,
        ),
        (
            "1.0.0+binary",
            "read-key",
            vec![0xff],
            None,
            DispatchError::Codec,
        ),
    ] {
        let mut export = StoreApi::export();
        export.version = version.into();
        export.methods = vec![method.into()];
        let provider = Native {
            protocol_error: Some(protocol_error),
            ..Default::default()
        };
        let instance = domain.provide(provider, export);
        assert_eq!(StoreApi::client(&instance).err(), client_error);
        let id = CapabilityId::new(&ContractLimits::default(), "store", version).unwrap();
        let raw = domain.run(instance.call(&id, method, payload));
        assert!(matches!(
            raw,
            Err(CallError::Returned(ReturnedError::NativeApplication(bytes))) if &*bytes == b"bad request"
        ));
    }
}

// SD-T23/32. A second poll inside Native must stop observing the submitted
// request. Its provider retains ownership until the actual completion.
#[test]
fn reentry_distinguishes_new_and_in_flight_calls_without_retry() {
    let mut domain = Domain::new();
    let (release, gate) = oneshot::channel();
    let provider = Native {
        gate: Some(gate),
        ..Default::default()
    };
    let requests = provider.requests.clone();
    let client = domain.client(provider);
    let mut pending = Box::pin(async move { client.read(1, 9).await });
    assert!(pending.as_mut().now_or_never().is_none());
    let fresh = domain.client(Native::default());
    assert_eq!(*requests.lock().unwrap(), [[0xff, 1, 9]]);
    let probe = domain.client(Native {
        callback: Some(Box::new(move || {
            assert!(matches!(
                fresh.read(1, 1).now_or_never(),
                Some(Err(TypedCallError::Call(CallError::NotStarted(
                    Rejection::ReentrantHostAccess
                ))))
            ));
            assert!(matches!(
                pending.now_or_never(),
                Some(Err(TypedCallError::Call(CallError::OutcomeUnknown(
                    AccessFailure::ReentrantHostAccess
                ))))
            ));
        })),
        ..Default::default()
    });
    assert_eq!(domain.run(probe.read(1, 2)).unwrap(), 0x0102);
    release.send(()).unwrap();
    domain.finish();
    assert_eq!(*requests.lock().unwrap(), [[0xff, 1, 9]]);
}

// SD-T23. A dropped Driver cannot supply evidence that a call never ran.
#[test]
fn driver_loss_after_business_entry_remains_unknown() {
    let mut domain = Domain::new();
    let (_release, gate) = oneshot::channel();
    let provider = Native {
        gate: Some(gate),
        ..Default::default()
    };
    let requests = provider.requests.clone();
    let client = domain.client(provider);
    let mut call = Box::pin(client.read(1, 3));
    assert!(call.as_mut().now_or_never().is_none());
    let _other = domain.client(Native::default());
    assert_eq!(*requests.lock().unwrap(), [[0xff, 1, 3]]);
    drop(domain.driver);
    assert!(matches!(
        call.now_or_never(),
        Some(Err(TypedCallError::Call(CallError::OutcomeUnknown(
            AccessFailure::DriverGone
        ))))
    ));
}

// SD-T33, joint 3. Poll shutdown while the client is still in use.
#[test]
fn retained_client_does_not_keep_the_runtime_alive() {
    let mut domain = Domain::new();
    let client = domain.client(Native::default());
    domain.finish();
    assert!(matches!(
        client.read(1, 1).now_or_never(),
        Some(Err(TypedCallError::Call(CallError::NotStarted(_))))
    ));
}

// SD-T04. Typed work must occupy the same slot as a raw call, even after
// the typed observer goes away. Reject queued roots to expose early release.
#[test]
fn cancelled_observer_does_not_release_an_active_provider() {
    let mut limits = Limits::default();
    limits.calls.max_pending_roots_per_instance = 0;
    let mut domain = Domain::with_limits(limits);
    let (release, gate) = oneshot::channel();
    let provider = Native {
        gate: Some(gate),
        ..Default::default()
    };
    let requests = provider.requests.clone();
    let instance = domain.provide(provider, StoreApi::export());
    let client = StoreApi::client(&instance).unwrap();
    let mut active = Box::pin(client.read(1, 2));
    assert!(active.as_mut().now_or_never().is_none());
    let raw = domain.run(instance.call(&capability(), "read-key", vec![0xff, 1, 3]));
    assert!(matches!(
        raw,
        Err(CallError::NotStarted(Rejection::QueueFull(_)))
    ));
    drop(active);
    assert!(matches!(
        domain.run(client.read(1, 4)),
        Err(TypedCallError::Call(CallError::NotStarted(
            Rejection::QueueFull(_)
        )))
    ));
    release.send(()).unwrap();
    domain.finish();
    assert_eq!(*requests.lock().unwrap(), [[0xff, 1, 2]]);
}

// SD-T04/31. Generated constructors and clients must not reserve business
// methods or an extra sibling name in the interface crate.
pub type HostClient = u16;

mod names {
    use super::{HostClient, capability};
    pub type Client = u8;
    pub struct CommandsHostClient;

    #[capability(name="commands", version="1.0.0", codec=super::Binary)]
    #[allow(clippy::new_ret_no_self, clippy::wrong_self_convention)]
    pub trait Commands {
        fn new(&mut self, page: u8, key: Client) -> Result<HostClient, u8>;
        #[wire("try-from")]
        fn try_from(&mut self, page: u8, key: self::Client) -> Result<super::HostClient, u8>;
    }
}

use names::{Commands, CommandsApi, CommandsHostClient};

impl Commands for CommandsHostClient {
    fn new(&mut self, page: u8, key: u8) -> Result<u16, u8> {
        Ok(u16::from_be_bytes([page, key]))
    }
    fn try_from(&mut self, page: u8, key: u8) -> Result<u16, u8> {
        Ok(u16::from_be_bytes([key, page]))
    }
}

impl HostProvider for CommandsHostClient {
    fn call<'a>(
        &'a mut self, request: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
        Box::pin(async move { CommandsApi::dispatch_native(self, &request).unwrap() })
    }
}

#[test]
fn client_construction_preserves_business_names() {
    let mut domain = Domain::new();
    let instance = domain.provide(CommandsHostClient, CommandsApi::export());
    let client = CommandsApi::client(&instance).unwrap();
    assert_eq!(domain.run(client.new(1, 2)).unwrap(), 0x0102);
    assert_eq!(domain.run(client.try_from(1, 2)).unwrap(), 0x0201);
}
