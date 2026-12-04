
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
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.c, q}, {p.e, q2}}
n[2] = p.b:choose(q, q2)
n[3] = p.c:not_()
n[4] = (p.x - 1)
n[5] = (n[4] - 2)
n[6] = q:to_month()
n[7] = p.e:and_(p.e)
n[8] = n[1]:coalesce(n[6], D0)
n[9] = p.b:choose(n[3], n[7])
n[10] = p.x:coalesce(n[5], 0)
n[11] = p.y:eq(n[10])
n[12] = (p.y * 2)
n[13] = n[11]:not_()
n[14] = n[8]:to_month()
n[15] = n[3]:not_()
n[16] = P:case{{n[15], n[8]}, {n[15], n[8]}}
n[17] = n[15]:choose(p.x, n[4])
n[18] = P:case{{n[9], n[7]}, {n[11], n[15]}, default = p.e}
n[19] = P:case{{n[13], n[15]}, {n[13], n[18]}, default = p.b}
n[20] = P:case{{n[13], n[6]}, {n[15], n[16]}}
n[21] = n[13]:coalesce(n[15])
n[22] = n[6]:to_month()
n[23] = n[21]:eq(n[15])
n[24] = P:case{{n[18], n[12]}, default = n[10]}
n[25] = P:case{{n[11], n[6]}, {n[23], n[14]}}
n[26] = (n[24] + 3)
n[27] = n[6]:eq(J1)
n[28] = n[27]:choose(n[27], n[19])
n[29] = n[28]:eq(n[28])
n[30] = (p.y - 1)
n[31] = n[25]:coalesce(n[25], D0)
n[32] = n[27]:not_()
n[33] = (n[30] * 2)
n[34] = n[23]:coalesce(n[18])
n[35] = P:case{{p.b, n[27]}, {n[29], n[34]}, default = n[34]}
n[36] = n[35]:eq(n[35])
n[37] = P:case{{n[9], n[34]}, {n[34], n[34]}, default = n[29]}
n[38] = (n[24] + 2)
n[39] = P:case{{n[13], n[25]}, {n[36], n[25]}}
n[40] = n[36]:not_()
n[41] = n[35]:not_()
n[42] = n[4]:gt(3)
n[43] = n[42]:not_()
n[44] = n[33]:gt(0)
n[45] = n[43]:coalesce(n[44])
n[46] = n[31]:to_month()
n[47] = (n[33] + 3)
n[48] = n[41]:choose(n[44], n[37])
out.o1 = n[48]
out.o2 = n[47]
out.o3 = n[46]
out.o4 = n[43]
return out
