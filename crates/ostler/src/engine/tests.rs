//! White-box Wasmtime reuse test. No Runtime or host bridge participates.

#[path = "../../tests/astra_sdk/build.rs"]
mod build;

use super::abi::exports::kernel::plugin::guest::CapabilityId;
use super::{CompileError, Component, Engine, EngineConfig, HostState, Plugin};
use ostler_build::{BuildOptions, componentize};
use wasmtime::Store;

async fn instantiate(component: &Component) -> (Plugin, Store<HostState>) {
    let pre = &component.0.bindings;
    let mut store = Store::new(pre.engine(), HostState::default());
    store.set_fuel(10_000_000).unwrap();
    store.fuel_async_yield_interval(Some(10_000)).unwrap();
    let instance = pre.instantiate_async(&mut store).await.unwrap();
    instance
        .kernel_plugin_guest()
        .call_init(&mut store)
        .await
        .unwrap()
        .unwrap();
    (instance, store)
}

async fn read(
    instance: &Plugin, store: &mut Store<HostState>, capability: &CapabilityId,
) -> Vec<u8> {
    instance
        .kernel_plugin_guest()
        .call_call(store, capability, "read-key", br#"["current"]"#)
        .await
        .unwrap()
        .unwrap()
}

// CA-T01/03/04, EA-T20/26, KA-T07 (technical dispatch), SD-T24
#[test]
fn one_real_prelink_has_independent_stores_and_fuel() {
    build::build_guests();
    let bytes = componentize(&build::guest("provider"), &BuildOptions::default()).unwrap();
    let mut config = EngineConfig::default();
    config.compilation.max_compiled_components = 1;
    let engine = Engine::with_config(config).unwrap();
    let component = engine.compile(&bytes).unwrap();
    let history = component.info().clone();
    futures::executor::block_on(async {
        let (first, mut left) = instantiate(&component).await;
        let one = CapabilityId {
            name: "store".into(),
            version: "1.0.0+one".into(),
        };
        let two = CapabilityId {
            name: "store".into(),
            version: "1.0.0+two".into(),
        };
        {
            let (second, mut right) = instantiate(&component).await;
            let right_fuel = right.get_fuel().unwrap();
            let left_fuel = left.get_fuel().unwrap();
            let written = first
                .kernel_plugin_guest()
                .call_call(&mut left, &one, "write", b"[41]")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(written, b"41");
            assert!(left.get_fuel().unwrap() < left_fuel);
            assert_eq!(right.get_fuel().unwrap(), right_fuel);
            assert_eq!(read(&second, &mut right, &one).await, b"0");
            assert_eq!(read(&first, &mut left, &two).await, b"200");
            second
                .kernel_plugin_guest()
                .call_stop(&mut right)
                .await
                .unwrap()
                .unwrap();
        }
        assert!(matches!(
            engine.compile(&bytes),
            Err(CompileError::ObjectLimit)
        ));
        assert_eq!(read(&first, &mut left, &one).await, b"41");
        first
            .kernel_plugin_guest()
            .call_stop(&mut left)
            .await
            .unwrap()
            .unwrap();
    });
    drop(component);
    let next = engine.compile(&bytes).unwrap();
    assert_eq!(next.info(), &history);
}

// CA-T27, SD-T28/29 (Guest and technical boundary only). Calling exports
// after Stop probes the generated state guard, outside normal Driver usage.
#[test]
fn guest_error_is_recoverable_trap_is_real_and_stop_is_terminal() {
    use super::abi::kernel::plugin::host::CallError;
    build::build_guests();
    let bytes = componentize(&build::guest("provider"), &BuildOptions::default()).unwrap();
    let component = Engine::new().unwrap().compile(&bytes).unwrap();
    let id = CapabilityId {
        name: "store".into(),
        version: "1.0.0+one".into(),
    };
    futures::executor::block_on(async {
        {
            let (instance, mut store) = instantiate(&component).await;
            let guest = instance.kernel_plugin_guest();
            let error = guest
                .call_call(&mut store, &id, "read-key", br#"["error"]"#)
                .await
                .unwrap()
                .unwrap_err();
            assert!(matches!(error, CallError::Application(bytes) if bytes == br#""application""#));
            assert_eq!(read(&instance, &mut store, &id).await, b"0");
            let trap = guest
                .call_call(&mut store, &id, "read-key", br#"["trap"]"#)
                .await
                .unwrap_err();
            assert_eq!(
                trap.downcast_ref::<wasmtime::Trap>(),
                Some(&wasmtime::Trap::UnreachableCodeReached)
            );
        }
        for fail_stop in [false, true] {
            let (instance, mut store) = instantiate(&component).await;
            let guest = instance.kernel_plugin_guest();
            if fail_stop {
                guest
                    .call_call(&mut store, &id, "write", b"[99]")
                    .await
                    .unwrap()
                    .unwrap();
            }
            let stopped = guest.call_stop(&mut store).await.unwrap();
            if fail_stop {
                assert!(
                    matches!(stopped, Err(CallError::Application(bytes)) if bytes == b"stop failed")
                );
            } else {
                stopped.unwrap();
            }
            assert!(
                guest
                    .call_call(&mut store, &id, "read-key", br#"["current"]"#)
                    .await
                    .unwrap()
                    .is_err()
            );
            assert!(
                guest.call_init(&mut store).await.unwrap().is_err(),
                "Stop allowed reinitialization"
            );
            assert!(matches!(
                guest.call_stop(&mut store).await.unwrap(),
                Err(CallError::ProviderFault)
            ));
        }
    });
}
