//! Prepare a batch for review from explicitly approved component paths.
//! The first file is the root. No Guest runs during discovery or compilation.
use ostler::{
    Engine,
    assembly::{AssemblyRequest, Candidate, PlanningLimits, resolve},
    runtime::BatchKey,
};
use ostler_build::files::SourceReader;
use std::{collections::BTreeMap, env, error::Error};

fn main() -> Result<(), Box<dyn Error>> {
    let engine = Engine::new()?;
    let limits = PlanningLimits::default();
    let mut reader = SourceReader::default();
    let mut paths = BTreeMap::new();
    let mut candidates = Vec::new();
    for (index, path) in env::args_os().skip(1).enumerate() {
        // Never resolve a truncated set of prospective providers.
        if index >= limits.max_candidates {
            return Err("too many candidate paths".into());
        }
        let key = BatchKey::new(&format!("source-{index}"))?;
        let info = reader.with_component(&path, |bytes| engine.inspect(bytes))??;
        paths.insert(key.clone(), path);
        candidates.push(Candidate {
            key,
            info,
            label: None,
            directives: Vec::new(),
        });
    }
    let root = candidates
        .first()
        .ok_or("expected at least one component path")?
        .key
        .clone();
    let plan = resolve(
        AssemblyRequest {
            candidates,
            roots: vec![root],
            existing: Vec::new(),
        },
        &limits,
    )?;

    // Recheck every selected path, even if a previous path supplied the same
    // content. Only share compiled code after verifying the actual bytes.
    let mut objects = BTreeMap::new();
    for member in plan.members() {
        let expected = member.expected();
        let path = &paths[member.key()];
        reader.with_component(path, |bytes| -> Result<(), Box<dyn Error>> {
            if &engine.inspect(bytes)? != expected {
                return Err("component changed since discovery".into());
            }
            if let std::collections::btree_map::Entry::Vacant(slot) =
                objects.entry(*expected.digest())
            {
                let component = engine.compile(bytes)?;
                if component.info() != expected {
                    return Err("compiled component differs from the plan".into());
                }
                slot.insert(component);
            }
            Ok(())
        })??;
    }
    let materials: Vec<_> = objects.into_iter().collect();
    let batch = plan.materialize(&materials, None, &limits)?;
    for (key, spec) in batch.members() {
        println!(
            "{} {:?} {:02x?}",
            key.as_str(),
            paths[key],
            spec.component().info().digest()
        );
        for (alias, target) in spec.bindings() {
            println!("  {alias} -> {target:?}");
        }
    }
    // An application must approve these contents and edges before start_batch.
    Ok(())
}
