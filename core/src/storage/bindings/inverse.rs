//! Leaves of a computed inverse. Prove the key's injectivity once on
//! the whole domain. Its arguments only need to be readable. No individual
//! field has to be injective and no table for the union itself is required.
use super::*;

impl Store {
    pub(crate) fn inverse_input_domain(&self, id: &CellId) -> Result<(Domain, CellId)> {
        if let Some(domain) = Domain::dimension_cell(id, &mut self.fetch())? {
            return Ok((domain, *id));
        }
        let domain = Domain::metric_cell(id, &mut self.fetch())?
            .ok_or("inverse lookup requires a metric domain")?;
        Ok((domain, self.physical_declared_metric(id)?))
    }

    pub(crate) fn inverse_inputs(&self, function: CellId) -> Result<Vec<CellId>> {
        let metric = Self::declared_key(&function, true, |id| {
            let cell = self.require_cell(id)?;
            Ok((cell.formula.clone(), cell.result.clone()))
        })?;
        let target = self.require_cell(&metric)?;
        if !matches!(
            target.formula.operation,
            Operation::Formula { unique: true }
        ) {
            return Ok(vec![function]);
        }
        let mut pending = vec![metric];
        let mut seen = BTreeSet::new();
        let mut populations = BTreeMap::new();
        let mut covered = BTreeSet::new();
        let mut fields = Vec::new();
        let mut fetch = self.fetch();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            crate::interrupt::check()?;
            let entry = self.require_cell(&id)?;
            match &entry.formula.operation {
                Operation::SourceField { .. } | Operation::HistoryProjection(_) => {
                    let domain = Domain::metric_cell(&id, &mut fetch)?
                        .ok_or("missing field domain in computed key")?;
                    covered.insert(domain.key()?);
                    fields.push(id);
                }
                Operation::Dimension { .. } => {
                    let domain = Domain::dimension_cell(&id, &mut fetch)?
                        .ok_or("missing population in computed key")?;
                    populations.insert(domain.key()?, id);
                }
                _ => entry.result.value.visit_inputs(&mut |input| {
                    pending.push(*input);
                    Ok(())
                })?,
            }
        }
        // A constant branch still needs a source of facts.
        fields.extend(
            populations
                .into_iter()
                .filter_map(|(key, id)| (!covered.contains(&key)).then_some(id)),
        );
        if fields.is_empty() {
            fields.push(function);
        }
        Ok(fields)
    }
}
