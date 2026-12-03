local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local v = r.b
for i = 1, 32 do v = v:or_(r.c:and_(v)) end
m.out.lg = v:lag{order_by = r.id}
m.out.v = v
return m.out
