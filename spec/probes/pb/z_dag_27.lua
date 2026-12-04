
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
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
n[1] = q2:coalesce(q, D0)
n[2] = P:case{{p.b, q2}, {p.e, q2}}
n[3] = p.x:coalesce(p.y, 0)
n[4] = p.c:and_(p.b)
n[5] = p.c:or_(n[4])
n[6] = P:case{{n[5], p.e}, {n[4], p.b}}
n[7] = n[5]:choose(n[1], n[1])
n[8] = n[7]:coalesce(n[1], D0)
n[9] = q2:coalesce(n[1], D0)
n[10] = n[6]:coalesce(n[4])
n[11] = p.c:choose(p.y, p.y)
n[12] = P:case{{p.e, n[8]}, {n[5], n[9]}}
n[13] = P:case{{p.e, n[6]}, {n[5], n[6]}, default = n[10]}
n[14] = n[13]:choose(n[7], n[12])
n[15] = n[13]:choose(n[6], p.e)
n[16] = n[1]:to_month()
n[17] = n[13]:choose(n[8], n[8])
n[18] = (p.y * 3)
n[19] = P:case{{n[15], n[14]}, {n[15], n[2]}}
n[20] = P:case{{n[4], n[14]}, {n[13], n[19]}}
n[21] = p.b:choose(n[14], q)
n[22] = n[21]:eq(J3)
n[23] = p.x:eq(n[3])
n[24] = (n[3] - 3)
n[25] = n[21]:coalesce(n[17], D0)
n[26] = n[15]:choose(p.y, n[18])
n[27] = P:case{{n[4], n[24]}, default = p.y}
n[28] = n[8]:to_month()
n[29] = P:case{{n[6], p.y}, default = n[26]}
n[30] = P:case{{n[23], n[28]}, {n[23], n[17]}}
n[31] = P:case{{n[23], n[28]}, {n[10], n[28]}}
n[32] = (n[27] * 2)
n[33] = n[13]:choose(n[30], n[21])
n[34] = (p.y + n[29])
n[35] = (n[27] + n[24])
n[36] = n[6]:not_()
n[37] = n[13]:coalesce(n[36])
n[38] = P:case{{n[37], n[13]}, {n[5], n[36]}, default = p.e}
n[39] = n[35]:eq(n[35])
n[40] = (n[32] * 3)
n[41] = n[39]:choose(n[39], n[23])
n[42] = n[33]:eq(J3)
n[43] = n[39]:not_()
n[44] = P:case{{n[43], n[21]}, {n[42], n[33]}}
n[45] = n[15]:not_()
n[46] = n[23]:not_()
n[47] = P:case{{n[46], n[22]}, {n[46], n[45]}}
n[48] = n[27]:coalesce(n[32], 0)
n[49] = n[47]:or_(n[42])
n[50] = n[15]:coalesce(n[49])
n[51] = P:case{{n[50], n[35]}, default = n[32]}
n[52] = n[15]:coalesce(n[50])
n[53] = n[23]:or_(p.c)
n[54] = P:case{{n[49], n[53]}, {n[53], n[53]}, default = n[47]}
n[55] = P:case{{n[10], n[47]}, {n[54], n[53]}, default = n[49]}
n[56] = (n[35] + n[40])
n[57] = n[49]:or_(n[55])
n[58] = n[48]:coalesce(n[48], 0)
n[59] = P:case{{n[57], n[33]}, {n[55], n[12]}}
n[60] = n[55]:and_(n[50])
n[61] = n[48]:eq(n[58])
n[62] = (n[40] * 3)
n[63] = n[61]:choose(n[60], n[61])
n[64] = n[20]:coalesce(n[59], D0)
out.o1 = n[63]
out.o2 = n[62]
out.o3 = n[64]
out.o4 = n[4]
return out
