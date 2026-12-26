-- Defect 1: the equality of two lookups of a product must be the join
-- condition of the pair, not a check after the cross product.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Move, m = base("Move", tq.Integer, {kind = tq.String, at = tq.Integer}, {
  {ID = 1, KIND = "buy", AT = 10}, {ID = 2, KIND = "buy", AT = 20},
  {ID = 3, KIND = "sale", AT = 30}, {ID = 4, KIND = "buy", AT = 40},
  {ID = 5, KIND = "sale", AT = 50}, {ID = 6, KIND = "sale", AT = 60},
  {ID = 7, KIND = "sale", AT = 70}, {ID = 8, KIND = "buy", AT = 80},
  {ID = 9, KIND = "sale", AT = 90}})
-- The instance is read through a separate keyed context.
local Context, c = base("Context", tq.Integer, {instance = tq.Integer | nil}, {
  {ID = 1, INSTANCE = 10}, {ID = 2, INSTANCE = 20}, {ID = 3, INSTANCE = 10},
  {ID = 4, INSTANCE = 10}, {ID = 5, INSTANCE = 10}, {ID = 6, INSTANCE = 20},
  {ID = 7, INSTANCE = 30}, {ID = 8}, {ID = 9}})
m.instance = c.id.key[1]:inverse(m.id.key[1]):with_namespace(s).instance
s.Buy = Move:filter(m.kind:eq("buy"):and_(m.instance:is_not()))
s.Sale = Move:filter(m.kind:eq("sale"):and_(m.instance:is_not()))
local pairs = tq.product{buy = s.Buy, sale = s.Sale}
local buy = pairs.buy:with_namespace(s)
local sale = pairs.sale:with_namespace(s)
local candidates = pairs:filter(buy.instance:eq(sale.instance):and_(buy.at:lt(sale.at)))
local latest = candidates.buy:with_namespace(s).at:max{by = candidates.sale}
local Sale = s.Sale:with_namespace(s)
Sale.latest_buy_at = latest:at(s.Sale)
local out = s.Sale:with_namespace(O)
out.identifier = Sale.id.key[1]
out.latest_buy_at = Sale.latest_buy_at
return out
