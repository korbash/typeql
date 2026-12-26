local s = tq.use("history_errors")
s.family(4, true)
-- Every deleted state with its fields: the filter has already selected the
-- states without a label.
return s.Gone:with_namespace(tq.namespace("history_errors_fields"))
