local s = tq.use("union_self")
local D = s.Deal
local O = tq.file_namespace("output")
-- Whether the party is a current deal.
local out = D:with_namespace(O)
out.n = D.id.key[1]
out.live = D.party:is(s.Deal)
return out
