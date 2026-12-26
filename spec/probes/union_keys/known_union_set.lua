local s = tq.use("union_known")
local A = s.Actor
-- The union itself: the user and the side called "swap" are two facts.
local out = A:with_namespace(tq.file_namespace("output"))
out.code = A.id.key[1]
out.side = A:is(s.Side)
return out
