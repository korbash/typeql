-- A union keyed by {source, native} stored in one table per source, and a
-- separate root "context" stored in the same table with the same key and the
-- same storage filter. A field of the union reads the context by its own key:
-- the found fact is the current row, so no join is needed.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
local key = tq.product{source = tq.value(tq.String, "a"), native = tq.Integer}
  | tq.product{source = tq.value(tq.String, "b"), native = tq.Integer}
s.Item = tq.dimension()
local item = s.Item:with_namespace(s)
item:declare("id", key, {inverse = true})
item:declare("kind", tq.String)
local function part(label, name)
  local rows = s.Item:filter(item.id.source:eq(label))
  local stored = rows:materialized_as{database = "fixture", table = name, key = {"ID"}}
  stored.ID = stored.id.native
  stored.KIND = item.kind
  stored.X = tq.unused
  stored:with_inverse(function(r) return r:filter(r.KIND:ne("skip")) end)
  dwh[name] = stored
  s[label] = tq.dimension()
  local ctx = s[label]:with_namespace(s)
  ctx:declare("native", tq.Integer, {inverse = true})
  ctx:declare("x", tq.Integer | nil)
  ctx:declare("ckind", tq.String)
  local detail = s[label]:materialized_as{database = "fixture", table = name, key = {"ID"}}
  detail.ID = ctx.native
  detail.X = ctx.x
  detail.KIND = ctx.ckind
  detail:with_inverse(function(r) return r:filter(r.KIND:ne("skip")) end)
  dwh["CTX_" .. name] = detail
  ctx:require_storage{from = {dwh["CTX_" .. name]}}
  return dwh[name], ctx.native:inverse(rows:with_namespace(s).id.native):with_namespace(s).x
end
local ta, xa = part("a", "LW_A")
local tb, xb = part("b", "LW_B")
item:require_storage{from = {ta, tb}}
item.x = s.Item:case{{item.id.source:eq("a"), xa}, {item.id.source:eq("b"), xb}}
s.Order = tq.dimension()
local order = s.Order:with_namespace(s)
order:declare("seq", tq.Integer, {inverse = true})
order:declare("src", tq.String)
order:declare("nid", tq.Integer | nil)
local to = s.Order:materialized_as{database = "fixture", table = "LW_O", key = {"SEQ"}}
to.SEQ = order.seq
to.SRC = order.src
to.NID = order.nid
dwh.LW_O = to
order:require_storage{from = {dwh.LW_O}}
local key = order:case{{order.src:eq("a"), tq.tuple{source = tq.value(tq.String, "a"), native = order.nid}},
  {order.src:eq("b"), tq.tuple{source = tq.value(tq.String, "b"), native = order.nid}}}
order.item = item.id:inverse(key)
local found = order.item:with_namespace(s)
local out = s.Order:with_namespace(O)
out.seq = order.seq
out.x = found.x
out.kind = found.kind
return out
