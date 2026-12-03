local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local w = r.b:and_(r.c)
local y = r.id
for i = 1, 64 do y = w:choose(y + 1, y) end
m.out.y = y
return m.out
