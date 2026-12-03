local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local w = r.b:and_(r.c)
local v = r.b
for i = 1, 16 do v = w:choose(v, v:not_()) end
m.out.v = v
return m.out
