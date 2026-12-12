local n = tq.namespace("n")
local w = tq.namespace("w")
local inputs = tq.namespace("inp")
local links = tq.file_namespace("links")
tq.use(n)
local O = tq.file_namespace("output")
local sources = {"a", "b", "c", "d"}
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
local key
for _, s in ipairs(sources) do
  local k = tq.product{source = tq.value(tq.String, s), native_id = tq.Integer}
  key = key and (key | k) or k
end
Deal:declare("id", key, {inverse = true})
Deal:declare("created_at", tq.Time)
local filter_input = n.Deal:with_namespace(inputs)
filter_input:declare("flag", tq.Integer)
local parts, contexts = {}, {}
for _, s in ipairs(sources) do
  local part = n.Deal:filter(Deal.id.source:eq(s))
  local phys = part:materialized_as{database = "fixture", table = "RS_" .. s, key = {"ID"}}
  phys.ID = phys.id.native_id
  phys.CREATED_AT = Deal.created_at
  inputs[s] = tq.dimension()
  local ctx = inputs[s]:with_namespace(inputs)
  ctx:declare("native_id", tq.Integer, {inverse = true})
  ctx:declare("item", tq.Integer | nil)
  ctx:declare("status", tq.Integer)
  ctx:declare("flag", tq.Integer)
  ctx:declare("note", tq.String | nil)
  local det = inputs[s]:materialized_as{database = "fixture", table = "RS_" .. s, key = {"ID"}}
  det.ID = ctx.native_id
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
  local looked = ctx.native_id:inverse(part:with_namespace(n).id.native_id):with_namespace(inputs)
  contexts[#contexts + 1] = {s, looked}
end
Deal:with_namespace(n:only{"id", "created_at"}):require_storage{from = parts}
local branches = {}
for _, c in ipairs(contexts) do
  branches[#branches + 1] = {Deal.id.source:eq(c[1]), tq.tuple{item = c[2].item, status = c[2].status, note = c[2].note}}
end
local packet = n.Deal:case(branches)
n.Cv = n.Deal:filter(Deal.id.source:is("a", "b", "c", "d"))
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
local from_sale = n.Resale:with_namespace(links)
input.native_key = Deal.id.native_id:to_string()
local combinations = tq.product{buy = n.Buyout, sale = n.Resale}
local buy = combinations.buy:with_namespace(n)
local sale = combinations.sale:with_namespace(n)
local candidates = combinations:filter(
  buy.id.source:eq(sale.id.source):and_(buy.item:eq(sale.item)):and_(buy.created_at:lt(sale.created_at)))
local cb = candidates.buy:with_namespace(n)
local latest_date = cb.created_at:max{by = candidates.sale}
local latest = candidates:filter(cb.created_at:eq(latest_date:at(candidates.sale)))
local buyout_key = latest.buy:with_namespace(links).native_key:min{by = latest.sale}:at(Sell)
from_sale.buyout = Deal.id:inverse(tq.tuple{source = Sell.id.source, native_id = buyout_key:to_number():floor()})
local first_date = Sell.created_at:min{by = from_sale.buyout}
local first = n.Resale:filter(Sell.created_at:eq(first_date:at(from_sale.buyout)))
local first_key = first:with_namespace(links).native_key:min{by = first:with_namespace(links).buyout}:at(Buy)
Buy.resale = Deal.id:inverse(tq.tuple{source = Buy.id.source, native_id = first_key:to_number():floor()})
O.Rows = n.Buyout:filter(Buy.id.source:is("a", "c"))
local o = O.Rows:with_namespace(O)
o.source = Buy.id.source
o.native = Buy.id.native_id
o.resale = Buy.resale.id.native_id
return o
