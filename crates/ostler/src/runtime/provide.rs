//! Native registration is one management command, with ownership returned
//! only when the caller receives a definitive rejection.
use super::{native::Native, port::Submission, *};

#[derive(Debug, thiserror::Error)]
pub enum ProvideError {
    #[error("provider rejected: {reason}")]
    Rejected {
        reason: Rejection,
        spec: ProviderSpec,
    },
    #[error("provider outcome unknown: {reason:?}")]
    OutcomeUnknown { reason: AccessFailure },
}

// An unread rejection is still domain-owned. Keep the guarded object inside
// the reply until the host actually receives it.
pub(super) struct Offering {
    pub descriptor: Box<PluginDescriptor>,
    pub label: Option<Label>,
    pub provider: Native,
}
impl Offering {
    fn restore(self) -> ProviderSpec {
        let mut spec = ProviderSpec::boxed(*self.descriptor, self.provider.into_provider());
        spec.label = self.label;
        spec
    }
}
pub(super) type Provide = Ticket<Arc<InstanceInfo>, (Rejection, Offering)>;

impl Runtime {
    /// Publish a trusted leaf service. The returned handle is non-controlling.
    pub async fn provide(&self, spec: ProviderSpec) -> Result<Instance, ProvideError> {
        let port = &self.port;
        let weight = port.check_access().and_then(|()| {
            let label = spec.label.as_ref().map_or(0, |l| l.as_str().len());
            if label > port.config.limits.instances.max_label_bytes {
                return Err(Rejection::InvalidLabel);
            }
            command_weight(1, &[label, batch::descriptor_weight(&spec.descriptor)?])
        });
        let bytes = match weight {
            Ok(bytes) => bytes,
            Err(reason) => return Err(ProvideError::Rejected { reason, spec }),
        };
        let mut input = Some(spec);
        let result = port
            .submit(bytes, false, port.management_wait(), |ticket| {
                let (descriptor, label, provider) = input.take().unwrap().into_parts();
                Command::Provide(
                    Offering {
                        descriptor: Box::new(descriptor),
                        label,
                        provider: Native::new(port, provider),
                    },
                    ticket,
                )
            })
            .await;
        match result {
            Ok(Ok(info)) => Ok(Instance {
                port: port.clone(),
                info,
            }),
            Ok(Err((reason, offering))) => Err(ProvideError::Rejected {
                reason,
                spec: offering.restore(),
            }),
            Err(Submission::Rejected(reason)) => Err(ProvideError::Rejected {
                reason,
                spec: input.unwrap(),
            }),
            Err(Submission::Unknown(reason)) => Err(ProvideError::OutcomeUnknown { reason }),
        }
    }
}
