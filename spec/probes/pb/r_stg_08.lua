
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.b, p.b}, {p.e, p.c}, default = p.b}
n[2] = p.x:lag{partition_by = p.g, order_by = p.id.key[1]}
n[3] = (p.y - p.x)
n[4] = P:case{{n[1], n[1]}, {p.c, p.e}, default = n[1]}
n[5] = n[4]:or_(p.b)
n[6] = n[4]:choose(p.b, p.c)
n[7] = (p.y + 2)
n[8] = q2:coalesce(q, D0)
n[9] = P:case{{n[6], q2}, {n[6], n[8]}}
n[10] = p.b:and_(n[5])
n[11] = n[10]:choose(n[3], n[7])
n[12] = (n[2] + n[7])
n[13] = n[1]:choose(q2, q)
n[14] = n[8]:eq(J3)
n[15] = P:case{{n[14], n[2]}, default = n[2]}
n[16] = n[10]:coalesce(n[14])
n[17] = n[10]:choose(q, n[13])
n[18] = P:case{{n[16], n[14]}, {n[16], p.e}, default = n[16]}
n[19] = (n[7] * 3)
n[20] = n[5]:or_(p.c)
n[21] = n[16]:choose(n[15], n[12])
n[22] = n[21]:eq(n[15])
n[23] = n[17]:to_month()
n[24] = n[23]:to_month()
n[25] = P:case{{n[20], n[13]}}:max{by = p.g}:at(p.g)
n[26] = n[19]:coalesce(n[2], 0)
n[27] = n[23]:to_month()
n[28] = P:case{{n[22], n[13]}}:max{by = p.g}:at(p.g)
n[29] = n[22]:choose(n[19], p.x)
n[30] = n[14]:and_(n[5])
n[31] = n[29]:gt(-1)
n[32] = P:case{{n[30], n[27]}, {n[10], n[8]}}
n[33] = P:case{{n[31], n[13]}, {n[22], n[28]}}
n[34] = n[18]:choose(n[24], q2)
n[35] = n[30]:eq(p.e)
n[36] = P:case{{p.b, n[25]}}:max{by = p.g}:at(p.g)
n[37] = (n[29] + n[12])
n[38] = n[33]:to_month()
n[39] = (n[37] + n[19])
n[40] = n[35]:coalesce(n[6])
out.o1 = n[40]
out.o2 = n[39]
out.o3 = n[38]
out.o4 = n[6]
return out
