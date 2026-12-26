local s = tq.use("union_promise")
local Deal = s.Deal
local out = Deal:with_namespace(tq.file_namespace("output"))
out.n = Deal.id.key[1]
-- The reference lies in one selection or in the other: the metric of each
-- is read where the fact belongs to it. User 1 belongs to both.
out.tax = Deal.either.tax
out.bonus = Deal.either.bonus
out.german = Deal.either:is(s.German)
return out
