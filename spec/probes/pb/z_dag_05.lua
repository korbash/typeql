
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = 0},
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
n[1] = p.e:choose(p.e, p.c)
n[2] = p.b:coalesce(p.b)
n[3] = p.y:eq(p.x)
n[4] = q2:coalesce(q2, D0)
n[5] = q2:to_month()
n[6] = n[3]:not_()
n[7] = n[6]:choose(n[3], n[3])
n[8] = p.c:choose(n[5], n[5])
n[9] = p.e:eq(n[7])
n[10] = n[3]:and_(n[6])
n[11] = (p.x + p.y)
n[12] = n[10]:eq(n[9])
n[13] = (p.x * 3)
n[14] = P:case{{n[12], n[13]}, default = p.y}
n[15] = n[14]:eq(n[13])
n[16] = n[15]:and_(n[9])
n[17] = (n[13] + n[14])
n[18] = (n[14] - 2)
n[19] = (n[18] - 2)
n[20] = n[12]:coalesce(n[15])
n[21] = (n[14] + n[19])
n[22] = n[2]:choose(n[7], n[16])
n[23] = n[20]:coalesce(n[16])
n[24] = n[20]:not_()
n[25] = (n[14] + n[17])
n[26] = n[22]:choose(n[25], n[25])
n[27] = (n[19] * 2)
n[28] = n[24]:eq(n[1])
n[29] = q2:eq(J3)
n[30] = n[23]:choose(n[27], n[21])
n[31] = (n[14] - n[30])
n[32] = n[6]:choose(n[4], q)
n[33] = n[28]:choose(n[29], n[24])
n[34] = n[32]:eq(J2)
n[35] = (n[19] * 2)
n[36] = q2:coalesce(n[8], D0)
n[37] = p.x:gt(4)
n[38] = n[24]:coalesce(n[6])
n[39] = n[7]:coalesce(n[29])
n[40] = n[32]:to_month()
n[41] = n[29]:choose(n[36], q2)
n[42] = n[26]:coalesce(n[31], 0)
n[43] = n[29]:choose(n[41], n[32])
n[44] = n[41]:eq(J2)
n[45] = P:case{{n[44], n[40]}, {n[37], n[41]}}
n[46] = n[36]:to_month()
n[47] = n[44]:and_(n[44])
n[48] = P:case{{n[33], n[39]}, {n[37], n[47]}}
out.o1 = n[48]
out.o2 = n[42]
out.o3 = n[46]
out.o4 = n[34]
return out
