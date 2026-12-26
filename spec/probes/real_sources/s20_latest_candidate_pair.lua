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
-- The latest earlier buy of the same item for each resale: the maximum over
-- the candidate pairs of a sale, then the candidates at that maximum.
local combinations = tq.product{buy = n.Buyout, sale = n.Resale}
local b = combinations.buy:with_namespace(n)
local s = combinations.sale:with_namespace(n)
local candidates = combinations:filter(b.id.key.source:eq(s.id.key.source):and_(b.item:eq(s.item)):and_(b.created_at:lt(s.created_at)))
local cb = candidates.buy:with_namespace(n)
local latest_date = cb.created_at:max{by = candidates.sale}
local latest = candidates:filter(cb.created_at:eq(latest_date:at(candidates.sale)))
local buyout = latest.buy:with_namespace(n).id.key.native_id:min{by = latest.sale}:at(n.Resale)
local o = n.Resale:with_namespace(O)
o.native = Sell.id.key.native_id
o.source = Sell.id.key.source
o.buyout = buyout
return o
