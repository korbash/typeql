local probes = tq.use("display_id_probes")
local fields = tq.namespace("display_id_model")
tq.use(fields)
local storage = tq.file_namespace("storage")
local output = tq.file_namespace("output")
local user = probes.users(fields, storage, "uid", "missing")
local visit, out = probes.report(fields, storage, output, "uid")
local ref = visit.user
out.n = visit:count{by = ref}:at(ref)
return out
