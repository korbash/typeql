//! A member read always selects a metric in the executing file scope.
use super::*;
use crate::lua_boundary::MemberConstruction;

impl Graph {
    pub(in crate::module_graph) fn member(&mut self, record: MemberConstruction) -> Result<()> {
        let result = (|| {
            if record.name == "_value" {
                // §7.8: the display setting is not an operand.
                return Err("x._value is not available as an operand; publish the display computation as an ordinary metric".into());
            }
            let receiver = self.syntax_cell(record.receiver)?;
            let (decision, _) = self.lookup_decision_for(
                Some(&record.name),
                &record.scope,
                record
                    .site
                    .location
                    .as_ref()
                    .map(|location| location.path.as_str()),
                &receiver,
                false,
            )?;
            self.complete_expression(&record.site, &record.name, decision.formula)
        })();
        match result {
            Err(error) if !error.invalidates_command() => {
                self.constructor_error(&record.site, &record.name, error.to_string())
            }
            result => result,
        }
    }
}
