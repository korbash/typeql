local probes = tq.use("display_id_probes")
local fields = tq.namespace("display_id_model")
tq.use(fields)
local storage = tq.file_namespace("storage")
local output = tq.file_namespace("output")
local user = probes.users(fields, storage, "uid", "tuple")
local visit, out = probes.report(fields, storage, output, "uid")
out.ref = visit.user:with_namespace(fields).identifier
out.tuple = tq.tuple{seq = visit.seq, user = visit.user:with_namespace(fields).identifier}
return out
