local probes = tq.use("display_id_probes")
local fields = tq.namespace("display_id_model")
tq.use(fields, {hide = {"identifier"}})
local storage = tq.file_namespace("storage")
local output = tq.file_namespace("output")
local user = probes.users(fields, storage, "uid", "distinct")
local visit, out = probes.report(fields, storage, output, "uid")
out.ref = visit.user
return out
