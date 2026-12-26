local s = tq.use("union_promise")
local Deal = s.Deal
local out = Deal:with_namespace(tq.file_namespace("output"))
out.n = Deal.id.key[1]
-- The same choice with the arm narrowed by `as_type` to each selection.
local x = Deal:case{
  {Deal.who:is(s.German):and_(Deal.who:is(s.Vip)), Deal.who:as_type(s.German):as_type(s.Vip)},
  default = Deal.bot}
out.tax = x.tax
out.bonus = x.bonus
out.name = x.name
return out
