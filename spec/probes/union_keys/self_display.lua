local s = tq.use("union_self")
local D = s.Deal
local O = tq.file_namespace("output")
-- Deal 1 and user 1 are shown as different facts.
local out = D:with_namespace(O)
out.n = D.id.key[1]
out.party = D.party
return out
