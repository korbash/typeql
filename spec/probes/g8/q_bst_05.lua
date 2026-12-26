
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.x:gt(1)
n[2] = (p.y + p.y)
n[3] = p.e:choose(q, q)
n[4] = (p.x + 2)
n[5] = (p.y + n[2])
n[6] = P:case{{n[1], q}}:max{by = p.g}:at(p.g)
n[7] = (n[2] * 2)
n[8] = p.b:or_(p.b)
n[9] = p.c:choose(n[4], n[7])
n[10] = P:case{{p.e, q}}:max{by = p.g}:at(p.g)
n[11] = n[4]:eq(n[9])
n[12] = n[8]:not_()
n[13] = n[12]:eq(p.e)
n[14] = n[6]:to_month()
n[15] = p.c:choose(n[7], n[7])
n[16] = n[3]:coalesce(n[10], D0)
n[17] = P:case{{p.c, q2}, {n[12], n[14]}}
n[18] = n[15]:eq(n[5])
n[19] = n[13]:eq(n[8])
n[20] = n[12]:and_(n[11])
n[21] = n[5]:sum{by = p.g}:at(p.g)
n[22] = P:case{{n[19], n[21]}, default = n[21]}
n[23] = n[21]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[24] = n[12]:and_(n[20])
n[25] = n[24]:choose(n[24], n[1])
n[26] = n[25]:coalesce(n[20])
n[27] = n[14]:coalesce(n[17], D0)
n[28] = n[10]:eq(J3)
n[29] = n[22]:eq(n[9])
n[30] = n[25]:not_()
n[31] = P:case{{n[30], n[23]}, default = n[22]}
n[32] = n[25]:choose(n[11], n[30])
n[33] = n[32]:eq(n[32])
n[34] = n[20]:eq(n[33])
n[35] = n[16]:coalesce(n[16], D0)
n[36] = n[5]:lag{order_by = p.id.key[1]}
n[37] = n[36]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[38] = n[6]:eq(J3)
n[39] = q:to_month()
n[40] = n[30]:or_(n[12])
n[41] = n[39]:eq(J3)
n[42] = P:case{{n[41], n[35]}, {n[38], n[35]}}
n[43] = (n[36] + 2)
n[44] = n[13]:eq(p.b)
n[45] = n[8]:and_(n[44])
n[46] = n[23]:gt(-2)
n[47] = n[43]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[48] = (n[43] - 1)
n[49] = n[18]:not_()
n[50] = n[46]:coalesce(n[46])
n[51] = n[49]:not_()
n[52] = n[40]:choose(n[43], n[31])
out.o1 = n[51]
out.o2 = n[52]
out.o3 = n[42]
out.o4 = n[24]
return out
