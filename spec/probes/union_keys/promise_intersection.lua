local s = tq.use("union_promise")
local Deal = s.Deal
local out = Deal:with_namespace(tq.file_namespace("output"))
out.n = Deal.id.key[1]
-- The reference is promised to lie in both selections: the metric of each
-- applies to it.
out.tax = Deal.both.tax
out.bonus = Deal.both.bonus
return out
