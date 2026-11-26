//! Collect provider ambiguities and replay host-owned choices without starting guests.

use std::path::Path;

use ostler::{
    AssemblyError, AssemblyPlan, CollectionLimits, Kernel, Limits, PluginCollection,
    ProviderAmbiguity, RuntimeConfig,
};

const CONFIG: &str = r#"
roots = ["welcome-a", "welcome-b"]

[[instances]]
name = "welcome-a"
package = { id = "example:greeter", version = "0.1.0" }

[[instances]]
name = "welcome-b"
package = { id = "example:greeter", version = "0.1.0" }

[[instances]]
name = "formatter-a"
package = { id = "example-uppercase", version = "0.1.0" }

[[instances]]
name = "formatter-b"
package = { id = "example-uppercase", version = "0.1.0" }
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let index = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packages/plugins.toml");
    let collections = [PluginCollection::read(index, &CollectionLimits::default())?];
    let config = RuntimeConfig::parse(CONFIG)?;
    let kernel = Kernel::new(Limits::default())?;
    let request = config.assembly_request(&kernel, &collections)?;

    println!("[1] Plan both roots and collect their unresolved dependencies");
    let questions = unresolved(kernel.assemble(request.clone()))?;
    let [first, second] = questions.as_slice() else {
        return Err("expected two independent choices".into());
    };
    show(&questions);

    println!("[2] Apply two user choices and validate the resulting plan");
    // A front end would ask the user. This example supplies two fixed answers.
    let answers = [
        first
            .choose("formatter-a")
            .ok_or("formatter-a is not eligible")?,
        second
            .choose("formatter-b")
            .ok_or("formatter-b is not eligible")?,
    ];
    let plan = kernel.assemble(
        request
            .clone()
            .with_provider_choices(answers.iter().cloned()),
    )?;
    show_bindings(&plan);
    // The host retains the confirmed answers only after a valid plan.
    let remembered = answers;

    println!("[3] Replay the same request using the remembered choices");
    let replay = kernel.assemble(request.with_provider_choices(remembered.iter().cloned()))?;
    println!(
        "    valid plan, {} instances, no new questions",
        replay.starts().len()
    );

    println!("[4] Rename one consumer; only that consumer needs a choice");
    let mut renamed = config.clone();
    renamed.roots[1] = "welcome-c".into();
    renamed.instances[1].name = "welcome-c".into();
    let request = renamed.assembly_request(&kernel, &collections)?;
    let questions =
        unresolved(kernel.assemble(request.with_provider_choices(remembered.iter().cloned())))?;
    if !matches!(questions.as_slice(), [question] if question.instance == "welcome-c") {
        return Err("expected only welcome-c to need a choice".into());
    }
    show(&questions);

    println!("[5] Add a formatter; both consumers now have a different choice set");
    let mut expanded = config.clone();
    let mut third = expanded.instances[3].clone();
    third.name = "formatter-c".into();
    expanded.instances.push(third);
    let request = expanded.assembly_request(&kernel, &collections)?;
    let questions = unresolved(kernel.assemble(request.with_provider_choices(remembered)))?;
    if questions.len() != 2 || questions.iter().any(|item| item.candidates().len() != 3) {
        return Err("expected two questions with three candidates each".into());
    }
    show(&questions);

    println!("[6] Same formatter, different reasons: explicit vs only eligible");
    let mut single = config;
    single.instances.retain(|item| item.name != "formatter-b");
    single.instances[0].bindings.insert("uppercase".into(), "formatter-a".into());
    show_bindings(&kernel.assemble(single.assembly_request(&kernel, &collections)?)?);
    Ok(())
}

fn show_bindings(plan: &AssemblyPlan) {
    for instance in plan.starts() {
        for (alias, binding) in &instance.bindings {
            println!("    {}.{alias} -> {:?} ({:?})", instance.name, binding.target, binding.reason);
        }
    }
}

fn unresolved(
    result: Result<AssemblyPlan, AssemblyError>,
) -> Result<Vec<ProviderAmbiguity>, Box<dyn std::error::Error>> {
    match result {
        Err(AssemblyError::AmbiguousProviders(questions)) => Ok(questions),
        Err(error) => Err(error.into()),
        Ok(_) => Err("expected unresolved dependencies, got an executable plan".into()),
    }
}

fn show(questions: &[ProviderAmbiguity]) {
    for question in questions {
        print!(
            "    {}.{} needs {}@{}:",
            question.instance,
            question.alias,
            question.capability.name,
            question.capability.version,
        );
        for candidate in question.candidates() {
            print!(" {}", candidate.name);
        }
        println!();
    }
}
