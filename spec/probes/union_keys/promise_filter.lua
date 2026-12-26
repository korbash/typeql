local s = tq.use("union_promise")
-- A selection of a selection by the condition of the other one.
local O = tq.file_namespace("output")
O.Both = s.German:filter(s.User.vip)
local out = O.Both:with_namespace(O)
out.n = O.Both.id.key[1]
out.tax = O.Both.tax
out.bonus = O.Both.bonus
return out
