local support = tq.use("probe_support")
local probes = tq.namespace("stored_discriminator_probes")

function probes.build(ns, storage, output, column_type)
  local base = support.build(ns, storage)
  local user = base("User", tq.Integer, {}, {{ID = 201}, {ID = 202}})
  local other = base("Other", tq.Integer, {}, {{ID = 201}})
  ns.Record = tq.dimension{key = tq.Integer}
  local record = ns.Record:with_namespace(ns)

  record:declare("code", column_type(user, other))
  local table = ns.Record:materialized_as{
    database = "fixture", table = "STORED_DISCRIMINATOR", key = {"ID"},
  }
  table.ID = record.id.key[1]
  table.CODE = record.code
  storage.Records = table
  record:require_storage{from = {table}}

  local view = ns.Record:with_namespace(output)
  view.identifier = record.id.key[1]
  view.code = record.code
  return view
end
