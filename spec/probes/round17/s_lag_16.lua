
local m = tq.use("probe_tv17").build()
local r = m.row
local v = r.b
for i = 1, 16 do v = v:or_(r.c:and_(v)) end
m.out.lg = v:lag{order_by = r.id.key[1]}
m.out.v = v
return m.out
