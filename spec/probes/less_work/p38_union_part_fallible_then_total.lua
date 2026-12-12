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
item:declare("x", tq.Integer | nil)
local function part(label, tname, filter)
  local stored = s.Item:filter(item.id.source:eq(label))
    :materialized_as{database = "fixture", table = tname, key = {"ID"}}
  stored.ID = stored.id.native
  stored.X = item.x
  if filter then stored:with_inverse(filter) end
  dwh["P_" .. label] = stored
  return dwh["P_" .. label]
end
-- part a: rows with X/Z > 4 and then G = 1 (row 1 only); part b: KIND = skip (row 2).
item:declare("z", tq.Integer)
item:declare("g", tq.Integer)
local function p(label, filter)
  local st = s.Item:filter(item.id.source:eq(label)):materialized_as{database = "fixture", table = "RP_T", key = {"ID"}}
  st.ID = st.id.native
  st.X = item.x
  st.Z = item.z
  st.G = item.g
  st.KIND = tq.unused
  st.CODE = tq.unused
  st.NID = tq.unused
  st:with_inverse(filter)
  dwh["P" .. label] = st
  return dwh["P" .. label]
end
item:require_storage{from = {p("a", function(r) return r:filter((r.X / r.Z):gt(4)):filter(r.G:eq(1)) end),
          p("b", function(r) return r:filter(r.Z:eq(0)):filter(r.X:lt(30)) end)}}
local out = s.Item:with_namespace(O)
out.source = item.id.source
out.native = item.id.native
out.x = item.x
return out
