local s = tq.use("union_promise")
local Deal = s.Deal
local out = Deal:with_namespace(tq.file_namespace("output"))
out.n = Deal.id.key[1]
-- A union one branch of which is the intersection of the two selections.
local x = Deal.both:is_not():choose(Deal.both, Deal.bot)
out.tax = x.tax
out.bonus = x.bonus
out.name = x.name
return out
