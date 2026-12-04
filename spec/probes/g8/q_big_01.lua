
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:choose(q2, q)
n[2] = p.y:coalesce(p.y, 0)
n[3] = p.c:eq(p.b)
n[4] = q2:eq(J3)
n[5] = (n[2] + n[2])
n[6] = (n[5] - p.x)
n[7] = n[5]:eq(p.y)
n[8] = q2:coalesce(q2, D0)
n[9] = P:case{{p.c, q2}, {n[3], q2}}
n[10] = (n[5] - 1)
n[11] = n[4]:choose(p.y, n[2])
n[12] = p.c:choose(n[2], p.x)
n[13] = q:coalesce(n[8], D0)
n[14] = p.e:and_(n[3])
n[15] = (n[6] * 2)
n[16] = n[12]:eq(n[11])
n[17] = n[10]:eq(n[15])
n[18] = (n[12] * 3)
n[19] = n[18]:coalesce(n[18], 0)
n[20] = n[13]:coalesce(n[1], D0)
n[21] = n[11]:coalesce(n[19], 0)
n[22] = (n[19] + 1)
n[23] = n[21]:eq(n[15])
n[24] = n[23]:or_(n[17])
n[25] = n[8]:eq(J2)
n[26] = n[25]:not_()
n[27] = n[24]:coalesce(n[17])
n[28] = n[27]:coalesce(n[25])
n[29] = q2:to_month()
n[30] = n[24]:coalesce(n[28])
n[31] = (n[10] + n[21])
n[32] = n[28]:choose(n[29], n[20])
n[33] = n[30]:and_(n[30])
n[34] = (n[21] * 3)
n[35] = n[33]:or_(n[25])
n[36] = (n[31] - 2)
n[37] = n[32]:to_month()
n[38] = (n[36] + 3)
n[39] = n[8]:to_month()
n[40] = P:case{{n[27], n[1]}, {n[30], n[1]}}
n[41] = n[30]:or_(n[30])
n[42] = (n[38] - n[21])
n[43] = n[13]:coalesce(n[20], D0)
n[44] = p.b:coalesce(n[41])
n[45] = n[40]:coalesce(n[40], D0)
n[46] = n[42]:eq(n[31])
n[47] = n[42]:eq(n[36])
n[48] = n[37]:to_month()
local o = m.view(P:filter(n[47]))
o.o1 = n[47]
o.o2 = n[42]
o.o3 = n[48]
o.o4 = n[33]
return o
