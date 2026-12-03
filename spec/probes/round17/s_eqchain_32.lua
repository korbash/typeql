local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local v = r.b
for i = 1, 32 do v = v:eq(v):and_(v:or_(v:not_())) end
m.out.v = v
return m.out
