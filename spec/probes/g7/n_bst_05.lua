
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q:to_month()
n[2] = P:case{{p.e, p.y}, default = p.y}
n[3] = P:case{{p.c, p.b}, {p.c, p.e}}
n[4] = p.e:choose(n[1], n[1])
n[5] = n[3]:or_(n[3])
n[6] = (n[2] + n[2])
n[7] = p.e:coalesce(p.b)
n[8] = n[6]:gt(3)
n[9] = q2:eq(J2)
n[10] = q:to_month()
n[11] = n[7]:eq(n[3])
n[12] = P:case{{p.e, n[7]}, {n[3], n[11]}}
n[13] = n[6]:eq(n[6])
n[14] = P:case{{n[12], n[13]}, {n[13], n[13]}, default = n[7]}
n[15] = p.x:gt(-2)
n[16] = n[15]:or_(n[13])
n[17] = n[16]:not_()
n[18] = n[6]:eq(n[6])
n[19] = n[6]:eq(n[6])
n[20] = (n[6] - n[2])
n[21] = n[15]:or_(n[14])
n[22] = (n[20] - 3)
n[23] = n[21]:eq(n[12])
n[24] = P:case{{n[23], n[21]}, {n[18], n[5]}, default = n[13]}
n[25] = (n[20] * 2)
n[26] = n[22]:gt(-2)
n[27] = n[26]:or_(n[18])
n[28] = q:coalesce(q2, D0)
n[29] = (p.x + n[22])
n[30] = n[26]:coalesce(n[19])
n[31] = n[26]:choose(n[24], n[21])
n[32] = n[14]:not_()
n[33] = n[29]:sum{by = p.g}:at(p.g)
n[34] = n[32]:eq(n[30])
n[35] = P:case{{n[32], n[25]}, default = n[33]}
n[36] = n[28]:coalesce(n[10], D0)
n[37] = (n[35] - 3)
n[38] = p.y:coalesce(n[37], 0)
n[39] = n[28]:coalesce(n[28], D0)
n[40] = (n[37] + 3)
n[41] = n[38]:gt(2)
n[42] = P:case{{p.c, n[30]}, {n[31], n[41]}}
n[43] = n[39]:coalesce(n[1], D0)
n[44] = P:case{{n[34], n[43]}}:max{by = p.g}:at(p.g)
n[45] = n[37]:coalesce(n[37], 0)
n[46] = n[42]:choose(n[37], n[45])
n[47] = n[34]:or_(n[41])
n[48] = n[9]:not_()
n[49] = n[23]:not_()
n[50] = n[25]:eq(n[37])
n[51] = P:case{{n[50], n[39]}}:max{by = p.g}:at(p.g)
n[52] = n[45]:gt(4)
local o = m.view(P:filter(n[13]))
o.o1 = n[52]
o.o2 = n[46]
o.o3 = n[51]
o.o4 = n[48]
return o
