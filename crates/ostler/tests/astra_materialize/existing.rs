use super::*;
use futures::{FutureExt, channel::oneshot};

fn only(pump: &mut Pump, rt: &Runtime) -> InstanceSnapshot {
    let snap = pump.run(rt.snapshot()).unwrap();
    assert_eq!(snap.instances.len(), 1);
    snap.instances[0].clone()
}

fn assert_edges(plan: &AssemblyPlan, id: InstanceId) {
    assert_eq!(plan.runtime(), Some(id.runtime_id()));
    assert_eq!(plan.members().len(), 1);
    assert_eq!(
        plan.members()[0].bindings(),
        &[
            ("ro".into(), BindingTarget::Existing(id)),
            ("rw".into(), BindingTarget::Existing(id)),
        ]
    );
}

// AS-T06/07/34/42/43/44. An unused existing candidate constrains the static
// target check. With no existing edge, the final batch is portable by engine.
#[test]
fn unused_existing_constrains_both_planners_but_adds_no_runtime_authority() {
    let (first, mut a) = domain(&ENGINE);
    let (other, mut b) = domain(&ENGINE);
    a.run(first.start(&STORE)).unwrap();
    b.run(other.start(&STORE)).unwrap();
    let snap = only(&mut a, &first);
    let across = only(&mut b, &other);
    for existing in [vec![snap.clone(), snap.clone()], vec![snap.clone(), across]] {
        assert!(matches!(
            plan(STORE.info(), existing),
            Err(AssemblyError::InvalidInput { .. })
        ));
    }
    for status in [
        InstanceStatus::Starting,
        InstanceStatus::Ready,
        InstanceStatus::Draining,
        InstanceStatus::Stopping,
    ] {
        let mut invalid = snap.clone();
        invalid.status = status;
        assert!(matches!(
            plan(STORE.info(), vec![invalid]),
            Err(AssemblyError::InvalidInput { .. })
        ));
    }
    let plan = plan(STORE.info(), vec![snap.clone()]).unwrap();
    let limits = PlanningLimits::default();
    let indirect = |target| plan.materialize(&[contents(&STORE)], target, &limits);
    let direct = |target| {
        resolve_compiled(
            CompiledAssemblyRequest {
                candidates: vec![compiled("root", &STORE)],
                roots: vec![key("root")],
                existing: vec![snap.clone()],
            },
            target,
            &limits,
        )
    };
    for target in [None, Some(other.id())] {
        assert!(matches!(indirect(target), Err(AssemblyError::WrongRuntime)));
        assert!(matches!(direct(target), Err(AssemblyError::WrongRuntime)));
    }
    let target = Some(first.id());
    a.finish(first);
    let (foreign, mut c) = domain(&Engine::new().unwrap());
    for batch in [indirect(target).unwrap(), direct(target).unwrap()] {
        let group = b.run(other.start_batch(batch)).unwrap();
        assert_eq!(b.run(group.stop()).unwrap().terminated.len(), 1);
    }
    assert!(matches!(
        c.run(foreign.start_batch(indirect(target).unwrap())),
        Err(StartError::NotStarted(Rejection::WrongEngine))
    ));
    assert!(c.run(foreign.snapshot()).unwrap().instances.is_empty());
    c.finish(foreign);
    b.finish(other);
}

// AS-T29/41. Reject wrong-domain IDs even if their local serial exists.
// A stopped provider's identical replacement never receives the stale edge.
#[test]
fn driver_rechecks_domain_and_liveness_after_materialization() {
    let (first, mut a) = domain(&ENGINE);
    let (other, mut b) = domain(&ENGINE);
    let original = a
        .run(first.instantiate(&STORE).label(label()).start())
        .unwrap();
    b.run(other.instantiate(&STORE).label(label()).start())
        .unwrap();
    let plan = plan(CLIENT.info(), vec![only(&mut a, &first)]).unwrap();
    assert_edges(&plan, original.id());
    let batch = || {
        plan.materialize(
            &[contents(&CLIENT)],
            Some(first.id()),
            &PlanningLimits::default(),
        )
        .unwrap()
    };
    assert!(matches!(
        b.run(other.start_batch(batch())),
        Err(StartError::NotStarted(Rejection::WrongRuntime))
    ));
    let stale = batch();
    a.run(original.stop()).unwrap();
    let replacement = a
        .run(first.instantiate(&STORE).label(label()).start())
        .unwrap();
    assert_ne!(replacement.id(), original.id());
    for input in [stale, batch()] {
        assert!(matches!(
            a.run(first.start_batch(input)),
            Err(StartError::NotStarted(Rejection::Unavailable))
        ));
        assert_eq!(only(&mut a, &first).info.id(), replacement.id());
    }
    a.finish(first);
    b.finish(other);
}

