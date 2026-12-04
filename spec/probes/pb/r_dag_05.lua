
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q2:to_month()
n[2] = p.x:coalesce(p.y, 0)
n[3] = p.c:choose(p.b, p.b)
n[4] = n[3]:and_(n[3])
n[5] = n[2]:eq(p.y)
n[6] = n[2]:coalesce(p.x, 0)
n[7] = p.y:coalesce(n[2], 0)
n[8] = n[1]:coalesce(q, D0)
n[9] = P:case{{p.e, p.c}, {n[4], n[3]}}
n[10] = n[9]:coalesce(n[9])
n[11] = P:case{{p.e, n[8]}, {n[9], q}}
n[12] = p.e:eq(n[10])
n[13] = p.x:eq(n[6])
n[14] = P:case{{n[9], p.x}, default = n[7]}
n[15] = n[8]:eq(J1)
n[16] = n[7]:eq(n[2])
n[17] = n[11]:coalesce(n[11], D0)
n[18] = n[13]:eq(p.e)
n[19] = n[10]:or_(n[15])
n[20] = n[14]:gt(0)
n[21] = q2:to_month()
n[22] = n[6]:eq(n[7])
n[23] = n[21]:to_month()
n[24] = n[8]:coalesce(q2, D0)
n[25] = (n[7] + p.x)
n[26] = n[25]:gt(1)
n[27] = n[22]:choose(n[26], n[20])
n[28] = P:case{{n[20], n[23]}, {n[26], n[1]}}
n[29] = n[27]:eq(n[26])
n[30] = n[21]:coalesce(n[28], D0)
n[31] = n[29]:choose(n[30], q)
n[32] = n[2]:eq(n[25])
n[33] = n[27]:or_(n[29])
n[34] = n[32]:and_(n[29])
n[35] = n[26]:and_(n[29])
n[36] = n[34]:choose(n[25], n[2])
n[37] = (n[36] + n[6])
n[38] = n[32]:choose(n[36], n[37])
n[39] = P:case{{n[29], n[14]}, default = n[37]}
n[40] = n[39]:eq(n[39])
out.o1 = n[40]
out.o2 = n[39]
out.o3 = n[31]
out.o4 = n[12]
return out
