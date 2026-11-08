//! Author-side API for plugins compiled independently from their host.
//!
//! Business contracts belong to shared Rust interface crates. `interface` generates
//! clients; `plugin` generates dispatch, dependency injection and artifact metadata.
//! The fixed Component Model transport remains independent of business interfaces.

#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../wit",
        world: "plugin",
        pub_export_macro: true,
    });
}

pub use bindings::kernel::plugin::host::CallError;
pub use kernel_sdk_macros::{interface, plugin};

#[doc(hidden)]
pub mod __private;

/// A plugin instance. Expected business failures return `CallError::Application`.
///
/// `stop` is explicit: dropping a waiting host operation does not call it.
/// A trap is not an ordinary error and the host will not call this instance again.
pub trait Plugin: Default {
    fn init(&mut self) -> Result<(), CallError> {
        Ok(())
    }

    fn call(
        &mut self, capability: &str, method: &str, payload: &[u8],
    ) -> Result<Vec<u8>, CallError>;

    fn stop(&mut self) -> Result<(), CallError> {
        Ok(())
    }
}

/// A dependency proxy owned by this guest's Store.
pub struct Client(bindings::kernel::plugin::host::Capability);

impl Client {
    pub fn resolve(alias: &str) -> Result<Option<Self>, CallError> {
        bindings::kernel::plugin::host::resolve(alias).map(|value| value.map(Self))
    }

    pub fn call(&self, method: &str, payload: &[u8]) -> Result<Vec<u8>, CallError> {
        self.0.call(method, payload)
    }
}

/// Export a `Plugin` implementation through the fixed WIT world.
///
/// The generated bridge serializes access to the instance. The broker rejects
/// same-chain reentry before entering Wasm, rather than relying on RefCell panics.
#[macro_export]
macro_rules! register_plugin {
    ($plugin:ty) => {
        struct KernelGuest;

        ::std::thread_local! {
            static KERNEL_PLUGIN: ::std::cell::RefCell<Option<$plugin>> =
                const { ::std::cell::RefCell::new(None) };
        }

        impl $crate::bindings::exports::kernel::plugin::guest::Guest for KernelGuest {
            fn init() -> Result<(), $crate::CallError> {
                KERNEL_PLUGIN.with(|slot| {
                    let mut slot = slot.borrow_mut();
                    if slot.is_some() {
                        return Err($crate::CallError::Fault("already initialized".into()));
                    }
                    *slot = Some(<$plugin>::default());
                    <$plugin as $crate::Plugin>::init(slot.as_mut().unwrap())
                })
            }

            fn call(
                capability: String,
                method: String,
                payload: Vec<u8>,
            ) -> Result<Vec<u8>, $crate::CallError> {
                KERNEL_PLUGIN.with(|slot| {
                    let mut slot = slot.borrow_mut();
                    let plugin = slot.as_mut().ok_or($crate::CallError::Revoked)?;
                    <$plugin as $crate::Plugin>::call(plugin, &capability, &method, &payload)
                })
            }

            fn stop() -> Result<(), $crate::CallError> {
                KERNEL_PLUGIN.with(|slot| {
                    let mut slot = slot.borrow_mut();
                    let Some(plugin) = slot.as_mut() else {
                        return Ok(());
                    };
                    let result = <$plugin as $crate::Plugin>::stop(plugin);
                    *slot = None;
                    result
                })
            }
        }

        $crate::bindings::export!(KernelGuest with_types_in $crate::bindings);
    };
}
