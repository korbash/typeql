
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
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
n[1] = p.b:or_(p.c)
n[2] = p.c:and_(p.c)
n[3] = n[2]:choose(p.b, n[1])
n[4] = n[3]:choose(q, q)
n[5] = (p.y - 1)
n[6] = q2:to_month()
n[7] = (p.y * 3)
n[8] = (n[5] + p.x)
n[9] = p.x:eq(n[8])
n[10] = P:case{{n[9], n[8]}, default = n[8]}
n[11] = p.y:gt(3)
n[12] = q:coalesce(n[4], D0)
n[13] = n[11]:coalesce(n[11])
n[14] = P:case{{n[2], q}, {p.c, n[6]}}
n[15] = n[14]:to_month()
n[16] = P:case{{n[2], n[7]}, default = n[8]}
n[17] = n[1]:coalesce(n[9])
n[18] = n[16]:coalesce(n[16], 0)
n[19] = n[6]:coalesce(n[6], D0)
n[20] = n[19]:coalesce(n[4], D0)
n[21] = n[2]:coalesce(n[13])
n[22] = n[20]:to_month()
n[23] = P:case{{n[21], n[21]}, {n[21], n[1]}}
n[24] = n[21]:or_(n[21])
n[25] = n[11]:choose(n[16], n[7])
n[26] = n[9]:eq(n[9])
n[27] = n[26]:choose(n[18], n[7])
n[28] = p.b:choose(n[5], n[18])
n[29] = n[24]:or_(n[26])
n[30] = n[20]:to_month()
n[31] = n[15]:to_month()
n[32] = n[21]:coalesce(n[26])
n[33] = n[32]:not_()
n[34] = n[28]:eq(n[28])
n[35] = n[34]:choose(n[5], n[27])
n[36] = (n[25] - n[35])
n[37] = n[21]:or_(n[29])
n[38] = n[29]:not_()
n[39] = P:case{{n[38], n[31]}, {n[29], n[31]}}
n[40] = n[11]:and_(n[33])
n[41] = n[39]:to_month()
n[42] = P:case{{n[24], n[38]}, {n[40], n[3]}}
n[43] = n[28]:coalesce(n[36], 0)
n[44] = n[40]:choose(n[37], n[34])
n[45] = q:to_month()
n[46] = P:case{{p.b, n[25]}, default = n[28]}
n[47] = n[38]:not_()
n[48] = P:case{{n[38], n[14]}, {n[44], n[4]}}
out.o1 = n[47]
out.o2 = n[46]
out.o3 = n[48]
out.o4 = n[2]
return out
