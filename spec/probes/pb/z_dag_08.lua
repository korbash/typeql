
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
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
n[1] = p.c:not_()
n[2] = q2:coalesce(q2, D0)
n[3] = p.c:choose(n[2], n[2])
n[4] = p.c:not_()
n[5] = n[3]:coalesce(n[3], D0)
n[6] = n[4]:not_()
n[7] = n[3]:coalesce(q2, D0)
n[8] = n[6]:or_(n[6])
n[9] = n[6]:choose(n[7], n[7])
n[10] = n[9]:to_month()
n[11] = P:case{{p.b, p.y}, default = p.x}
n[12] = p.e:not_()
n[13] = n[8]:eq(n[8])
n[14] = (p.y + p.x)
n[15] = n[9]:to_month()
n[16] = n[13]:choose(n[12], n[13])
n[17] = n[9]:coalesce(n[10], D0)
n[18] = n[16]:eq(n[16])
n[19] = (n[11] * 3)
n[20] = P:case{{n[4], n[8]}, {p.c, n[18]}, default = p.b}
n[21] = n[16]:not_()
n[22] = n[18]:choose(p.x, n[19])
n[23] = n[14]:eq(n[14])
n[24] = n[23]:choose(n[3], n[9])
n[25] = n[14]:coalesce(n[22], 0)
n[26] = n[19]:gt(-1)
n[27] = (n[14] + 1)
n[28] = n[9]:to_month()
n[29] = n[15]:eq(J1)
n[30] = (n[27] + n[25])
n[31] = n[29]:choose(n[29], n[21])
n[32] = (n[14] * 2)
n[33] = n[9]:to_month()
n[34] = n[31]:choose(n[30], n[32])
n[35] = n[33]:eq(J3)
n[36] = n[33]:eq(J1)
n[37] = n[36]:not_()
n[38] = n[24]:to_month()
n[39] = n[37]:and_(n[18])
n[40] = n[27]:gt(0)
local o = m.view(P:filter(n[12]))
o.o1 = n[40]
o.o2 = n[34]
o.o3 = n[38]
o.o4 = n[29]
return o
