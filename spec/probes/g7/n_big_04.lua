
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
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
n[1] = P:case{{p.b, q}, {p.e, q}}
n[2] = q2:eq(J1)
n[3] = p.y:gt(4)
n[4] = (p.x + 3)
n[5] = n[3]:choose(n[4], p.y)
n[6] = n[3]:coalesce(n[3])
n[7] = p.b:choose(q, n[1])
n[8] = p.c:and_(p.e)
n[9] = n[2]:coalesce(n[2])
n[10] = n[2]:choose(n[1], n[7])
n[11] = n[7]:coalesce(n[7], D0)
n[12] = (p.x * 3)
n[13] = n[9]:eq(n[3])
n[14] = n[11]:to_month()
n[15] = n[3]:or_(n[8])
n[16] = P:case{{n[15], n[11]}, {n[15], n[11]}}
n[17] = (p.x - 1)
n[18] = P:case{{p.b, n[8]}, {p.e, n[6]}, default = n[13]}
n[19] = P:case{{n[8], n[13]}, {n[9], p.c}, default = n[6]}
n[20] = n[7]:to_month()
n[21] = n[11]:eq(J1)
n[22] = n[17]:eq(p.x)
n[23] = n[13]:choose(n[22], n[22])
n[24] = P:case{{n[15], n[17]}, default = n[17]}
n[25] = P:case{{n[23], n[20]}, {n[18], n[1]}}
n[26] = n[21]:choose(n[22], n[19])
n[27] = (n[4] - 1)
n[28] = (n[24] * 3)
n[29] = n[23]:choose(n[10], n[10])
n[30] = n[29]:coalesce(n[16], D0)
n[31] = n[9]:or_(n[23])
n[32] = n[22]:choose(n[31], n[31])
n[33] = n[21]:choose(n[27], n[17])
n[34] = n[14]:to_month()
n[35] = P:case{{n[19], n[33]}, default = n[33]}
n[36] = (n[35] - n[33])
n[37] = P:case{{n[23], q}, {n[23], n[34]}}
n[38] = n[36]:gt(-1)
n[39] = n[31]:choose(n[8], n[23])
n[40] = P:case{{n[39], n[24]}, default = n[35]}
out.o1 = n[39]
out.o2 = n[40]
out.o3 = n[37]
out.o4 = n[39]
return out
