
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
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
n[1] = p.b:coalesce(p.c)
n[2] = p.x:gt(0)
n[3] = q2:to_month()
n[4] = n[2]:not_()
n[5] = P:case{{p.c, p.x}, default = p.x}
n[6] = n[4]:eq(n[4])
n[7] = P:case{{p.c, n[1]}, {n[6], p.e}, default = n[2]}
n[8] = P:case{{n[1], n[6]}, {n[1], n[7]}, default = n[4]}
n[9] = P:case{{n[8], n[1]}, {n[2], n[8]}}
n[10] = (n[5] * 3)
n[11] = n[9]:and_(n[7])
n[12] = q:eq(J2)
n[13] = P:case{{n[4], q2}, {n[11], q2}}
n[14] = n[8]:or_(n[11])
n[15] = n[3]:eq(J2)
n[16] = (n[10] + 1)
n[17] = (n[10] * 3)
n[18] = (n[16] * 2)
n[19] = (n[10] * 3)
n[20] = (n[16] - n[16])
n[21] = n[15]:choose(n[13], n[13])
n[22] = (n[16] + n[20])
n[23] = n[20]:gt(3)
n[24] = P:case{{n[23], n[21]}, {n[9], n[21]}}
n[25] = n[3]:to_month()
n[26] = P:case{{n[23], n[25]}, {p.c, n[25]}}
n[27] = n[16]:coalesce(n[18], 0)
n[28] = n[9]:choose(n[18], n[18])
n[29] = n[22]:gt(3)
n[30] = n[14]:eq(n[12])
n[31] = n[26]:to_month()
n[32] = n[23]:and_(n[30])
n[33] = P:case{{n[30], n[28]}, default = n[28]}
n[34] = P:case{{n[32], n[26]}, {n[32], n[31]}}
n[35] = n[26]:eq(J3)
n[36] = n[35]:coalesce(n[32])
n[37] = n[28]:eq(n[28])
n[38] = n[33]:gt(2)
n[39] = n[32]:choose(n[34], n[31])
n[40] = n[8]:eq(n[38])
n[41] = n[37]:and_(n[37])
n[42] = n[36]:or_(n[36])
n[43] = P:case{{n[36], n[39]}, {n[42], n[24]}}
n[44] = n[27]:eq(n[28])
n[45] = P:case{{n[42], n[22]}, default = n[20]}
n[46] = n[44]:eq(n[44])
n[47] = n[43]:coalesce(n[43], D0)
n[48] = p.b:choose(n[28], n[16])
out.o1 = n[46]
out.o2 = n[48]
out.o3 = n[47]
out.o4 = n[42]
return out
