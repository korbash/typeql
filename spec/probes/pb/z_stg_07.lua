
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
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
n[1] = (p.x * 2)
n[2] = p.x:coalesce(n[1], 0)
n[3] = q2:eq(J1)
n[4] = (n[1] - 1)
n[5] = p.c:choose(n[3], p.c)
n[6] = P:case{{n[5], n[4]}, default = p.y}
n[7] = p.c:choose(n[3], p.e)
n[8] = p.b:or_(n[7])
n[9] = n[3]:or_(n[8])
n[10] = q2:to_month()
n[11] = n[5]:eq(n[3])
n[12] = n[9]:coalesce(n[9])
n[13] = n[5]:choose(n[10], q2)
n[14] = p.x:lag{order_by = p.id.key[1]}
n[15] = n[12]:choose(n[12], n[5])
n[16] = n[13]:coalesce(n[13], D0)
n[17] = n[9]:choose(n[12], n[7])
n[18] = (n[14] - 1)
n[19] = n[1]:gt(3)
n[20] = (n[18] + n[14])
n[21] = n[10]:eq(J2)
n[22] = P:case{{n[21], n[7]}, {n[11], n[17]}}
n[23] = n[21]:choose(q, q)
n[24] = n[16]:eq(J2)
n[25] = n[1]:coalesce(n[20], 0)
n[26] = n[4]:gt(0)
n[27] = n[25]:eq(n[1])
n[28] = P:case{{n[21], n[13]}, {n[24], n[16]}}
n[29] = (n[4] + n[4])
n[30] = n[10]:to_month()
n[31] = n[3]:and_(n[26])
n[32] = n[5]:choose(n[30], n[16])
n[33] = n[29]:sum{by = p.g}:at(p.g)
n[34] = n[27]:choose(n[33], n[33])
n[35] = n[31]:choose(n[22], n[31])
n[36] = P:case{{n[24], n[35]}, {n[26], n[26]}}
n[37] = n[30]:eq(J2)
n[38] = q2:to_month()
n[39] = n[12]:not_()
n[40] = n[37]:and_(n[37])
n[41] = n[23]:to_month()
n[42] = P:case{{n[40], n[41]}, {n[37], q}}
n[43] = n[15]:eq(n[40])
n[44] = n[28]:eq(J1)
out.o1 = n[44]
out.o2 = n[34]
out.o3 = n[42]
out.o4 = n[36]
return out
