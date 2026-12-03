local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local v = r.b
for i = 1, 16 do v = v:and_(r.c):or_(v:and_(r.c:not_())) end
m.out.v = v
return m.out
