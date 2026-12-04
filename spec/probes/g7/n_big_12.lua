
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.c, p.c}, {p.e, p.c}, default = p.c}
n[2] = n[1]:choose(p.x, p.y)
n[3] = n[1]:and_(n[1])
n[4] = n[2]:eq(p.y)
n[5] = n[3]:choose(q, q2)
n[6] = p.c:choose(p.b, n[3])
n[7] = n[5]:coalesce(q2, D0)
n[8] = n[7]:to_month()
n[9] = (n[2] - 1)
n[10] = (p.x * 3)
n[11] = (n[10] - 2)
n[12] = n[1]:choose(n[4], n[4])
n[13] = p.b:choose(q2, n[7])
n[14] = n[3]:not_()
n[15] = P:case{{n[3], n[8]}, {n[14], n[5]}}
n[16] = P:case{{n[6], n[14]}, {n[14], n[6]}}
n[17] = (n[2] + 2)
n[18] = n[8]:coalesce(n[13], D0)
n[19] = n[11]:gt(1)
n[20] = n[4]:not_()
n[21] = p.e:choose(n[19], n[16])
n[22] = n[2]:eq(n[10])
n[23] = n[22]:or_(p.c)
n[24] = n[20]:and_(p.b)
n[25] = n[24]:choose(n[17], n[11])
n[26] = n[23]:choose(p.b, n[22])
n[27] = n[24]:not_()
n[28] = (n[11] + 2)
n[29] = (n[17] * 3)
n[30] = n[21]:or_(n[27])
n[31] = n[27]:not_()
n[32] = n[29]:eq(n[29])
n[33] = (n[11] - n[17])
n[34] = n[15]:eq(J1)
n[35] = n[34]:not_()
n[36] = P:case{{n[31], n[33]}, default = n[33]}
n[37] = n[4]:or_(n[35])
n[38] = n[28]:gt(3)
n[39] = (n[29] - n[25])
n[40] = P:case{{n[38], n[13]}, {n[34], n[8]}}
out.o1 = n[38]
out.o2 = n[39]
out.o3 = n[40]
out.o4 = n[31]
return out
