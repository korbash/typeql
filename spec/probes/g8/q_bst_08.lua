
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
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
n[1] = p.y:lag{partition_by = p.g, order_by = p.id.key[1]}
n[2] = p.b:choose(q2, q)
n[3] = n[2]:coalesce(n[2], D0)
n[4] = p.b:choose(p.y, n[1])
n[5] = (n[1] + 1)
n[6] = (p.x * 3)
n[7] = P:case{{p.b, p.b}, {p.b, p.b}}
n[8] = n[1]:eq(n[6])
n[9] = n[3]:to_month()
n[10] = (n[6] - 2)
n[11] = p.y:lag{partition_by = p.g, order_by = p.id.key[1]}
n[12] = n[8]:choose(p.b, n[8])
n[13] = (n[5] * 3)
n[14] = P:case{{p.b, n[8]}, {n[12], n[8]}, default = p.c}
n[15] = n[6]:eq(n[6])
n[16] = n[7]:and_(n[7])
n[17] = P:case{{n[15], n[1]}, default = n[4]}
n[18] = (n[6] * 3)
n[19] = P:case{{n[14], n[18]}, default = n[17]}
n[20] = n[7]:and_(n[14])
n[21] = n[16]:choose(n[18], n[11])
n[22] = P:case{{n[20], n[19]}, default = p.y}
n[23] = p.y:gt(0)
n[24] = n[3]:coalesce(n[3], D0)
n[25] = P:case{{n[20], n[2]}, {p.e, n[3]}}
n[26] = n[23]:choose(n[19], n[13])
n[27] = P:case{{n[14], q2}, {n[16], n[25]}}
n[28] = P:case{{n[20], n[2]}, {n[7], n[27]}}
n[29] = n[26]:eq(n[21])
n[30] = n[26]:gt(1)
n[31] = P:case{{n[20], n[28]}}:max{by = p.g}:at(p.g)
n[32] = n[30]:not_()
n[33] = P:case{{n[30], n[9]}}:max{by = p.g}:at(p.g)
n[34] = (n[26] * 3)
n[35] = n[29]:or_(n[23])
n[36] = p.e:eq(n[32])
n[37] = n[23]:coalesce(n[30])
n[38] = n[18]:sum{by = p.g}:at(p.g)
n[39] = n[29]:eq(n[15])
n[40] = n[26]:coalesce(n[18], 0)
n[41] = n[21]:eq(n[18])
n[42] = n[38]:coalesce(n[38], 0)
n[43] = n[42]:lag{order_by = p.id.key[1]}
n[44] = n[32]:and_(n[41])
n[45] = n[36]:choose(n[44], n[36])
n[46] = n[28]:to_month()
n[47] = n[28]:to_month()
n[48] = P:case{{n[45], n[37]}, {n[16], p.e}, default = n[15]}
n[49] = (n[40] * 3)
n[50] = n[47]:to_month()
n[51] = n[41]:choose(n[48], n[48])
n[52] = P:case{{n[16], n[33]}, {n[51], n[46]}}
out.o1 = n[51]
out.o2 = n[49]
out.o3 = n[52]
out.o4 = n[29]
return out
