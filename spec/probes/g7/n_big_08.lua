
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.c, p.e}, {p.b, p.e}, default = p.c}
n[2] = p.x:gt(0)
n[3] = p.b:coalesce(n[1])
n[4] = p.e:not_()
n[5] = n[1]:not_()
n[6] = P:case{{n[5], q2}, {p.c, q}}
n[7] = p.e:and_(n[5])
n[8] = n[6]:to_month()
n[9] = P:case{{n[4], n[8]}, {n[2], n[8]}}
n[10] = P:case{{n[5], n[9]}, {n[3], q}}
n[11] = p.x:eq(p.x)
n[12] = n[5]:choose(p.y, p.y)
n[13] = n[10]:to_month()
n[14] = n[12]:eq(p.x)
n[15] = P:case{{n[3], n[5]}, {n[1], n[11]}, default = n[14]}
n[16] = n[14]:not_()
n[17] = P:case{{n[5], n[10]}, {n[11], n[13]}}
n[18] = n[16]:and_(n[16])
n[19] = (p.x * 2)
n[20] = n[18]:or_(n[18])
n[21] = n[14]:choose(n[16], n[20])
n[22] = n[20]:eq(n[14])
n[23] = P:case{{n[22], n[13]}, {n[18], n[17]}}
n[24] = (n[19] + p.y)
n[25] = n[18]:choose(n[21], n[20])
n[26] = (n[19] + 3)
n[27] = n[21]:coalesce(n[25])
n[28] = n[9]:coalesce(n[23], D0)
n[29] = n[17]:coalesce(q, D0)
n[30] = n[26]:coalesce(n[26], 0)
n[31] = n[21]:coalesce(n[18])
n[32] = n[15]:or_(n[21])
n[33] = n[11]:or_(n[32])
n[34] = n[25]:eq(n[32])
n[35] = n[25]:and_(n[25])
n[36] = n[35]:coalesce(n[34])
n[37] = n[33]:and_(n[33])
n[38] = n[30]:gt(-2)
n[39] = n[38]:or_(n[37])
n[40] = n[30]:eq(n[12])
out.o1 = n[40]
out.o2 = n[30]
out.o3 = n[29]
out.o4 = n[39]
return out
