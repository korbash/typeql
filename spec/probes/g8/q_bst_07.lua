
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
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
n[1] = p.c:and_(p.b)
n[2] = p.e:and_(n[1])
n[3] = p.e:eq(p.e)
n[4] = p.y:sum{by = p.g}:at(p.g)
n[5] = q2:to_month()
n[6] = p.e:and_(n[1])
n[7] = n[6]:and_(n[2])
n[8] = P:case{{n[7], q2}}:max{by = p.g}:at(p.g)
n[9] = n[7]:and_(n[2])
n[10] = p.x:lag{order_by = p.id.key[1]}
n[11] = n[10]:gt(1)
n[12] = (p.y - p.y)
n[13] = n[11]:or_(n[3])
n[14] = P:case{{p.c, n[11]}, {n[13], n[2]}, default = n[11]}
n[15] = n[14]:coalesce(n[14])
n[16] = p.x:gt(3)
n[17] = n[8]:to_month()
n[18] = (n[12] + p.x)
n[19] = P:case{{n[16], n[17]}, {n[16], n[5]}}
n[20] = n[16]:choose(n[8], n[19])
n[21] = n[12]:coalesce(n[18], 0)
n[22] = n[16]:coalesce(n[16])
n[23] = q2:eq(J1)
n[24] = P:case{{n[15], n[20]}}:max{by = p.g}:at(p.g)
n[25] = n[22]:eq(n[14])
n[26] = n[24]:coalesce(n[24], D0)
n[27] = n[26]:eq(J3)
n[28] = (n[21] + 3)
n[29] = P:case{{n[27], n[15]}, {n[27], n[3]}}
n[30] = P:case{{n[27], n[8]}, {n[27], n[26]}}
n[31] = n[23]:choose(n[30], n[30])
n[32] = n[29]:not_()
n[33] = n[28]:eq(n[12])
n[34] = p.y:coalesce(n[18], 0)
n[35] = n[34]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[36] = n[20]:coalesce(n[31], D0)
n[37] = (n[28] - n[35])
n[38] = n[21]:eq(n[37])
n[39] = n[7]:choose(n[34], n[37])
n[40] = n[38]:and_(n[9])
n[41] = n[19]:eq(J3)
n[42] = n[30]:to_month()
n[43] = P:case{{n[41], n[40]}, {n[38], n[32]}, default = n[32]}
n[44] = n[34]:coalesce(n[12], 0)
out.o1 = n[43]
out.o2 = n[44]
out.o3 = n[42]
out.o4 = n[2]
return out
