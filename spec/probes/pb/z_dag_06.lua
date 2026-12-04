
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.e:coalesce(p.c)
n[2] = n[1]:choose(p.y, p.x)
n[3] = p.b:not_()
n[4] = P:case{{n[3], p.x}, default = n[2]}
n[5] = n[1]:or_(n[3])
n[6] = P:case{{n[5], q2}, {n[1], q2}}
n[7] = p.y:eq(n[4])
n[8] = q2:eq(J3)
n[9] = p.y:eq(n[4])
n[10] = q:to_month()
n[11] = n[4]:coalesce(n[4], 0)
n[12] = P:case{{p.b, n[2]}, default = n[2]}
n[13] = n[5]:coalesce(p.b)
n[14] = n[6]:to_month()
n[15] = P:case{{n[13], n[14]}, {p.c, n[6]}}
n[16] = n[13]:choose(n[8], n[13])
n[17] = (p.y + n[4])
n[18] = (n[11] - p.y)
n[19] = P:case{{n[16], n[15]}, {n[8], n[15]}}
n[20] = n[8]:choose(n[16], n[5])
n[21] = n[20]:and_(n[20])
n[22] = n[19]:to_month()
n[23] = n[20]:choose(n[18], n[11])
n[24] = (n[18] * 2)
n[25] = n[16]:not_()
n[26] = n[25]:choose(n[25], n[21])
n[27] = P:case{{n[20], n[26]}, {n[26], n[16]}}
n[28] = n[25]:coalesce(n[26])
n[29] = n[14]:coalesce(n[15], D0)
n[30] = n[28]:or_(n[26])
n[31] = (n[23] + 1)
n[32] = n[29]:coalesce(n[29], D0)
n[33] = p.c:coalesce(n[28])
n[34] = (p.y * 2)
n[35] = p.e:coalesce(n[30])
n[36] = (n[34] - n[24])
n[37] = P:case{{n[28], n[32]}, {n[30], n[19]}}
n[38] = n[36]:coalesce(n[31], 0)
n[39] = n[37]:coalesce(n[37], D0)
n[40] = n[39]:coalesce(n[32], D0)
n[41] = P:case{{n[35], n[39]}, {n[30], n[22]}}
n[42] = P:case{{n[35], n[35]}, {n[33], n[7]}, default = n[28]}
n[43] = (n[38] - 1)
n[44] = n[8]:coalesce(n[33])
n[45] = n[28]:not_()
n[46] = n[36]:eq(n[38])
n[47] = (n[43] + n[43])
n[48] = n[46]:choose(n[41], q)
n[49] = n[47]:gt(0)
n[50] = n[40]:to_month()
n[51] = n[33]:choose(n[48], n[48])
n[52] = n[49]:and_(n[42])
n[53] = n[46]:choose(n[31], n[43])
n[54] = (n[47] * 2)
n[55] = n[39]:to_month()
n[56] = (n[4] - 3)
out.o1 = n[52]
out.o2 = n[56]
out.o3 = n[55]
out.o4 = n[16]
return out
