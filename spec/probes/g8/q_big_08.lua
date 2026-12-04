
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = (p.x * 3)
n[2] = p.c:choose(n[1], p.y)
n[3] = q:coalesce(q, D0)
n[4] = p.b:choose(q2, q2)
n[5] = p.e:coalesce(p.c)
n[6] = n[4]:to_month()
n[7] = (n[2] - 1)
n[8] = n[6]:to_month()
n[9] = p.c:choose(n[8], n[6])
n[10] = q2:to_month()
n[11] = p.c:and_(p.b)
n[12] = P:case{{n[11], n[11]}, {n[5], n[11]}, default = n[11]}
n[13] = (n[2] - 2)
n[14] = n[5]:choose(n[8], n[3])
n[15] = n[11]:choose(n[8], q2)
n[16] = p.e:eq(p.e)
n[17] = n[11]:choose(n[11], n[12])
n[18] = n[12]:coalesce(n[17])
n[19] = n[12]:choose(n[12], n[16])
n[20] = (n[13] * 2)
n[21] = n[18]:and_(n[11])
n[22] = P:case{{n[18], n[20]}, default = n[7]}
n[23] = P:case{{n[12], n[7]}, default = n[7]}
n[24] = n[17]:and_(n[19])
n[25] = n[24]:eq(n[18])
n[26] = n[21]:coalesce(n[25])
n[27] = n[15]:to_month()
n[28] = n[26]:not_()
n[29] = n[28]:coalesce(n[28])
n[30] = n[7]:eq(n[23])
n[31] = n[30]:choose(n[3], n[8])
n[32] = n[25]:choose(n[23], n[20])
n[33] = P:case{{n[25], n[31]}, {n[30], n[14]}}
n[34] = (n[23] + n[32])
n[35] = P:case{{n[29], n[16]}, {n[12], n[26]}}
n[36] = n[30]:choose(n[6], n[6])
n[37] = n[35]:eq(n[28])
n[38] = n[31]:coalesce(n[31], D0)
n[39] = n[26]:or_(n[24])
n[40] = n[37]:eq(n[21])
out.o1 = n[40]
out.o2 = n[34]
out.o3 = n[38]
out.o4 = n[16]
return out
