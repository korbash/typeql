
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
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
n[1] = p.c:choose(q, q2)
n[2] = P:case{{p.b, p.y}, default = p.x}
n[3] = p.c:choose(q, q2)
n[4] = P:case{{p.e, p.y}, default = p.x}
n[5] = P:case{{p.c, n[3]}, {p.b, q2}}
n[6] = p.c:coalesce(p.e)
n[7] = p.e:and_(n[6])
n[8] = (n[2] - 2)
n[9] = n[5]:to_month()
n[10] = n[7]:choose(n[1], n[3])
n[11] = n[6]:choose(p.x, n[2])
n[12] = n[6]:choose(n[6], n[7])
n[13] = p.e:choose(n[6], n[6])
n[14] = (n[2] - p.y)
n[15] = n[7]:or_(n[13])
n[16] = n[13]:choose(n[1], n[1])
n[17] = n[15]:choose(p.y, p.y)
n[18] = (n[11] - n[17])
n[19] = q2:eq(J1)
n[20] = n[16]:coalesce(n[5], D0)
n[21] = n[19]:coalesce(n[19])
n[22] = (n[17] + 3)
n[23] = n[18]:gt(-2)
n[24] = n[15]:choose(n[16], n[16])
n[25] = n[19]:choose(n[16], n[20])
n[26] = n[25]:eq(J3)
n[27] = n[26]:and_(p.c)
n[28] = n[27]:or_(n[21])
n[29] = P:case{{n[27], n[28]}, {n[7], n[6]}, default = n[19]}
n[30] = n[23]:choose(n[23], n[28])
n[31] = n[13]:choose(n[9], n[10])
n[32] = n[26]:eq(n[26])
n[33] = n[28]:choose(n[2], n[17])
n[34] = n[33]:coalesce(n[17], 0)
n[35] = n[31]:eq(J3)
n[36] = n[29]:eq(n[32])
n[37] = n[28]:choose(n[25], n[25])
n[38] = (n[11] + 2)
n[39] = n[36]:and_(n[15])
n[40] = n[39]:eq(n[30])
out.o1 = n[40]
out.o2 = n[38]
out.o3 = n[37]
out.o4 = n[27]
return out
