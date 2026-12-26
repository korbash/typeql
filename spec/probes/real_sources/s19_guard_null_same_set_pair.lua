local n = tq.namespace("n")
local w = tq.namespace("w")
local inputs = tq.namespace("inp")
local links = tq.file_namespace("links")
tq.use(n)
local O = tq.file_namespace("output")
local sources = {"a", "b", "c", "d"}
local key
for _, s in ipairs(sources) do
  local k = tq.product{source = tq.value(tq.String, s), native_id = tq.Integer}
  key = key and (key | k) or k
end
n.Deal = tq.dimension{key = key}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key
Deal:declare("created_at", tq.Time)
local filter_input = n.Deal:with_namespace(inputs)
filter_input:declare("flag", tq.Integer)
local parts, contexts = {}, {}
for _, s in ipairs(sources) do
  local part = n.Deal:filter(Deal.id.key.source:eq(s))
  local phys = part:materialized_as{database = "fixture", table = "RS_" .. s, key = {"ID"}}
  phys.ID = phys.id.key.native_id
  phys.CREATED_AT = Deal.created_at
  inputs[s] = tq.dimension{key = tq.Integer}
  local ctx = inputs[s]:with_namespace(inputs)
  ctx.native_id = ctx.id.key[1]
  ctx:declare("item", tq.Integer | nil)
  ctx:declare("status", tq.Integer)
  ctx:declare("flag", tq.Integer)
  ctx:declare("note", tq.String | nil)
  local det = inputs[s]:materialized_as{database = "fixture", table = "RS_" .. s, key = {"ID"}}
  det.ID = ctx.id.key[1]
  det.ITEM = ctx.item
  det.STATUS = ctx.status
  det.FLAG = ctx.flag
  det.NOTE = ctx.note
  if s == "a" then
    phys.FLAG = filter_input.flag
    phys:with_inverse(function(r) return r:filter(r.FLAG:eq(1):not_()) end)
    det:with_inverse(function(r) return r:filter(r.FLAG:eq(1):not_()) end)
  else
    phys.FLAG = tq.unused
  end
  w["D_" .. s] = phys
  parts[#parts + 1] = w["D_" .. s]
  w["C_" .. s] = det
  ctx:require_storage{from = {w["C_" .. s]}}
  local looked = ctx.id.key[1]:inverse(part:with_namespace(n).id.key.native_id):with_namespace(inputs)
  contexts[#contexts + 1] = {s, looked}
end
Deal:with_namespace(n:only{"identifier", "created_at"}):require_storage{from = parts}
local branches = {}
for _, c in ipairs(contexts) do
  branches[#branches + 1] = {Deal.id.key.source:eq(c[1]), tq.tuple{item = c[2].item, status = c[2].status, note = c[2].note}}
end
local packet = n.Deal:case(branches)
n.Cv = n.Deal:filter(Deal.id.key.source:is("a", "b", "c", "d"))
local Cv = n.Cv:with_namespace(n)
Cv.item = packet.item
Cv.note = packet.note
Deal.status = packet.status
local input = n.Deal:with_namespace(links)
local has_item = Cv.item:is_not()
n.Buyout = n.Cv:filter(Cv.status:eq(1):and_(has_item))
n.Resale = n.Cv:filter(Cv.status:eq(2):and_(has_item))
local Buy = n.Buyout:with_namespace(n)
local Sell = n.Resale:with_namespace(n)
n.Nz = n.Cv:filter(Cv.note:is(tq.String(tq.Number)))
local nz = n.Nz:with_namespace(n)
-- The narrowed value is NULL where the item is: its narrowing is NULL there.
local note2 = n.Cv:case{{Cv.item:is_not(), Cv.note}}
n.N2 = n.Cv:filter(note2:is(tq.String(tq.Number)))
n.Big2 = n.N2:filter(note2:to_number():gte(450))
local c = tq.product{x = n.Big2, y = n.Big2}
local x = c.x:with_namespace(n)
local y = c.y:with_namespace(n)
O.Rows = c:filter(x.item:eq(y.item))
local o = O.Rows:with_namespace(O)
o.xs = x.id.key.source
o.xn = x.id.key.native_id
o.ys = y.id.key.source
o.yn = y.id.key.native_id
return o
