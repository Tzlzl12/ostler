use std::sync::{Arc, Mutex};

use super::{CompilationLimits, CompileError};

#[derive(Default)]
pub(super) struct Budget {
    jobs: usize,
    objects: usize,
    bytes: usize,
}

pub(super) struct Job<'a>(&'a Mutex<Budget>);

pub(super) struct Permit {
    budget: Arc<Mutex<Budget>>,
    size: usize,
}

impl Budget {
    // Check all dimensions before committing any of them. No external work
    // runs under the lock, including parser/validator and Wasmtime destructors.
    pub(super) fn reserve<'a>(
        budget: &'a Arc<Mutex<Self>>, limits: &CompilationLimits, size: usize,
    ) -> Result<(Job<'a>, Permit), CompileError> {
        let mut b = budget.lock().unwrap();
        if b.jobs >= limits.max_concurrent_compilations {
            return Err(CompileError::ConcurrentLimit);
        }
        if b.objects >= limits.max_compiled_components {
            return Err(CompileError::ObjectLimit);
        }
        let bytes = b
            .bytes
            .checked_add(size)
            .filter(|n| *n <= limits.max_compiled_source_bytes)
            .ok_or(CompileError::SourceLimit)?;
        b.jobs += 1;
        b.objects += 1;
        b.bytes = bytes;
        Ok((
            Job(budget),
            Permit {
                budget: Arc::clone(budget),
                size,
            },
        ))
    }
}

impl Drop for Job<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().jobs -= 1;
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut b = self.budget.lock().unwrap();
        b.objects -= 1;
        b.bytes -= self.size;
    }
}
