
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.e:coalesce(p.b)
n[2] = n[1]:choose(p.c, p.c)
n[3] = (p.x + 3)
n[4] = p.e:choose(n[2], p.c)
n[5] = n[1]:choose(q, q2)
n[6] = q2:coalesce(n[5], D0)
n[7] = n[4]:choose(n[2], n[1])
n[8] = (p.x * 3)
n[9] = q2:to_month()
n[10] = (n[8] + 2)
n[11] = p.b:coalesce(n[4])
n[12] = (n[8] - p.x)
n[13] = p.e:not_()
n[14] = q:to_month()
n[15] = n[8]:gt(2)
n[16] = n[9]:to_month()
n[17] = n[10]:coalesce(n[12], 0)
n[18] = n[16]:to_month()
n[19] = P:case{{n[15], n[13]}, {n[13], n[15]}}
n[20] = p.x:coalesce(n[3], 0)
n[21] = n[19]:coalesce(n[15])
n[22] = n[15]:or_(n[13])
n[23] = n[22]:choose(n[15], n[11])
n[24] = P:case{{n[23], n[6]}, {n[7], n[18]}}
n[25] = n[21]:or_(n[15])
n[26] = p.e:choose(n[17], n[10])
n[27] = n[8]:gt(3)
n[28] = P:case{{n[19], n[24]}, {n[27], n[24]}}
n[29] = (n[20] + n[20])
n[30] = P:case{{n[22], n[28]}, {n[25], n[16]}}
n[31] = (n[10] * 3)
n[32] = n[27]:not_()
n[33] = n[27]:and_(n[22])
n[34] = (n[17] + n[26])
n[35] = p.c:coalesce(n[13])
n[36] = n[32]:eq(n[32])
n[37] = n[27]:eq(n[35])
n[38] = n[25]:eq(n[37])
n[39] = n[33]:and_(n[21])
n[40] = n[39]:choose(n[38], n[33])
n[41] = n[40]:choose(n[40], n[40])
n[42] = n[37]:choose(q2, n[30])
n[43] = (n[31] - 1)
n[44] = n[41]:or_(n[22])
n[45] = P:case{{n[44], n[42]}, {n[44], n[18]}}
n[46] = P:case{{p.b, p.c}, {n[41], n[27]}, default = p.c}
n[47] = n[45]:eq(J3)
n[48] = n[45]:eq(J2)
n[49] = n[43]:coalesce(n[43], 0)
n[50] = n[35]:choose(n[17], n[26])
n[51] = (n[43] - 1)
n[52] = n[51]:gt(3)
n[53] = n[47]:choose(n[44], n[52])
n[54] = n[51]:eq(n[50])
n[55] = n[4]:eq(n[47])
n[56] = n[28]:coalesce(n[45], D0)
local o = m.view(P:filter(n[19]))
o.o1 = n[55]
o.o2 = n[51]
o.o3 = n[56]
o.o4 = n[41]
return o
