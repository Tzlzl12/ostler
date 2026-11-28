use ostler::{
    AssemblyRequest, BehaviorPolicy, EnabledPlugins, InstanceCandidate, Kernel, Limits, Operation,
    StopReport,
};

use super::{HostResult, Tool, discovery::DiscoveredPackage};

pub(crate) struct InvocationOutcome {
    pub response: HostResult<Vec<u8>>,
    pub stopped: StopReport,
}

pub(crate) async fn execute_tool(
    packages: &[DiscoveredPackage], tool: &Tool<'_>, payload: Vec<u8>,
) -> HostResult<InvocationOutcome> {
    let root = format!("pkg-{}", tool.package_index);
    let mut request = AssemblyRequest::new([root.as_str()]);
    let mut policy = BehaviorPolicy::default().allow_dependency_start();
    for (index, candidate) in packages.iter().enumerate() {
        policy = policy.allow_package_directory(candidate.package.directory());
        request = request.allow_start(InstanceCandidate::new(
            format!("pkg-{index}"),
            candidate.package.clone(),
        ));
    }

    let mut kernel = Kernel::with_policy(Limits::default(), policy)?;
    let plan = kernel.assemble(request)?;
    let startup = kernel.prepare_activation(plan)?;
    let version = tool.provided.version.to_string();
    let mut outcome = invoke(
        &mut kernel,
        startup,
        &root,
        tool.capability,
        Some(&version),
        tool.method,
        payload,
    )
    .await?;
    if let Some(description) = tool.description {
        outcome.response = outcome.response.and_then(|response| {
            description.output.validate_output(&response)?;
            Ok(response)
        });
    }
    Ok(outcome)
}

pub(crate) async fn invoke(
    kernel: &mut Kernel, startup: Operation<EnabledPlugins>, instance: &str, capability: &str,
    version: Option<&str>, method: &str, payload: Vec<u8>,
) -> HostResult<InvocationOutcome> {
    kernel.drive().await;
    let enabled = startup.wait().await?;
    let response = async {
        let instance = enabled
            .instance(instance)
            .ok_or("call instance was not started by this request")?;
        let capability = match version {
            Some(version) => kernel.capability_exact(instance, capability, version)?,
            None => kernel.capability(instance, capability)?,
        };
        let operation = kernel.submit(&capability, method, payload)?;
        kernel.drive().await;
        Ok(operation.wait().await?)
    }
    .await;
    let stopped = kernel.stop_batch(&enabled).await;
    Ok(InvocationOutcome { response, stopped })
}
