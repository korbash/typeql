local s = tq.use("union_known")
local E = s.Event
-- A role named by one branch alone.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.shelf = E.where.id.key.shelf
return out
