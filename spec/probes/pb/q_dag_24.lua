
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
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
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:choose(q2, q)
n[2] = q2:to_month()
n[3] = n[2]:eq(J1)
n[4] = P:case{{p.c, p.y}, default = p.x}
n[5] = p.x:gt(4)
n[6] = p.x:gt(2)
n[7] = P:case{{p.b, p.b}, {p.e, n[5]}}
n[8] = P:case{{n[7], n[7]}, {n[7], n[7]}}
n[9] = P:case{{n[6], p.y}, default = p.x}
n[10] = P:case{{n[3], n[1]}, {n[8], n[2]}}
n[11] = n[1]:to_month()
n[12] = P:case{{n[8], q}, {n[8], q}}
n[13] = n[8]:not_()
n[14] = P:case{{n[7], n[12]}, {n[8], n[12]}}
n[15] = n[9]:eq(n[9])
n[16] = n[13]:not_()
n[17] = n[6]:and_(n[7])
n[18] = P:case{{n[15], n[11]}, {p.b, n[14]}}
n[19] = q:coalesce(n[14], D0)
n[20] = (n[9] - 2)
n[21] = n[16]:choose(n[14], n[19])
n[22] = n[15]:choose(n[20], n[9])
n[23] = P:case{{n[7], n[20]}, default = n[22]}
n[24] = n[7]:choose(n[21], n[18])
n[25] = P:case{{n[5], n[5]}, {n[8], n[7]}}
n[26] = P:case{{n[13], n[21]}, {n[7], n[14]}}
n[27] = (n[20] * 3)
n[28] = n[11]:coalesce(q2, D0)
n[29] = n[28]:to_month()
n[30] = n[17]:or_(n[25])
n[31] = n[24]:to_month()
n[32] = q2:eq(J2)
n[33] = P:case{{n[3], n[26]}, {n[15], n[31]}}
n[34] = n[32]:not_()
local o = m.view(P:filter(n[3]))
o.o1 = n[34]
o.o2 = n[27]
o.o3 = n[33]
o.o4 = n[32]
return o
