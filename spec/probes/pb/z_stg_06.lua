
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:choose(p.b, p.c)
n[2] = n[1]:coalesce(n[1])
n[3] = p.b:or_(n[1])
n[4] = q2:to_month()
n[5] = q2:to_month()
n[6] = (p.y - 3)
n[7] = (n[6] + p.x)
n[8] = p.x:gt(-2)
n[9] = n[2]:and_(p.c)
n[10] = P:case{{n[9], p.e}, {n[9], n[9]}, default = n[1]}
n[11] = n[5]:eq(J1)
n[12] = q2:coalesce(n[5], D0)
n[13] = n[8]:choose(p.y, n[7])
n[14] = n[3]:and_(n[11])
n[15] = n[12]:to_month()
n[16] = n[7]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[17] = P:case{{n[10], q}, {n[14], n[15]}}
n[18] = n[14]:and_(n[11])
n[19] = P:case{{p.e, n[14]}, {n[14], n[10]}, default = n[18]}
n[20] = P:case{{n[9], n[7]}, default = n[16]}
n[21] = n[20]:lag{order_by = p.id.key[1]}
n[22] = n[17]:coalesce(n[17], D0)
n[23] = n[13]:coalesce(n[21], 0)
n[24] = n[6]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[25] = n[21]:lag{order_by = p.id.key[1]}
n[26] = n[12]:eq(J1)
n[27] = n[22]:coalesce(n[22], D0)
n[28] = n[8]:choose(n[2], n[14])
n[29] = P:case{{p.b, n[17]}, {n[28], n[17]}}
n[30] = (n[24] + 1)
n[31] = n[26]:and_(n[19])
n[32] = n[3]:choose(n[30], n[30])
n[33] = n[10]:coalesce(n[14])
n[34] = n[28]:not_()
n[35] = n[27]:eq(J3)
n[36] = P:case{{n[33], n[29]}, {n[35], n[12]}}
out.o1 = n[35]
out.o2 = n[32]
out.o3 = n[36]
out.o4 = n[3]
return out
