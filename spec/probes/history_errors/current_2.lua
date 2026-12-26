local s = tq.use("history_errors")
s.family(2)
-- The keys whose latest state is an error, with the fields of the family.
-- A current fact has the same key type, so its stored fields are columns too:
-- the snapshot of current facts is read once by the key.
return s.Failed:with_namespace(tq.namespace("history_errors_fields"))
