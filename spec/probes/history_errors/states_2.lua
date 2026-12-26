local s = tq.use("history_errors")
s.family(2)
-- Every state of the branch of errors with its fields: the filter has
-- already selected the branch by the label of the state.
return s.Errors:with_namespace(tq.namespace("history_errors_fields"))
