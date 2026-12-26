
local m = tq.use("probe_tv17").build()
local r = m.row
local v = r.b
local k = r.id.key[1]
for i = 1, 64 do
  v = v:and_(r.c:or_(v))
  k = m.rows:case{{v, k}}
end
m.out.lx = r.id.key[1]:inverse(k):with_namespace(m.s).x
return m.out
