//! Only the Engine module can manufacture conflicting static facts for one digest.
use super::{ComponentInfo, Engine};
use crate::{
    assembly::{AssemblyError, AssemblyRequest, Candidate, PlanningLimits, resolve},
    astra_sdk_build::{build_guests, guest},
    runtime::BatchKey,
};
use ostler_build::{BuildOptions, componentize};
use std::sync::Arc;

fn request(infos: Vec<ComponentInfo>) -> AssemblyRequest {
    AssemblyRequest {
        candidates: infos
            .into_iter()
            .enumerate()
            .map(|(i, info)| Candidate {
                key: BatchKey::new(&format!("member{i}")).unwrap(),
                info,
                label: None,
                directives: vec![],
            })
            .collect(),
        existing: vec![],
        roots: vec![BatchKey::new("member0").unwrap()],
    }
}

// AS-T10, AS-T37. Change exactly one field at a time, leaving the digest intact.
#[test]
fn same_digest_requires_equal_size_and_descriptor_at_both_boundaries() {
    build_guests();
    let engine = Engine::new().unwrap();
    let bytes = componentize(&guest("provider"), &BuildOptions::default()).unwrap();
    let actual = engine.compile(&bytes).unwrap();
    let original = actual.info().clone();
    let mapping = [(*original.digest(), actual)];
    let limits = PlanningLimits::default();
    let mut size = original.clone();
    size.source_size += 1;
    let mut descriptor = original.clone();
    descriptor.descriptor = Arc::new(
        ostler_contract::decode(
            br#"{"schema":1,"exports":[],"imports":[]}"#,
            &limits.contract,
        )
        .unwrap(),
    );
    assert_ne!(original.descriptor(), descriptor.descriptor());
    for inconsistent in [size, descriptor] {
        assert!(matches!(
            resolve(
                request(vec![original.clone(), inconsistent.clone()]),
                &limits
            ),
            Err(AssemblyError::InvalidInput { .. })
        ));
        let plan = resolve(request(vec![inconsistent]), &limits).unwrap();
        assert!(matches!(
            plan.materialize(&mapping, None, &limits),
            Err(AssemblyError::ContentMismatch { key }) if key.as_str() == "member0"
        ));
    }
    let valid = resolve(request(vec![original]), &limits).unwrap();
    assert_eq!(valid.materialize(&mapping, None, &limits).unwrap().len(), 1);
}
