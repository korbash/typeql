
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.c, q}, {p.e, q2}}
n[2] = p.x:sum{by = p.g}:at(p.g)
n[3] = n[1]:coalesce(q, D0)
n[4] = p.x:lag{partition_by = p.g, order_by = p.id.key[1]}
n[5] = p.e:eq(p.e)
n[6] = n[1]:eq(J3)
n[7] = (p.y - 3)
n[8] = p.e:and_(p.e)
n[9] = n[5]:choose(n[3], n[1])
n[10] = P:case{{p.b, n[9]}, {p.b, n[9]}}
n[11] = n[5]:choose(p.y, p.y)
n[12] = p.b:coalesce(n[6])
n[13] = (n[11] + 1)
n[14] = n[10]:coalesce(n[3], D0)
n[15] = n[5]:not_()
n[16] = n[15]:or_(n[15])
n[17] = n[4]:lag{order_by = p.id.key[1]}
n[18] = n[16]:or_(n[8])
n[19] = n[16]:coalesce(p.e)
n[20] = n[19]:or_(n[19])
n[21] = P:case{{n[19], n[12]}, {n[12], n[6]}, default = n[20]}
n[22] = n[15]:eq(p.b)
n[23] = n[20]:choose(n[9], q2)
n[24] = (p.y + n[11])
n[25] = (n[4] * 2)
n[26] = n[21]:eq(n[21])
n[27] = n[14]:eq(J1)
n[28] = n[22]:not_()
n[29] = n[9]:to_month()
n[30] = n[23]:to_month()
n[31] = n[23]:to_month()
n[32] = (n[25] - 2)
n[33] = p.e:not_()
n[34] = n[22]:choose(n[33], n[33])
n[35] = (n[17] * 3)
n[36] = n[15]:and_(n[28])
n[37] = n[34]:eq(n[26])
n[38] = n[35]:eq(n[17])
n[39] = P:case{{n[33], n[38]}, {p.e, n[21]}, default = n[38]}
n[40] = n[17]:sum{by = p.g}:at(p.g)
n[41] = n[8]:and_(n[39])
n[42] = n[23]:to_month()
n[43] = n[17]:gt(3)
n[44] = P:case{{n[28], n[43]}, {n[39], n[38]}, default = n[15]}
n[45] = P:case{{n[19], n[3]}, {n[37], n[10]}}
n[46] = n[23]:coalesce(n[29], D0)
n[47] = n[32]:eq(n[40])
n[48] = P:case{{n[47], n[42]}, {n[16], n[45]}}
n[49] = n[34]:coalesce(n[34])
n[50] = n[24]:sum{by = p.g}:at(p.g)
n[51] = n[36]:coalesce(n[26])
n[52] = n[45]:coalesce(n[31], D0)
local o = m.view(P:filter(n[8]))
o.o1 = n[51]
o.o2 = n[50]
o.o3 = n[52]
o.o4 = n[27]
return o
