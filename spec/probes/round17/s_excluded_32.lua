
local m = tq.use("probe_tv17").build()
local r = m.row
local v = r.b
for i = 1, 32 do v = v:and_(r.c):or_(v:and_(r.c:not_())) end
m.out.v = v
return m.out
