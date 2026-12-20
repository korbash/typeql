local probes = tq.use("display_id_probes")
local fields = tq.namespace("display_id_model")
tq.use(fields)
local storage = tq.file_namespace("storage")
local output = tq.file_namespace("output")
local user = probes.users(fields, storage, "uid", "distinct")
fields.User._value = user.identifier
local visit, out = probes.report(fields, storage, output, "uid")
local build = tq.use("probe_cube").build
return build(fields.Visit, fields, function(v) return {ref = v.user} end,
    {"ref"}, {{}, {"ref"}}, {n = function(v,key) return v:count{by = key} end})
