
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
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
n[1] = (p.y + p.x)
n[2] = p.e:and_(p.c)
n[3] = (n[1] + p.x)
n[4] = P:case{{p.b, q}}:max{by = p.g}:at(p.g)
n[5] = p.y:gt(4)
n[6] = p.e:choose(p.x, n[1])
n[7] = n[5]:not_()
n[8] = n[5]:or_(n[7])
n[9] = P:case{{n[8], q2}}:max{by = p.g}:at(p.g)
n[10] = n[6]:gt(1)
n[11] = p.x:eq(n[6])
n[12] = n[6]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[13] = n[10]:choose(n[12], n[6])
n[14] = n[8]:not_()
n[15] = n[9]:eq(J2)
n[16] = n[9]:coalesce(n[9], D0)
n[17] = n[14]:coalesce(n[15])
n[18] = P:case{{n[15], q2}, {n[10], n[16]}}
n[19] = n[14]:not_()
n[20] = P:case{{n[17], n[16]}, {n[15], n[18]}}
n[21] = P:case{{n[10], q2}}:max{by = p.g}:at(p.g)
n[22] = n[16]:coalesce(n[21], D0)
n[23] = n[13]:gt(4)
n[24] = n[2]:or_(n[14])
n[25] = n[13]:sum{by = p.g}:at(p.g)
n[26] = p.e:eq(p.c)
n[27] = n[3]:sum{by = p.g}:at(p.g)
n[28] = P:case{{n[26], n[22]}}:max{by = p.g}:at(p.g)
n[29] = (n[27] * 2)
n[30] = n[14]:or_(n[5])
n[31] = n[14]:or_(n[17])
n[32] = n[19]:coalesce(n[23])
n[33] = (n[29] - 2)
n[34] = n[12]:eq(n[33])
n[35] = (n[25] * 2)
n[36] = n[16]:coalesce(n[22], D0)
n[37] = n[34]:choose(n[34], p.e)
n[38] = (n[29] * 3)
n[39] = n[36]:coalesce(n[36], D0)
n[40] = n[37]:choose(n[16], n[39])
n[41] = n[35]:coalesce(n[29], 0)
n[42] = n[30]:and_(n[7])
n[43] = (n[33] - 2)
n[44] = n[5]:choose(n[40], n[40])
n[45] = n[37]:coalesce(n[34])
n[46] = n[45]:eq(n[34])
n[47] = P:case{{n[42], n[46]}, {n[46], n[42]}}
n[48] = n[39]:eq(J1)
n[49] = n[4]:coalesce(n[18], D0)
n[50] = n[48]:and_(n[48])
n[51] = n[33]:eq(n[29])
n[52] = n[25]:gt(2)
out.o1 = n[52]
out.o2 = n[43]
out.o3 = n[49]
out.o4 = n[42]
return out
