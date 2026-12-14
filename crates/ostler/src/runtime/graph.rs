//! Only new instances participate. Existing providers cannot acquire edges
//! back into this batch. Both callers validate target membership first.
use std::collections::BTreeSet;

pub(crate) struct Graph<'a> {
    providers: Vec<Vec<(&'a str, usize)>>,
    consumers: Vec<Vec<usize>>,
}

impl<'a> Graph<'a> {
    pub(crate) fn new(vertices: usize) -> Self {
        Self {
            providers: vec![Vec::new(); vertices],
            consumers: vec![Vec::new(); vertices],
        }
    }

    pub(crate) fn bind(&mut self, consumer: usize, alias: &'a str, provider: usize) {
        self.providers[consumer].push((alias, provider));
        self.consumers[provider].push(consumer);
    }

    /// Return provider-first positions or one real cycle in alias order.
    pub(crate) fn order(self) -> Result<Vec<usize>, Vec<(usize, &'a str, usize)>> {
        let mut needed: Vec<_> = self.providers.iter().map(Vec::len).collect();
        let mut ready: BTreeSet<_> = (0..needed.len()).filter(|&i| needed[i] == 0).collect();
        let mut order = Vec::with_capacity(needed.len());
        while let Some(provider) = ready.pop_first() {
            order.push(provider);
            for &consumer in &self.consumers[provider] {
                needed[consumer] -= 1;
                if needed[consumer] == 0 {
                    ready.insert(consumer);
                }
            }
        }
        let Some(mut current) = needed.iter().position(|&n| n > 0) else {
            return Ok(order);
        };
        // The residual graph has a provider for every remaining consumer.
        // Discard the acyclic prefix at the first repeated vertex.
        let mut seen = vec![None; needed.len()];
        let mut path = Vec::new();
        loop {
            if let Some(start) = seen[current] {
                return Err(path.split_off(start));
            }
            seen[current] = Some(path.len());
            let &(alias, provider) = self.providers[current]
                .iter()
                .find(|&&(_, p)| needed[p] > 0)
                .expect("residual in-degree requires a residual binding");
            path.push((current, alias, provider));
            current = provider;
        }
    }
}
