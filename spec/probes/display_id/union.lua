local probes = tq.use("display_id_probes")
local fields = tq.namespace("display_id_model")
tq.use(fields)
local storage = tq.file_namespace("storage")
local output = tq.file_namespace("output")
local user = probes.users(fields, storage, "uid", "distinct")
fields.User._value = user.identifier
local visit, out = probes.report(fields, storage, output, "uid")
local ref = fields.Visit:case{{visit.seq:gt(2), visit.user}, default = 5}
out.ref = ref
out.tuple = tq.tuple{ref = ref, seq = visit.seq}
return out
