local probes = tq.use("display_id_probes")
local fields = tq.namespace("display_id_model")
tq.use(fields)
local storage = tq.file_namespace("storage")
local output = tq.file_namespace("output")
local user = probes.users(fields, storage, "uid", "missing")
local visit, out = probes.report(fields, storage, output, "uid")
local other = tq.namespace("chosen_ids")
tq.use(other, {rename = {public_code = "identifier"}})
fields.User:with_namespace(other).public_code = user.uid + 1000
out.ref = visit.user.identifier
return out
