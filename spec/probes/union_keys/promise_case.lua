local s = tq.use("union_promise")
local Deal = s.Deal
local out = Deal:with_namespace(tq.file_namespace("output"))
out.n = Deal.id.key[1]
-- The first arm holds a user proved to lie in both selections, the default
-- holds a bot: the choice is a fact of (German & Vip) | Bot | Null.
local x = Deal:case{{Deal.who:is(s.German):and_(Deal.who:is(s.Vip)), Deal.who}, default = Deal.bot}
out.tax = x.tax
out.bonus = x.bonus
out.name = x.name
out.bot = x:is(s.Bot)
return out
