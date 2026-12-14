//! SD-T46–49 and AS-T50 with components built from the cross-crate SDK fixture.
#![cfg(feature = "assembly")]

#[path = "astra_sdk/build.rs"]
mod build;

use futures::{executor::block_on, future::BoxFuture};
use ostler::{
    CapabilityId, Component, ContractLimits, Engine,
    assembly::{AssemblyError, AssemblyPlan, AssemblyRequest, Candidate, PlanningLimits, resolve},
    runtime::{BatchKey, BindingTarget, Clock, RuntimeConfig},
};
use ostler_build::{
    BuildOptions, componentize,
    files::{ReadError, ReadLimits, SourceReader, publish_component},
};
use std::{
    fs,
    future::pending,
    path::Path,
    sync::{Arc, Once},
    time::Instant,
};
use wasm_encoder::{ComponentSection, CustomSection, Encode};

fn publish_guest(dir: &Path, name: &str, destination: &str) -> u64 {
    static GUESTS: Once = Once::new();
    GUESTS.call_once(build::build_guests);
    let mut bytes = componentize(&build::guest(name), &BuildOptions::default()).unwrap();
    if name == "provider" {
        let section = CustomSection {
            name: "verified-content-test".into(),
            data: b"a".as_slice().into(),
        };
        bytes.push(section.id());
        section.encode(&mut bytes);
    }
    publish_component(dir.join(destination), &bytes).unwrap();
    bytes.len() as u64
}

fn key(name: &str) -> BatchKey {
    BatchKey::new(name).unwrap()
}

fn discover(
    reader: &mut SourceReader, engine: &Engine, dir: &Path, entries: &[&str],
) -> Result<Vec<Candidate>, ReadError> {
    entries
        .iter()
        .map(|name| {
            let path = dir.join(name);
            let info = reader.with_component(path, |bytes| engine.inspect(bytes).unwrap())?;
            Ok(Candidate {
                key: key(name),
                label: None,
                info,
                directives: vec![],
            })
        })
        .collect()
}

fn plan(candidates: Vec<Candidate>) -> Result<AssemblyPlan, AssemblyError> {
    resolve(
        AssemblyRequest {
            candidates,
            roots: vec![key("consumer")],
            existing: vec![],
        },
        &PlanningLimits::default(),
    )
}

#[test]
fn incomplete_discovery_does_not_turn_two_providers_into_one() {
    let dir = tempfile::tempdir().unwrap();
    let consumer_bytes = publish_guest(dir.path(), "consumer", "consumer");
    let provider_bytes = publish_guest(dir.path(), "provider", "first");
    assert_eq!(
        publish_guest(dir.path(), "provider", "second"),
        provider_bytes
    );
    let entries = ["consumer", "first", "second"];
    let engine = Engine::new().unwrap();
    let limit = consumer_bytes + provider_bytes + 3;
    let mut reader = SourceReader::new(ReadLimits {
        max_total_read_bytes: limit,
        ..ReadLimits::default()
    })
    .unwrap();
    assert!(matches!(
        discover(&mut reader, &engine, dir.path(), &entries),
        Err(ReadError::BudgetExhausted { limit: total, read }) if total == limit && read == limit
    ));
    assert_eq!(reader.bytes_read(), limit);

    let mut reader = SourceReader::default();
    let complete = discover(&mut reader, &engine, dir.path(), &entries).unwrap();
    assert_eq!(reader.bytes_read(), consumer_bytes + 2 * provider_bytes);
    assert!(matches!(
        plan(complete),
        Err(AssemblyError::AmbiguousProviders { count: 2, .. })
    ));
}

fn prepare_selected(
    reader: &mut SourceReader, engine: &Engine, dir: &Path, plan: &AssemblyPlan,
    after_check: impl Fn(&BatchKey),
) -> Option<Vec<([u8; 32], Component)>> {
    let mut compiled = Vec::new();
    for member in plan.members() {
        let path = dir.join(member.key().as_str());
        let component = reader
            .with_component(path, |bytes| {
                let reread = engine.inspect(bytes).unwrap();
                if &reread != member.expected() {
                    return None;
                }
                after_check(member.key());
                let component = engine.compile(bytes).unwrap();
                assert_eq!(component.info(), &reread);
                Some(component)
            })
            .unwrap()?;
        compiled.push((*component.info().digest(), component));
    }
    Some(compiled)
}

