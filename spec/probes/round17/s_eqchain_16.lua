
local m = tq.use("probe_tv17").build()
local r = m.row
local v = r.b
for i = 1, 16 do v = v:eq(v):and_(v:or_(v:not_())) end
m.out.v = v
return m.out
