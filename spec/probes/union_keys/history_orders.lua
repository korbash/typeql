local s = tq.use("union_keys")
local M = s.Move
-- The current move names an object of either family: moves 1 and 3 name
-- the part ("east", 1) and move 2 the stock with the same key.
local out = M:with_namespace(tq.file_namespace("output"))
out.n = M.id.key[1]
out.price = M.from.price
out.same = M.count:sum{by = M.from}:at(M.from)
return out
