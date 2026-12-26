local s = tq.namespace("latest_branches")
local o = tq.namespace("owned")
local O = tq.file_namespace("output")
tq.use(o)
tq.set_default_namespace(o)
local Side = s.Side
local side = Side:with_namespace(s)
-- The same rule without a history: the owner of a side is one value, a shop
-- and a bank are different roots. One test is written in place and the other
-- is a published flag; the first selection is narrowed further.
Side.of_bank = side.owner:is(s.Bank)
o.ShopSide = Side:filter(side.owner:is(s.Shop)):filter(side.amount:lt(10):coalesce(false))
o.BankSide = Side:filter(Side.of_bank)
o.ShopSide.title = "shop"
o.BankSide.title = side.kind:upper()
o.ShopSide.place = side.owner:with_namespace(s).city
o.BankSide.place = side.owner:with_namespace(s).code
o.Owned = tq.one_of{o.ShopSide, o.BankSide}
local out = o.Owned:with_namespace(O)
out.n = o.Owned.id.key[1]
out.title = o.Owned.title
out.place = o.Owned.place
return out
