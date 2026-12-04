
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
n[1] = p.b:eq(p.b)
n[2] = n[1]:coalesce(n[1])
n[3] = q:coalesce(q2, D0)
n[4] = q:coalesce(q, D0)
n[5] = n[2]:choose(p.x, p.y)
n[6] = p.y:eq(p.x)
n[7] = n[1]:choose(n[6], p.c)
n[8] = P:case{{n[7], n[4]}, {p.e, n[3]}}
n[9] = (p.x * 3)
n[10] = n[7]:and_(n[6])
n[11] = P:case{{n[7], n[8]}, {n[7], n[4]}}
n[12] = n[7]:and_(n[10])
n[13] = p.x:coalesce(n[5], 0)
n[14] = P:case{{n[7], n[6]}, {n[7], n[2]}}
n[15] = p.y:coalesce(p.x, 0)
n[16] = n[13]:gt(2)
n[17] = n[13]:gt(2)
n[18] = q:eq(J2)
n[19] = n[4]:coalesce(n[11], D0)
n[20] = n[16]:eq(n[12])
n[21] = P:case{{n[6], n[5]}, default = n[13]}
n[22] = n[15]:gt(4)
n[23] = p.x:gt(1)
n[24] = (n[21] + n[13])
n[25] = n[15]:coalesce(n[24], 0)
n[26] = n[4]:to_month()
n[27] = n[23]:eq(n[23])
n[28] = P:case{{n[23], n[24]}, default = p.y}
n[29] = (n[24] + n[25])
n[30] = n[27]:choose(n[4], n[19])
n[31] = P:case{{n[22], n[28]}, default = n[28]}
n[32] = n[17]:not_()
n[33] = n[30]:eq(J1)
n[34] = n[18]:choose(n[13], n[24])
n[35] = (n[29] - p.x)
n[36] = (p.y - 2)
n[37] = n[36]:eq(n[36])
n[38] = n[37]:coalesce(p.c)
n[39] = n[4]:eq(J1)
n[40] = n[28]:gt(0)
n[41] = n[4]:coalesce(n[11], D0)
n[42] = n[40]:or_(n[38])
n[43] = n[20]:or_(n[37])
n[44] = n[15]:gt(1)
n[45] = n[44]:choose(n[41], n[41])
n[46] = P:case{{n[43], n[18]}, {n[44], n[43]}}
n[47] = (n[36] * 3)
n[48] = (n[31] + n[47])
n[49] = n[4]:coalesce(n[8], D0)
n[50] = n[44]:eq(n[40])
n[51] = n[40]:or_(n[18])
n[52] = n[50]:or_(n[51])
n[53] = P:case{{p.e, n[43]}, {n[51], n[50]}, default = n[44]}
n[54] = n[52]:and_(n[46])
n[55] = n[26]:eq(J2)
n[56] = n[37]:or_(n[55])
n[57] = P:case{{n[55], n[19]}, {n[39], n[26]}}
n[58] = n[40]:eq(n[56])
n[59] = P:case{{p.c, n[3]}, {n[58], n[49]}}
n[60] = n[52]:choose(n[56], n[54])
n[61] = P:case{{n[60], n[60]}, {n[60], n[55]}}
n[62] = n[48]:eq(n[48])
n[63] = P:case{{n[62], n[11]}, {n[58], n[49]}}
n[64] = n[60]:choose(n[63], n[63])
out.o1 = n[62]
out.o2 = n[48]
out.o3 = n[64]
out.o4 = n[55]
return out
