
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:choose(p.y, p.y)
n[2] = q:coalesce(q, D0)
n[3] = n[2]:to_month()
n[4] = p.c:or_(p.e)
n[5] = (p.y + 1)
n[6] = p.b:eq(p.e)
n[7] = q2:to_month()
n[8] = n[6]:choose(n[7], n[3])
n[9] = P:case{{n[6], n[8]}, {p.c, n[8]}}
n[10] = p.e:or_(n[6])
n[11] = n[9]:to_month()
n[12] = n[2]:to_month()
n[13] = n[5]:gt(2)
n[14] = P:case{{n[13], n[11]}, {n[10], n[11]}}
n[15] = p.e:choose(n[7], n[14])
n[16] = (n[5] + 2)
n[17] = p.e:not_()
n[18] = n[17]:and_(p.b)
n[19] = n[1]:gt(-1)
n[20] = n[16]:coalesce(p.y, 0)
n[21] = n[5]:eq(n[20])
n[22] = p.y:coalesce(p.y, 0)
n[23] = (n[1] * 2)
n[24] = q:eq(J2)
n[25] = n[24]:choose(n[20], p.y)
n[26] = n[6]:choose(n[17], n[21])
n[27] = n[19]:choose(n[12], n[8])
n[28] = n[22]:gt(1)
n[29] = n[27]:eq(J1)
n[30] = P:case{{n[29], n[29]}, {n[29], n[29]}, default = n[28]}
n[31] = (n[22] + n[22])
n[32] = n[30]:and_(n[17])
n[33] = n[15]:to_month()
n[34] = P:case{{n[29], n[24]}, {n[30], n[26]}}
n[35] = n[15]:coalesce(n[15], D0)
n[36] = p.c:not_()
n[37] = n[10]:choose(n[30], n[36])
n[38] = (n[31] - n[16])
n[39] = n[4]:choose(n[20], n[38])
n[40] = n[37]:or_(n[37])
n[41] = n[35]:to_month()
n[42] = P:case{{n[40], n[24]}, {n[40], n[40]}}
n[43] = (n[39] - n[22])
n[44] = n[1]:eq(n[43])
n[45] = n[44]:coalesce(n[44])
n[46] = n[44]:and_(n[37])
n[47] = (n[43] * 3)
n[48] = n[44]:choose(n[46], n[45])
n[49] = P:case{{n[46], n[44]}, {n[42], n[40]}, default = n[48]}
n[50] = n[4]:not_()
n[51] = P:case{{n[48], n[41]}, {n[46], n[33]}}
n[52] = n[39]:coalesce(n[25], 0)
n[53] = n[4]:eq(n[50])
n[54] = n[52]:eq(n[25])
n[55] = P:case{{n[21], n[11]}, {n[53], n[27]}}
n[56] = P:case{{n[54], n[51]}, {n[53], n[55]}}
n[57] = n[49]:not_()
n[58] = (n[38] - 1)
n[59] = P:case{{n[54], n[35]}, {n[40], n[56]}}
n[60] = n[58]:gt(3)
n[61] = n[52]:eq(n[58])
n[62] = n[61]:and_(n[54])
n[63] = n[56]:to_month()
n[64] = n[42]:or_(n[28])
local o = m.view(P:filter(n[13]))
o.o1 = n[64]
o.o2 = n[58]
o.o3 = n[63]
o.o4 = n[36]
return o
