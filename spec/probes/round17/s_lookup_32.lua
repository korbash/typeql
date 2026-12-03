local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local v = r.b
local k = r.id
for i = 1, 32 do
  v = v:and_(r.c:or_(v))
  k = m.rows:case{{v, k}}
end
m.out.lx = r.id:inverse(k):with_namespace(m.s).x
return m.out
