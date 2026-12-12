-- Each part of a union keeps only the rows its storage filter accepts. The
-- filter belongs to the read of the part's table: a time range, a row output
-- and an aggregate over the part all read the same filtered scan.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
local key = tq.product{source = tq.value(tq.String, "a"), native = tq.Integer}
  | tq.product{source = tq.value(tq.String, "b"), native = tq.Integer}
s.Ev = tq.dimension()
local ev = s.Ev:with_namespace(s)
ev:declare("id", key, {inverse = true})
ev:declare("kind", tq.String)
ev:declare("moment", tq.Time)
ev:declare("v", tq.Integer | nil)
local function part(label, name)
  local stored = s.Ev:filter(ev.id.source:eq(label))
    :materialized_as{database = "fixture", table = name, key = {"ID"}}
  stored.ID = stored.id.native
  stored.KIND = ev.kind
  stored.MOMENT = ev.moment
  stored.V = ev.v
  stored:with_inverse(function(r) return r:filter(r.KIND:ne("skip")) end)
  dwh[name] = stored
  return dwh[name]
end
ev:require_storage{from = {part("a", "LW_EA"), part("b", "LW_EB")}}
local start = tq.value(tq.Time, "2024-01-02T00:00:00+00:00")
O.Recent = s.Ev:filter(ev.moment:gte(start))
local out = O.Recent:with_namespace(O)
out.native = ev.id.native
out.source = ev.id.source
out.v = ev.v
out.kind_total = ev.v:sum{by = ev.kind}:at(ev.kind)
return out
