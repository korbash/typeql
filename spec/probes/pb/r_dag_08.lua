
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:choose(q, q)
n[2] = P:case{{p.c, p.y}, default = p.x}
n[3] = p.b:choose(q, n[1])
n[4] = P:case{{p.c, p.b}, {p.b, p.b}}
n[5] = (p.x * 3)
n[6] = P:case{{n[4], n[1]}, {p.b, n[3]}}
n[7] = P:case{{n[4], n[5]}, default = p.y}
n[8] = P:case{{p.b, q}, {p.c, n[6]}}
n[9] = p.e:coalesce(p.b)
n[10] = (p.y * 2)
n[11] = n[3]:coalesce(n[8], D0)
n[12] = P:case{{p.e, n[3]}, {n[9], n[11]}}
n[13] = (p.x * 2)
n[14] = n[12]:to_month()
n[15] = n[11]:coalesce(n[14], D0)
n[16] = p.e:and_(p.c)
n[17] = n[4]:and_(n[9])
n[18] = n[17]:choose(p.y, n[13])
n[19] = P:case{{p.c, n[7]}, default = n[13]}
n[20] = n[17]:eq(n[4])
n[21] = n[1]:coalesce(n[6], D0)
n[22] = (n[2] + 1)
n[23] = p.e:choose(n[13], n[22])
n[24] = (n[23] * 2)
n[25] = n[20]:and_(n[20])
n[26] = n[11]:eq(J1)
n[27] = n[21]:eq(J2)
n[28] = n[20]:and_(n[27])
n[29] = n[24]:eq(n[23])
n[30] = n[21]:to_month()
n[31] = n[28]:coalesce(p.c)
n[32] = P:case{{p.e, n[29]}, {n[17], n[28]}, default = n[31]}
n[33] = n[29]:coalesce(n[27])
n[34] = n[32]:coalesce(n[33])
n[35] = n[14]:coalesce(n[14], D0)
n[36] = (n[24] - n[23])
n[37] = n[36]:eq(n[13])
n[38] = (n[18] + n[19])
n[39] = n[15]:coalesce(n[30], D0)
n[40] = n[23]:gt(1)
n[41] = p.e:choose(n[16], n[33])
n[42] = (n[38] * 2)
n[43] = P:case{{n[17], n[30]}, {n[34], n[21]}}
n[44] = P:case{{n[40], n[32]}, {n[32], n[41]}, default = n[34]}
n[45] = n[44]:not_()
n[46] = P:case{{n[34], p.x}, default = n[42]}
n[47] = n[4]:not_()
n[48] = n[24]:coalesce(n[24], 0)
n[49] = n[47]:or_(n[47])
n[50] = n[43]:eq(J2)
n[51] = n[50]:choose(n[36], n[38])
n[52] = n[43]:coalesce(n[39], D0)
out.o1 = n[50]
out.o2 = n[51]
out.o3 = n[52]
out.o4 = n[9]
return out
