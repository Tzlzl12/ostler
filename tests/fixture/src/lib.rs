use kernel_sdk::{CallError, Client, Plugin};

#[derive(Default)]
struct Fixture {
    held: Vec<Client>,
    log: Vec<u8>,
    counter: u32,
}

impl Plugin for Fixture {
    fn init(&mut self) -> Result<(), CallError> {
        #[cfg(feature = "init-trap")]
        panic!("fixture init trap");
        #[cfg(feature = "init-fail")]
        {
            return Err(CallError::Application(b"init failed".into()));
        }
        #[cfg(all(feature = "init-record", not(feature = "init-fail")))]
        {
            Client::resolve("dep")?
                .ok_or_else(|| CallError::NotBound("dep".into()))?
                .call("record", b"init")?;
        }
        #[cfg(all(feature = "init-hold", not(feature = "init-fail")))]
        {
            self.held
                .push(Client::resolve("dep")?.ok_or_else(|| CallError::NotBound("dep".into()))?);
        }
        #[cfg(not(feature = "init-fail"))]
        Ok(())
    }

    fn call(
        &mut self, capability: &str, method: &str, payload: &[u8],
    ) -> Result<Vec<u8>, CallError> {
        if method == "panic" {
            panic!("fixture entered");
        }
        if method == "trap-after" {
            Client::resolve("dep")?
                .ok_or_else(|| CallError::NotBound("dep".into()))?
                .call("record", b"before-trap")?;
            panic!("fixture trap after call");
        }
        if method == "burn" || method == "burn-then-call" {
            let value = burn(payload);
            if method == "burn-then-call" {
                return Client::resolve("dep")?
                    .ok_or_else(|| CallError::NotBound("dep".into()))?
                    .call("record", b"continued");
            }
            return Ok(value.to_le_bytes().to_vec());
        }
        if method == "resolve-alias" || method == "x" {
            let alias = std::str::from_utf8(payload).unwrap_or("");
            return match Client::resolve(alias) {
                Ok(None) => Ok(b"none".to_vec()),
                Ok(Some(client)) => client.call("record", b"via-resolve"),
                Err(CallError::NotBound(name)) => Ok(format!("not-bound:{name}").into_bytes()),
                Err(CallError::PayloadTooLarge) => Ok(b"payload-too-large".to_vec()),
                Err(other) => Err(other),
            };
        }
        if method == "hold" {
            let count = usize::from(payload.first().copied().unwrap_or(1));
            for _ in 0..count {
                let client =
                    Client::resolve("dep")?.ok_or_else(|| CallError::NotBound("dep".into()))?;
                self.held.push(client);
            }
            return Ok((self.held.len() as u32).to_le_bytes().to_vec());
        }
        if method == "use-held" {
            return self
                .held
                .first()
                .ok_or_else(|| CallError::NotBound("held".into()))?
                .call("record", payload);
        }
        if method == "call-two" {
            let first = Client::resolve("dep")?
                .ok_or_else(|| CallError::NotBound("dep".into()))?
                .call("record", payload)?;
            let second = Client::resolve("other")?
                .ok_or_else(|| CallError::NotBound("other".into()))?
                .call("record", payload)?;
            return Ok([first.as_slice(), b"|", second.as_slice()].concat());
        }
        if method == "call-other" || method == "run" {
            let alias = if method == "call-other" {
                "other"
            } else {
                "dep"
            };
            return Client::resolve(alias)?
                .ok_or_else(|| CallError::NotBound(alias.into()))?
                .call("record", payload);
        }
        if method == "drop-held" {
            self.held.clear();
            return Ok(0u32.to_le_bytes().to_vec());
        }
        if method == "log" {
            return Ok(self.log.clone());
        }
        if method == "count" {
            return Ok(self.counter.to_le_bytes().to_vec());
        }
        #[cfg(feature = "stamp")]
        if method == "record" {
            self.counter += 1;
            self.log.extend_from_slice(b"stamp:");
            self.log.extend_from_slice(payload);
            self.log.push(b'\n');
            return Client::resolve("dep")?
                .ok_or_else(|| CallError::NotBound("dep".into()))?
                .call("record", payload);
        }
        #[cfg(feature = "forward")]
        if method == "record" {
            return Client::resolve("dep")?
                .ok_or_else(|| CallError::NotBound("dep".into()))?
                .call("record", payload);
        }
        if method == "record" || method == "local-record" {
            self.counter += 1;
            self.log.extend_from_slice(payload);
            self.log.push(b'\n');
            return Ok(format!(
                "provider:{0}:{1}",
                self.counter,
                String::from_utf8_lossy(payload)
            )
            .into_bytes());
        }
        if method == "large" {
            return Ok(vec![7; 100_000]);
        }
        if method == "large-error" {
            return Err(CallError::Application(vec![1; 100_000]));
        }
        if method == "remote-size" {
            return Err(CallError::PayloadTooLarge);
        }
        if method == "application-error" {
            return Err(CallError::Application(payload.to_vec()));
        }
        if method == "echo" {
            return Ok(payload.to_vec());
        }
        if method == "memory-size" {
            return Ok((wasm_memory_pages()? as u32).to_le_bytes().to_vec());
        }
        if method == "memory-grow" {
            let pages = u32::from_le_bytes(
                payload
                    .try_into()
                    .map_err(|_| CallError::Application(b"memory-grow pages".into()))?,
            );
            let previous = wasm_memory_grow(pages as usize)?;
            return Ok((previous as u32).to_le_bytes().to_vec());
        }
        let _ = capability;
        Err(CallError::NotBound(method.to_owned()))
    }

    fn stop(&mut self) -> Result<(), CallError> {
        #[cfg(feature = "cleanup-a")]
        {
            Client::resolve("dep")?
                .ok_or_else(|| CallError::NotBound("dep".into()))?
                .call("record", b"A")?;
        }
        #[cfg(feature = "cleanup-b")]
        {
            Client::resolve("dep")?
                .ok_or_else(|| CallError::NotBound("dep".into()))?
                .call("record", b"B")?;
        }
        #[cfg(feature = "stop-error")]
        {
            return Err(CallError::Application(b"stop failed".into()));
        }
        #[cfg(not(feature = "stop-error"))]
        Ok(())
    }
}

fn wasm_memory_pages() -> Result<usize, CallError> {
    #[cfg(target_arch = "wasm32")]
    {
        Ok(core::arch::wasm32::memory_size::<0>())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Err(CallError::Application(b"wasm32 memory".into()))
    }
}

fn wasm_memory_grow(pages: usize) -> Result<usize, CallError> {
    #[cfg(target_arch = "wasm32")]
    {
        let previous = core::arch::wasm32::memory_grow::<0>(pages);
        if previous == usize::MAX {
            Err(CallError::Application(b"memory.grow failed".into()))
        } else {
            Ok(previous)
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = pages;
        Err(CallError::Application(b"wasm32 memory".into()))
    }
}

fn burn(payload: &[u8]) -> u64 {
    let iterations = if payload.len() >= 8 {
        u64::from_le_bytes(payload[..8].try_into().unwrap())
    } else {
        200_000
    };
    let mut value = 0u64;
    for i in 0..iterations {
        value = value.wrapping_add(std::hint::black_box(i));
    }
    value
}

kernel_sdk::register_plugin!(Fixture);
