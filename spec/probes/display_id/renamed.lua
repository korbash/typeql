local probes = tq.use("display_id_probes")
local fields = tq.namespace("renamed_display_model")
tq.use(fields)
local storage = tq.file_namespace("storage")
local output = tq.file_namespace("output")
local user = probes.users(fields, storage, "number", "distinct")
fields.User._value = user.identifier
local visit, out = probes.report(fields, storage, output, "number")
out.ref = visit.user
return out
