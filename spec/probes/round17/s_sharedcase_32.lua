local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local w = r.b:and_(r.c)
local y = r.id
for i = 1, 32 do y = m.rows:case{{w, y + 1}, {w:not_(), y - 1}, default = y} end
m.out.y = y
return m.out