struct Gate(Option<oneshot::Receiver<()>>);
impl HostProvider for Gate {
    fn call<'a>(
        &'a mut self, _: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
        Box::pin(async move {
            self.0.take().unwrap().await.unwrap();
            Ok(b"0".to_vec())
        })
    }
}

// AS-T08/29. Hold a real Native call open while both paths inspect the leaf.
#[test]
fn busy_running_native_is_eligible() {
    let (rt, mut pump) = domain(&ENGINE);
    let (release, gate) = oneshot::channel();
    let native = ProviderSpec::new(STORE.info().descriptor().clone(), Gate(Some(gate)));
    let leaf = pump.run(rt.provide(native)).unwrap();
    let cap = store();
    let mut call = Box::pin(leaf.call(&cap, "read-key", br#"["current"]"#.to_vec()));
    assert!(call.as_mut().now_or_never().is_none());
    let snap = only(&mut pump, &rt);
    assert_eq!(snap.status, InstanceStatus::Running);
    assert!(matches!(
        snap.execution,
        ExecutionSummary::Active {
            kind: ExecutionKind::Call,
            ..
        }
    ));
    let plan = plan(CLIENT.info(), vec![snap.clone()]).unwrap();
    assert_edges(&plan, leaf.id());
    let batch = resolve_compiled(
        CompiledAssemblyRequest {
            candidates: vec![compiled("root", &CLIENT)],
            roots: vec![key("root")],
            existing: vec![snap],
        },
        Some(rt.id()),
        &PlanningLimits::default(),
    )
    .unwrap();
    assert_eq!(
        spec(&batch, "root").bindings().collect::<Vec<_>>(),
        vec![
            ("ro", &BindingTarget::Existing(leaf.id())),
            ("rw", &BindingTarget::Existing(leaf.id())),
        ]
    );
    release.send(()).unwrap();
    assert_eq!(pump.run(call).unwrap(), b"0");
    let group = pump.run(rt.start_batch(batch)).unwrap();
    pump.run(group.stop()).unwrap();
    pump.finish(rt);
}

// AS-T09/29. A real child trap leaves its forwarder running with a dead edge.
#[test]
fn existing_forwarder_is_an_opaque_leaf_even_after_its_dependency_traps() {
    assert!(
        build::cargo("build")
            .current_dir(build::fixture().join("../astra_runtime"))
            .status()
            .unwrap()
            .success()
    );
    let forwarder = ENGINE.compile(&guest("rollback")).unwrap();
    let (rt, mut pump) = domain(&ENGINE);
    let leaf = pump.run(rt.start(&STORE)).unwrap();
    pump.run(leaf.call(&store(), "write", b"[1]".to_vec()))
        .unwrap();
    let parent = pump
        .run(
            rt.instantiate(&forwarder)
                .bind("target", &leaf)
                .unwrap()
                .start(),
        )
        .unwrap();
    assert!(matches!(
        pump.run(parent.call(&store(), "read-key", br#"["trap"]"#.to_vec())),
        Err(CallError::Returned(ReturnedError::GuestReported(
            GuestError::Application(_)
        )))
    ));
    let snap = only(&mut pump, &rt);
    assert_eq!(&*snap.bindings, &[("target".into(), leaf.id())]);
    let plan = plan(CLIENT.info(), vec![snap]).unwrap();
    assert_edges(&plan, parent.id());
    let batch = plan
        .materialize(
            &[contents(&CLIENT)],
            Some(rt.id()),
            &PlanningLimits::default(),
        )
        .unwrap();
    let group = pump.run(rt.start_batch(batch)).unwrap();
    let probe = CapabilityId::new(&ContractLimits::default(), "probe", "1.0.0-rc.1+guest").unwrap();
    let client = group.instance(&key("root")).unwrap();
    let error = pump
        .run(client.call(&probe, "exercise", b"[17]".to_vec()))
        .unwrap_err();
    assert!(matches!(error,
        CallError::Returned(ReturnedError::GuestReported(GuestError::Application(bytes)))
            if bytes == br#""write failed""#
    ));
    pump.run(group.stop()).unwrap();
    assert_eq!(
        &*only(&mut pump, &rt).bindings,
        &[("target".into(), leaf.id())]
    );
    pump.finish(rt);
}
