local probes = tq.use("display_id_probes")
local fields = tq.namespace("display_id_model")
tq.use(fields)
local storage = tq.file_namespace("storage")
local output = tq.file_namespace("output")
local user = probes.users(fields, storage, "uid", "distinct")
fields.User._value = user.identifier
fields.Active = tq.dimension(fields.User)
local active = fields.Active:with_namespace(fields:only{"uid"})
local stored = fields.Active:materialized_as{
    database = "fixture", table = "DISPLAY_ID_USER", key = {"UID"},
}
stored.UID = user.id.key[1]
stored:with_inverse(function(rows) return rows:filter(rows.UID:lte(12)) end)
storage.Active = stored
active:require_storage{from = {stored}}
local visit, out = probes.report(fields, storage, output, "uid", fields.Active)
out.subset = visit.active
local filtered = fields.User:filter(user.uid:lte(12))
local ref = visit.user
out.filtered = fields.Visit:case{{ref:is(filtered), ref}}
return out
