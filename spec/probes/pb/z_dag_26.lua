
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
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
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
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
n[1] = (p.x + 1)
n[2] = P:case{{p.b, p.c}, {p.b, p.c}, default = p.b}
n[3] = n[2]:choose(q2, q)
n[4] = n[2]:choose(n[1], n[1])
n[5] = n[2]:choose(q, n[3])
n[6] = n[3]:coalesce(q, D0)
n[7] = (n[4] + 1)
n[8] = p.c:choose(n[6], n[3])
n[9] = (n[4] * 3)
n[10] = n[2]:or_(n[2])
n[11] = q:to_month()
n[12] = q:to_month()
n[13] = n[2]:not_()
n[14] = n[6]:eq(J3)
n[15] = n[2]:not_()
n[16] = n[9]:eq(p.y)
n[17] = n[14]:coalesce(n[15])
n[18] = (n[4] * 2)
n[19] = n[17]:or_(n[2])
n[20] = P:case{{n[17], n[5]}, {n[16], n[12]}}
n[21] = n[8]:eq(J1)
n[22] = n[16]:not_()
n[23] = n[2]:coalesce(n[22])
n[24] = n[21]:eq(n[23])
n[25] = n[12]:coalesce(n[11], D0)
n[26] = n[8]:coalesce(n[12], D0)
n[27] = (n[7] * 2)
n[28] = P:case{{n[22], n[26]}, {n[24], n[20]}}
n[29] = n[2]:choose(n[27], n[1])
n[30] = q2:to_month()
n[31] = n[24]:choose(n[17], n[21])
n[32] = P:case{{n[22], n[23]}, {n[24], n[31]}, default = n[31]}
n[33] = n[4]:gt(4)
n[34] = (n[7] - 3)
n[35] = (n[27] - n[34])
n[36] = n[18]:eq(n[34])
n[37] = n[33]:and_(n[15])
n[38] = p.x:eq(n[27])
n[39] = n[18]:coalesce(n[27], 0)
n[40] = n[7]:gt(3)
n[41] = (n[39] + n[35])
n[42] = n[26]:eq(J1)
n[43] = P:case{{n[33], n[36]}, {n[42], n[13]}, default = n[37]}
n[44] = (n[35] + n[41])
n[45] = n[40]:not_()
n[46] = P:case{{n[45], n[20]}, {n[45], n[28]}}
n[47] = n[37]:choose(n[45], n[45])
n[48] = P:case{{n[42], n[43]}, {n[47], n[45]}, default = n[47]}
n[49] = n[28]:eq(J1)
n[50] = n[49]:and_(n[49])
n[51] = (n[35] * 3)
n[52] = n[28]:coalesce(n[30], D0)
n[53] = n[50]:not_()
n[54] = n[53]:and_(n[53])
n[55] = n[51]:eq(n[51])
n[56] = n[53]:coalesce(n[50])
local o = m.view(P:filter(n[50]))
o.o1 = n[56]
o.o2 = n[51]
o.o3 = n[52]
o.o4 = n[17]
return o
