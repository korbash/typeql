
local fields = tq.namespace("round16_fields")
tq.use(fields)
tq.set_default_namespace(fields)
return tq.use("probe_round16_work").terms(8, fields, tq.file_namespace("physical"))
