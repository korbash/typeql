local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local v = r.b
for i = 1, 12 do v = r.c:choose(v, v:not_()) end
m.out.v = v
return m.out
