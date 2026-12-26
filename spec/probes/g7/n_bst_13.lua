
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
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
n[1] = q:eq(J2)
n[2] = p.x:sum{by = p.g}:at(p.g)
n[3] = q2:coalesce(q2, D0)
n[4] = n[2]:gt(4)
n[5] = P:case{{n[4], q2}}:max{by = p.g}:at(p.g)
n[6] = P:case{{p.c, n[5]}, {p.b, n[5]}}
n[7] = n[5]:coalesce(n[6], D0)
n[8] = n[7]:to_month()
n[9] = p.c:coalesce(p.b)
n[10] = n[7]:coalesce(n[6], D0)
n[11] = n[8]:to_month()
n[12] = n[3]:to_month()
n[13] = n[9]:or_(n[9])
n[14] = p.c:choose(n[7], n[12])
n[15] = p.c:choose(n[9], n[13])
n[16] = n[1]:or_(p.e)
n[17] = (p.x * 3)
n[18] = (p.y + 1)
n[19] = (p.x * 3)
n[20] = n[18]:eq(n[2])
n[21] = n[9]:eq(n[20])
n[22] = n[13]:choose(n[17], n[19])
n[23] = n[21]:not_()
n[24] = n[20]:not_()
n[25] = n[20]:coalesce(n[24])
n[26] = n[17]:gt(4)
n[27] = n[2]:lag{order_by = p.id.key[1]}
n[28] = (n[18] * 3)
n[29] = n[17]:gt(-1)
n[30] = P:case{{p.e, n[14]}, {n[29], n[11]}}
n[31] = n[28]:gt(2)
n[32] = n[31]:or_(p.b)
n[33] = n[25]:choose(n[27], n[22])
n[34] = P:case{{n[31], n[12]}, {n[32], n[14]}}
n[35] = n[32]:and_(n[20])
n[36] = n[32]:not_()
n[37] = p.x:eq(n[33])
n[38] = n[32]:choose(n[33], n[27])
n[39] = n[27]:eq(p.y)
n[40] = (n[17] - n[33])
n[41] = n[32]:choose(n[34], n[3])
n[42] = n[39]:coalesce(n[31])
n[43] = n[14]:eq(J1)
n[44] = P:case{{n[37], n[14]}, {n[43], n[3]}}
out.o1 = n[43]
out.o2 = n[40]
out.o3 = n[44]
out.o4 = n[43]
return out
