
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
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
n[1] = p.e:choose(q2, q2)
n[2] = p.x:lag{order_by = p.id.key[1]}
n[3] = p.c:not_()
n[4] = n[1]:eq(J3)
n[5] = n[3]:and_(p.b)
n[6] = n[3]:choose(p.x, p.y)
n[7] = n[2]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[8] = q2:to_month()
n[9] = n[5]:coalesce(p.b)
n[10] = n[9]:or_(n[9])
n[11] = P:case{{n[9], n[10]}, {n[10], n[9]}, default = n[10]}
n[12] = (n[7] + p.x)
n[13] = n[6]:lag{order_by = p.id.key[1]}
n[14] = n[9]:coalesce(n[3])
n[15] = n[13]:eq(n[13])
n[16] = P:case{{n[5], n[9]}, {n[14], n[10]}, default = n[15]}
n[17] = n[11]:not_()
n[18] = n[8]:to_month()
n[19] = n[18]:to_month()
n[20] = n[15]:and_(n[14])
n[21] = n[13]:sum{by = p.g}:at(p.g)
n[22] = n[20]:and_(n[14])
n[23] = n[13]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[24] = n[7]:eq(n[12])
n[25] = n[16]:coalesce(n[17])
n[26] = n[3]:choose(n[19], n[1])
n[27] = n[14]:eq(n[25])
n[28] = n[6]:sum{by = p.g}:at(p.g)
n[29] = P:case{{n[10], n[11]}, {n[27], p.b}, default = n[17]}
n[30] = n[24]:eq(n[29])
n[31] = n[29]:choose(n[26], n[8])
n[32] = n[18]:to_month()
n[33] = n[28]:gt(-1)
n[34] = n[23]:coalesce(n[28], 0)
n[35] = P:case{{n[33], n[32]}, {n[33], n[32]}}
n[36] = p.b:eq(n[25])
n[37] = P:case{{n[29], n[31]}, {n[36], n[35]}}
n[38] = P:case{{n[33], n[28]}, default = n[34]}
n[39] = n[17]:and_(p.b)
n[40] = P:case{{n[27], n[29]}, {n[39], n[11]}, default = p.c}
n[41] = (n[2] - n[2])
n[42] = n[20]:eq(n[39])
n[43] = n[24]:or_(n[40])
n[44] = n[39]:or_(n[36])
n[45] = n[32]:coalesce(n[19], D0)
n[46] = n[28]:gt(1)
n[47] = P:case{{n[17], n[35]}}:max{by = p.g}:at(p.g)
n[48] = P:case{{n[46], n[40]}, {n[44], n[44]}, default = n[46]}
n[49] = n[48]:choose(n[21], n[38])
n[50] = (n[49] - 3)
n[51] = (n[50] - 2)
n[52] = n[34]:eq(n[2])
out.o1 = n[52]
out.o2 = n[51]
out.o3 = n[47]
out.o4 = n[29]
return out
