local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local v = r.b
for i = 1, 16 do
  if i % 2 == 0 then v = v:and_(r.c:or_(v)) else v = v:or_(r.c:and_(v)) end
end
m.out.v = v
return m.out
