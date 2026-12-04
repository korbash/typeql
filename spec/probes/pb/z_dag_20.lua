
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.e:or_(p.c)
n[2] = (p.y * 2)
n[3] = q:eq(J3)
n[4] = P:case{{n[1], q}, {n[3], q2}}
n[5] = P:case{{n[3], n[1]}, {n[1], p.c}, default = p.b}
n[6] = q:to_month()
n[7] = n[5]:coalesce(p.b)
n[8] = n[7]:and_(n[5])
n[9] = p.b:choose(p.c, p.e)
n[10] = n[9]:eq(n[7])
n[11] = P:case{{n[1], n[6]}, {n[10], n[4]}}
n[12] = (p.y * 2)
n[13] = (n[12] * 3)
n[14] = (p.y - 1)
n[15] = (n[13] - n[14])
n[16] = P:case{{n[7], n[9]}, {p.b, n[10]}}
n[17] = n[10]:choose(n[6], n[11])
n[18] = n[5]:not_()
n[19] = P:case{{n[18], q2}, {n[16], n[6]}}
n[20] = n[18]:and_(n[1])
n[21] = n[18]:eq(n[20])
n[22] = n[21]:or_(n[16])
n[23] = n[22]:choose(n[16], n[10])
n[24] = n[18]:eq(n[22])
n[25] = P:case{{p.e, q2}, {n[20], n[6]}}
n[26] = n[24]:eq(n[21])
n[27] = n[26]:and_(n[20])
n[28] = P:case{{n[16], n[27]}, {n[27], n[5]}}
n[29] = n[28]:not_()
n[30] = n[28]:and_(n[29])
n[31] = (n[12] + n[15])
n[32] = n[31]:gt(1)
n[33] = n[28]:choose(n[11], n[4])
n[34] = n[25]:eq(J2)
n[35] = (n[12] + n[15])
n[36] = n[28]:coalesce(n[20])
n[37] = n[32]:and_(n[34])
n[38] = n[37]:eq(n[37])
n[39] = n[38]:choose(n[12], n[31])
n[40] = P:case{{n[18], n[8]}, {n[38], n[37]}}
local o = m.view(P:filter(n[1]))
o.o1 = n[40]
o.o2 = n[39]
o.o3 = n[33]
o.o4 = n[26]
return o
