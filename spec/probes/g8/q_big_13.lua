
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.x:gt(2)
n[2] = q2:eq(J3)
n[3] = n[2]:choose(p.y, p.y)
n[4] = q:coalesce(q, D0)
n[5] = q2:eq(J2)
n[6] = P:case{{n[2], q2}, {p.b, q2}}
n[7] = (p.y - 3)
n[8] = n[4]:to_month()
n[9] = (n[7] + 2)
n[10] = n[9]:gt(2)
n[11] = n[8]:to_month()
n[12] = n[2]:not_()
n[13] = n[9]:eq(n[9])
n[14] = n[11]:to_month()
n[15] = (p.y * 2)
n[16] = n[5]:eq(n[13])
n[17] = q:to_month()
n[18] = n[2]:coalesce(n[16])
n[19] = n[18]:choose(n[13], n[16])
n[20] = p.x:eq(n[7])
n[21] = q:coalesce(n[8], D0)
n[22] = n[16]:not_()
n[23] = (n[7] + n[15])
n[24] = n[22]:and_(n[18])
n[25] = n[24]:choose(n[16], n[20])
n[26] = P:case{{n[22], n[21]}, {n[10], n[17]}}
n[27] = n[20]:choose(n[17], n[8])
n[28] = n[24]:choose(n[17], n[27])
n[29] = n[17]:eq(J2)
n[30] = n[24]:and_(n[20])
n[31] = p.b:coalesce(n[22])
n[32] = n[3]:gt(3)
n[33] = n[27]:to_month()
n[34] = p.x:eq(p.y)
n[35] = (n[23] * 2)
n[36] = n[2]:coalesce(n[34])
n[37] = n[36]:and_(n[25])
n[38] = n[37]:not_()
n[39] = (n[35] - 1)
n[40] = n[31]:choose(n[33], n[33])
n[41] = n[40]:coalesce(n[40], D0)
n[42] = n[28]:to_month()
n[43] = P:case{{n[38], n[39]}, default = n[9]}
n[44] = n[31]:coalesce(n[38])
n[45] = n[28]:to_month()
n[46] = n[43]:gt(-2)
n[47] = (n[9] * 3)
n[48] = n[13]:choose(n[37], n[34])
out.o1 = n[48]
out.o2 = n[47]
out.o3 = n[45]
out.o4 = n[20]
return out
