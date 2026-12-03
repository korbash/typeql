local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local w0 = tq.tuple((g.a / g.z), g.at:to_timezone(g.zone):to_day())
local w1 = g.k:ne(1):choose(tq.tuple{x = w0, i = 1}, tq.tuple{x = tq.unit, i = -1})
local w2 = g.k:ne(2):choose(tq.tuple{x = w1, i = 2}, tq.tuple{x = tq.unit, i = -2})
local w3 = g.k:ne(3):choose(tq.tuple{x = w2, i = 3}, tq.tuple{x = tq.unit, i = -3})
local w4 = g.k:ne(4):choose(tq.tuple{x = w3, i = 4}, tq.tuple{x = tq.unit, i = -4})
local w5 = g.k:ne(5):choose(tq.tuple{x = w4, i = 5}, tq.tuple{x = tq.unit, i = -5})
local w6 = g.k:ne(6):choose(tq.tuple{x = w5, i = 6}, tq.tuple{x = tq.unit, i = -6})
local w7 = g.k:ne(7):choose(tq.tuple{x = w6, i = 7}, tq.tuple{x = tq.unit, i = -7})
local w8 = g.k:ne(8):choose(tq.tuple{x = w7, i = 8}, tq.tuple{x = tq.unit, i = -8})
local w9 = g.k:ne(9):choose(tq.tuple{x = w8, i = 9}, tq.tuple{x = tq.unit, i = -9})
local w10 = g.k:ne(10):choose(tq.tuple{x = w9, i = 10}, tq.tuple{x = tq.unit, i = -10})
local out = G:with_namespace(O)
out.id = g.id
out.c = G:case{{g.ok, w10}}
return out
