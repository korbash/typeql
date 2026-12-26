-- Two variants of one root differ by a literal role of the key. Both are
-- stored in one table with a column of that role; each variant's rows are
-- selected by the role, although on the variant the role is one literal.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
local key = tq.product{source = tq.value(tq.String, "a"), native = tq.Integer}
  | tq.product{source = tq.value(tq.String, "b"), native = tq.Integer}
s.Item = tq.dimension{key = key}
local item = s.Item:with_namespace(s)
item:declare("x", tq.Integer | nil)
local tables = {}
for _, label in ipairs{"a", "b"} do
  local rows = s.Item:filter(item.id.key.source:eq(label))
  local stored = rows:materialized_as{database = "fixture", table = "NR_ITEMS", key = {"SOURCE", "ID"}}
  stored.SOURCE = item.id.key.source
  stored.ID = item.id.key.native
  stored.X = item.x
  dwh["NR_ITEMS_" .. label] = stored
  tables[#tables + 1] = stored
end
item:require_storage{from = tables}
local out = s.Item:with_namespace(O)
out.source = item.id.key.source
out.native = item.id.key.native
out.x = item.x
return out
