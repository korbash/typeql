local probes = tq.namespace("stored_tuple_probes")

function probes.references(ns, storage)
  local function base(name, offset)
    ns[name] = tq.dimension{key = tq.Integer}
    local d = ns[name]:with_namespace(ns)
    d.key = d.id.key[1]
    local table = tq.catalog{schema = ns[name], rows = {{KEY = 1}, {KEY = 2}}}
    table.KEY = d.id.key[1]
    storage[name] = table
    d:require_storage{from = {table}}
    d.identifier = d.key + offset
    ns[name]._value = d.identifier
    return d
  end
  local a = base("A", 100)
  base("B", 200)

  ns.Visit = tq.dimension{key = tq.Integer}
  local v = ns.Visit:with_namespace(ns)
  v.seq = v.id.key[1]
  v:declare("a", ns.A)
  v:declare("b", ns.B)
  local visits = tq.catalog{schema = ns.Visit, rows = {
    {SEQ = 1, A = 1, B = 1}, {SEQ = 2, A = 1, B = 1},
    {SEQ = 3, A = 2, B = 1}, {SEQ = 4, A = 2, B = 2},
  }}
  visits.SEQ = v.id.key[1]
  visits.A = v.a:with_namespace(ns).id.key[1]
  visits.B = v.b:with_namespace(ns).id.key[1]
  storage.Visits = visits
  v:require_storage{from = {visits}}

  ns.Write = tq.dimension{key = tq.Integer}
  local w = ns.Write:with_namespace(ns)
  w.wid = w.id.key[1]
  w:declare("code", tq.product(ns.A, tq.Integer), {inverse = true})
  w:declare("duo", tq.product(ns.A, ns.B))
  w:declare("nested", tq.product{payload = tq.product{ref = ns.A, serial = tq.Integer}, tag = tq.Integer})
  local records = ns.Write:materialized_as{database = "fixture", table = "STORED_TUPLE_REFS", key = {"WID"}}
  records.WID = w.id.key[1]
  records.CODE = w.code
  records.DUO = w.duo
  records.NEST = w.nested
  storage.Records = records
  w:require_storage{from = {records}}
  return w, v, a
end

function probes.events(ns, storage)
  ns.Event = tq.dimension{key = tq.Integer}
  local e = ns.Event:with_namespace(ns)

  e:declare("bt", tq.product(tq.Integer, tq.Bool) | nil)
  e:declare("bi", tq.product(tq.Integer, tq.Bool | tq.Integer))
  local table = ns.Event:materialized_as{database = "fixture", table = "STORED_TUPLE_ROLES", key = {"ID"}}
  table.ID = e.id.key[1]
  table.BT = e.bt
  table.BI = e.bi
  storage.Events = table
  e:require_storage{from = {table}}
  return e
end
