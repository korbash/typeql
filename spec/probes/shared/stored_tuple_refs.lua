local probes = tq.namespace("stored_tuple_probes")

function probes.references(ns, storage)
  local function base(name, offset)
    ns[name] = tq.dimension()
    local d = ns[name]:with_namespace(ns)
    d:declare("key", tq.Integer, {inverse = true})
    local table = tq.catalog{schema = ns[name], rows = {{KEY = 1}, {KEY = 2}}}
    table.KEY = d.key
    storage[name] = table
    d:require_storage{from = {table}}
    d.id = d.key + offset
    return d
  end
  local a = base("A", 100)
  base("B", 200)

  ns.Visit = tq.dimension()
  local v = ns.Visit:with_namespace(ns)
  v:declare("seq", tq.Integer, {inverse = true})
  v:declare("a", ns.A)
  v:declare("b", ns.B)
  local visits = tq.catalog{schema = ns.Visit, rows = {
    {SEQ = 1, A = 1, B = 1}, {SEQ = 2, A = 1, B = 1},
    {SEQ = 3, A = 2, B = 1}, {SEQ = 4, A = 2, B = 2},
  }}
  visits.SEQ = v.seq
  visits.A = v.a:with_namespace(ns).key
  visits.B = v.b:with_namespace(ns).key
  storage.Visits = visits
  v:require_storage{from = {visits}}

  ns.Write = tq.dimension()
  local w = ns.Write:with_namespace(ns)
  w:declare("wid", tq.Integer, {inverse = true})
  w:declare("code", tq.product(ns.A, tq.Integer), {inverse = true})
  w:declare("duo", tq.product(ns.A, ns.B))
  w:declare("nested", tq.product{payload = tq.product{ref = ns.A, serial = tq.Integer}, tag = tq.Integer})
  local records = ns.Write:materialized_as{database = "fixture", table = "STORED_TUPLE_REFS", key = {"WID"}}
  records.WID = w.wid
  records.CODE = w.code
  records.DUO = w.duo
  records.NEST = w.nested
  storage.Records = records
  w:require_storage{from = {records}}
  return w, v, a
end

function probes.events(ns, storage)
  ns.Event = tq.dimension()
  local e = ns.Event:with_namespace(ns)
  e:declare("id", tq.Integer, {inverse = true})
  e:declare("bt", tq.product(tq.Integer, tq.Bool) | nil)
  e:declare("bi", tq.product(tq.Integer, tq.Bool | tq.Integer))
  local table = ns.Event:materialized_as{database = "fixture", table = "STORED_TUPLE_ROLES", key = {"ID"}}
  table.ID = e.id
  table.BT = e.bt
  table.BI = e.bi
  storage.Events = table
  e:require_storage{from = {table}}
  return e
end
