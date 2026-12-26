
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q2:coalesce(q, D0)
n[2] = p.y:eq(p.y)
n[3] = p.b:coalesce(n[2])
n[4] = p.b:choose(q2, q2)
n[5] = n[4]:coalesce(q, D0)
n[6] = n[2]:and_(p.b)
n[7] = n[6]:and_(n[2])
n[8] = P:case{{p.e, n[5]}, {p.b, n[4]}}
n[9] = P:case{{n[7], q2}, {n[7], q}}
n[10] = p.y:eq(p.y)
n[11] = P:case{{n[7], q}, {p.e, q2}}
n[12] = n[2]:not_()
n[13] = n[11]:to_month()
n[14] = p.y:lag{order_by = p.id.key[1]}
n[15] = p.y:gt(3)
n[16] = p.y:eq(p.y)
n[17] = n[16]:and_(p.e)
n[18] = P:case{{p.e, n[10]}, {n[10], n[16]}}
n[19] = P:case{{n[18], n[5]}, {p.b, n[8]}}
n[20] = n[14]:coalesce(p.y, 0)
n[21] = p.y:gt(2)
n[22] = n[20]:lag{order_by = p.id.key[1]}
n[23] = n[14]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[24] = n[20]:eq(n[20])
n[25] = n[3]:choose(n[8], n[19])
n[26] = n[7]:and_(n[16])
n[27] = n[26]:eq(n[21])
n[28] = P:case{{n[26], n[11]}}:max{by = p.g}:at(p.g)
n[29] = p.y:gt(-1)
n[30] = n[18]:choose(n[24], p.c)
n[31] = P:case{{n[30], n[6]}, {n[16], n[24]}}
n[32] = p.x:eq(p.y)
n[33] = n[32]:coalesce(p.e)
n[34] = n[27]:or_(p.c)
n[35] = P:case{{n[34], n[28]}, {n[34], n[19]}}
n[36] = n[28]:eq(J2)
n[37] = n[36]:not_()
n[38] = n[2]:choose(n[35], n[25])
n[39] = (p.x - n[23])
n[40] = P:case{{n[16], n[13]}}:max{by = p.g}:at(p.g)
n[41] = n[22]:eq(n[23])
n[42] = n[34]:eq(n[36])
n[43] = n[42]:eq(n[42])
n[44] = P:case{{n[43], n[43]}, {n[42], n[16]}}
local o = m.view(P:filter(n[44]))
o.o1 = n[44]
o.o2 = n[39]
o.o3 = n[40]
o.o4 = n[17]
return o
