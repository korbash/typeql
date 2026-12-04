
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.c, p.c}, {p.b, p.b}, default = p.e}
n[2] = n[1]:eq(p.e)
n[3] = q:coalesce(q, D0)
n[4] = (p.x * 2)
n[5] = P:case{{p.e, p.b}, {n[2], n[2]}, default = p.c}
n[6] = n[4]:gt(0)
n[7] = p.y:eq(p.x)
n[8] = (n[4] + p.y)
n[9] = n[2]:or_(n[2])
n[10] = P:case{{n[9], n[1]}, {p.b, n[2]}}
n[11] = p.x:coalesce(p.y, 0)
n[12] = n[11]:eq(n[4])
n[13] = (n[8] * 2)
n[14] = n[10]:coalesce(n[12])
n[15] = P:case{{p.e, q}, {n[12], q}}
n[16] = n[5]:eq(n[10])
n[17] = n[4]:coalesce(n[13], 0)
n[18] = n[15]:coalesce(n[15], D0)
n[19] = (n[4] + 2)
n[20] = n[5]:coalesce(n[16])
n[21] = n[14]:choose(n[17], n[19])
n[22] = p.c:coalesce(n[14])
n[23] = n[15]:to_month()
n[24] = n[14]:or_(n[22])
n[25] = P:case{{n[10], n[19]}, default = n[17]}
n[26] = P:case{{n[24], n[18]}, {n[16], n[18]}}
n[27] = p.x:gt(2)
n[28] = P:case{{n[24], n[23]}, {n[22], n[26]}}
n[29] = n[23]:eq(J3)
n[30] = n[29]:and_(n[29])
n[31] = P:case{{n[10], n[11]}, default = n[19]}
n[32] = n[24]:choose(n[31], n[31])
n[33] = n[31]:coalesce(n[19], 0)
n[34] = n[10]:coalesce(n[7])
n[35] = n[22]:and_(n[34])
n[36] = n[29]:choose(n[18], n[28])
n[37] = n[35]:choose(n[27], n[20])
n[38] = n[35]:or_(n[27])
n[39] = (n[33] - n[19])
n[40] = n[29]:eq(n[30])
n[41] = P:case{{n[14], n[36]}, {n[30], n[28]}}
n[42] = P:case{{n[35], n[41]}, {n[40], q}}
n[43] = (n[32] * 2)
n[44] = (n[43] * 2)
n[45] = n[39]:gt(3)
n[46] = n[42]:to_month()
n[47] = P:case{{n[40], n[42]}, {n[35], n[41]}}
n[48] = n[34]:choose(n[37], n[45])
n[49] = n[48]:choose(n[17], n[33])
n[50] = (n[44] - 3)
n[51] = P:case{{n[48], n[47]}, {n[45], n[23]}}
n[52] = n[49]:eq(n[43])
n[53] = P:case{{n[48], n[40]}, {n[52], n[52]}}
n[54] = n[47]:coalesce(n[36], D0)
n[55] = P:case{{n[53], p.y}, default = n[39]}
n[56] = n[43]:eq(n[50])
n[57] = n[49]:gt(-2)
n[58] = n[57]:not_()
n[59] = n[57]:choose(n[58], n[40])
n[60] = P:case{{n[58], n[41]}, {n[58], n[23]}}
out.o1 = n[59]
out.o2 = n[55]
out.o3 = n[60]
out.o4 = n[40]
return out