struct FrozenClock(Instant);

impl Clock for FrozenClock {
    fn now(&self) -> Instant {
        self.0
    }

    fn sleep_until(&self, _: Instant) -> BoxFuture<'static, ()> {
        Box::pin(pending())
    }
}

#[test]
fn reread_authentic_content_is_the_same_slice_that_is_compiled_and_activated() {
    let dir = tempfile::tempdir().unwrap();
    let provider_bytes = publish_guest(dir.path(), "provider", "a-provider");
    let consumer_bytes = publish_guest(dir.path(), "consumer", "consumer");
    let entries = ["a-provider", "consumer"];
    let engine = Engine::new().unwrap();
    let mut reader = SourceReader::default();
    let candidates = discover(&mut reader, &engine, dir.path(), &entries).unwrap();
    assert_eq!(reader.bytes_read(), provider_bytes + consumer_bytes);
    let plan = plan(candidates).unwrap();
    assert_eq!(plan.members().len(), 2);
    let provider = plan.members().first().unwrap();
    assert_eq!(provider.key(), &key("a-provider"));

    let path = dir.path().join("a-provider");
    let mut changed = fs::read(&path).unwrap();
    assert_eq!(changed.pop(), Some(b'a'));
    changed.push(b'b');
    let changed_info = engine.inspect(&changed).unwrap();
    assert_eq!(
        changed_info.source_size(),
        provider.expected().source_size()
    );
    assert_eq!(changed_info.descriptor(), provider.expected().descriptor());
    assert_ne!(changed_info.digest(), provider.expected().digest());
    fs::write(&path, &changed).unwrap();
    assert!(
        prepare_selected(&mut reader, &engine, dir.path(), &plan, |_| {
            panic!("changed first component reached the compilation step")
        })
        .is_none()
    );
    assert_eq!(reader.bytes_read(), 2 * provider_bytes + consumer_bytes);

    *changed.last_mut().unwrap() = b'a';
    fs::write(&path, &changed).unwrap();
    *changed.last_mut().unwrap() = b'b';
    let compiled = prepare_selected(&mut reader, &engine, dir.path(), &plan, |member| {
        if member == provider.key() {
            // Change the path after the successful check, before compilation.
            fs::write(&path, &changed).unwrap();
        }
    })
    .unwrap();
    assert_eq!(reader.bytes_read(), 3 * provider_bytes + 2 * consumer_bytes);
    assert_eq!(fs::read(&path).unwrap(), changed);
    assert_eq!(compiled[0].1.info(), provider.expected());

    let batch = plan
        .materialize(&compiled, None, &PlanningLimits::default())
        .unwrap();
    assert_eq!(batch.len(), 2);
    let consumer = plan.members().last().unwrap();
    assert_eq!(consumer.key(), &key("consumer"));
    let expected = BindingTarget::New(key("a-provider"));
    assert_eq!(
        consumer
            .bindings()
            .iter()
            .map(|(alias, target)| (alias.as_ref(), target))
            .collect::<Vec<_>>(),
        [("ro", &expected), ("rw", &expected)]
    );
    let clock = Arc::new(FrozenClock(Instant::now()));
    let run = block_on(engine.run(RuntimeConfig::new(clock), |runtime| async move {
        let group = runtime.start_batch(batch).await.unwrap();
        let consumer = group.instance(&key("consumer")).unwrap();
        let probe =
            CapabilityId::new(&ContractLimits::default(), "probe", "1.0.0-rc.1+guest").unwrap();
        let result = consumer
            .call(&probe, "exercise", b"[42]".to_vec())
            .await
            .unwrap();
        assert_eq!(result, b"42");
        assert_eq!(group.stop().await.unwrap().terminated.len(), 2);
        Ok::<_, std::convert::Infallible>(())
    }))
    .unwrap();
    assert!(run.shutdown.is_clean());
}
