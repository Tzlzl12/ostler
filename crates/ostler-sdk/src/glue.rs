//! Implementation details shared by macro expansions.
use crate::{Codec, GuestError, Plugin, TypedCallError, call_raw};

pub trait Alias {
    const NAME: &'static str;
}

pub fn invoke<C: Codec<A> + Codec<T> + Codec<E>, A, T, E>(
    alias: &str, method: &str, args: A,
) -> Result<T, TypedCallError<E>> {
    let request = C::encode(&args).map_err(|_| TypedCallError::Encode)?;
    match call_raw(alias, method, &request) {
        Ok(bytes) => C::decode(&bytes).map_err(|_| TypedCallError::Decode(bytes)),
        Err(GuestError::Application(bytes)) => Err(match C::decode(&bytes) {
            Ok(value) => TypedCallError::Application(value),
            Err(_) => TypedCallError::DecodeApplication(bytes),
        }),
        Err(error) => Err(TypedCallError::Transport(error)),
    }
}

/// Protocol failures have no typed application value to encode. The reported
/// ProviderFault remains a wire error, never evidence of a technical trap.
pub fn dispatch<C: Codec<A> + Codec<T> + Codec<E>, A, T, E>(
    payload: &[u8], handle: impl FnOnce(A) -> Result<T, E>,
) -> Result<Vec<u8>, GuestError> {
    let args = C::decode(payload).map_err(|_| GuestError::ProviderFault)?;
    let failure = |_| GuestError::ProviderFault;
    match handle(args) {
        Ok(value) => C::encode(&value).map_err(failure),
        Err(error) => Err(GuestError::Application(C::encode(&error).map_err(failure)?)),
    }
}

pub enum Slot<P> {
    Fresh,
    ConstructionFailed,
    Constructed { state: P, ready: bool },
    Ended,
}

impl<P: Plugin> Slot<P> {
    pub fn init(&mut self) -> Result<(), GuestError> {
        if !matches!(self, Self::Fresh) {
            return Err(GuestError::ProviderFault);
        }
        // A normal hook error leaves the constructed value available to stop.
        *self = Self::ConstructionFailed;
        *self = Self::Constructed {
            state: P::new()?,
            ready: false,
        };
        let Self::Constructed { state, ready } = self else {
            unreachable!()
        };
        state.init()?;
        *ready = true;
        Ok(())
    }

    pub fn running(&mut self) -> Result<&mut P, GuestError> {
        match self {
            Self::Constructed { state, ready: true } => Ok(state),
            _ => Err(GuestError::ProviderFault),
        }
    }

    pub fn stop(&mut self) -> Result<(), GuestError> {
        match std::mem::replace(self, Self::Ended) {
            Self::Constructed { mut state, .. } => state.stop(),
            Self::ConstructionFailed => Ok(()),
            _ => Err(GuestError::ProviderFault),
        }
    }
}

// An interface may be re-exported at several paths. Compare the actual
// identity fragments from the defining crates after name resolution.
pub const fn check_exports(identities: &[&str]) {
    let mut i = 0;
    while i < identities.len() {
        let mut j = 0;
        while j < i {
            let a = identities[i].as_bytes();
            let b = identities[j].as_bytes();
            if a.len() == b.len() {
                let mut offset = 0;
                while offset < a.len() && a[offset] == b[offset] {
                    offset += 1;
                }
                assert!(offset < a.len(), "duplicate exported capability");
            }
            j += 1;
        }
        i += 1;
    }
}

pub const fn join<const N: usize>(parts: &[&str]) -> [u8; N] {
    let mut out = [0; N];
    let mut offset = 0;
    let mut index = 0;
    while index < parts.len() {
        let bytes = parts[index].as_bytes();
        let (_, rest) = out.split_at_mut(offset);
        let (chunk, _) = rest.split_at_mut(bytes.len());
        chunk.copy_from_slice(bytes);
        offset += bytes.len();
        index += 1;
    }
    out
}

pub const fn length(parts: &[&str]) -> usize {
    let mut len = 0;
    let mut i = 0;
    while i < parts.len() {
        len += parts[i].len();
        i += 1;
    }
    len
}

#[macro_export]
#[doc(hidden)]
macro_rules! __ostler_export {
    ($plugin:ty, $dispatch:expr, $parts:expr) => {
        const _: () = {
            const PARTS: &[&str] = $parts;
            // SAFETY: this custom section contains only UTF-8 JSON data and
            // does not change the layout of any executable code or symbol.
            #[cfg_attr(target_arch = "wasm32", unsafe(link_section = "ostler.contract.build"))]
            #[used]
            static CONTRACT: [u8; $crate::glue::length(PARTS)] = $crate::glue::join(PARTS);

            // Even lifecycle-only guests use the complete fixed world.
            #[used]
            static BOUND: fn(&str) -> Result<bool, $crate::GuestError> = $crate::is_bound;
            #[used]
            static CALL: fn(&str, &str, &[u8]) -> Result<Vec<u8>, $crate::GuestError> =
                $crate::call_raw;

            struct Adapter;
            ::std::thread_local! {
                static SLOT: ::std::cell::RefCell<$crate::glue::Slot<$plugin>> =
                    const { ::std::cell::RefCell::new($crate::glue::Slot::Fresh) };
            }
            impl $crate::bindings::exports::kernel::plugin::guest::Guest for Adapter {
                fn init() -> Result<(), $crate::GuestError> {
                    SLOT.with(|slot| {
                        slot.try_borrow_mut()
                            .map_err(|_| $crate::GuestError::ProviderFault)?
                            .init()
                    })
                }
                fn call(
                    capability: $crate::bindings::exports::kernel::plugin::guest::CapabilityId,
                    method: String, payload: Vec<u8>,
                ) -> Result<Vec<u8>, $crate::GuestError> {
                    SLOT.with(|slot| {
                        let mut slot = slot
                            .try_borrow_mut()
                            .map_err(|_| $crate::GuestError::ProviderFault)?;
                        ($dispatch)(
                            slot.running()?,
                            capability.name.as_str(),
                            capability.version.as_str(),
                            method.as_str(),
                            payload.as_slice(),
                        )
                    })
                }
                fn stop() -> Result<(), $crate::GuestError> {
                    SLOT.with(|slot| {
                        slot.try_borrow_mut()
                            .map_err(|_| $crate::GuestError::ProviderFault)?
                            .stop()
                    })
                }
            }
    $crate::bindings::export!(Adapter with_types_in $crate::bindings);
        };
    };
}
