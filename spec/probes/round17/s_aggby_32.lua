local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local v = r.b
for i = 1, 32 do v = v:and_(r.c:or_(v)) end
local out = v:image{"v"}
out.cnt = m.rows:count{by = v}
out.sx = r.x:sum{by = v}
return out
