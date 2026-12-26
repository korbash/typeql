
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.x:coalesce(p.y, 0)
n[2] = p.e:not_()
n[3] = (n[1] + 2)
n[4] = p.c:choose(n[2], n[2])
n[5] = q2:coalesce(q2, D0)
n[6] = P:case{{p.e, q2}, {p.c, q2}}
n[7] = n[4]:or_(p.e)
n[8] = n[7]:choose(n[3], p.x)
n[9] = p.b:not_()
n[10] = n[7]:choose(n[2], n[4])
n[11] = (n[1] * 3)
n[12] = n[4]:eq(p.b)
n[13] = P:case{{n[12], n[9]}, {n[12], n[9]}}
n[14] = n[12]:choose(p.y, n[8])
n[15] = (n[11] - n[8])
n[16] = P:case{{n[13], n[15]}, default = n[15]}
n[17] = (n[11] + n[8])
n[18] = n[7]:coalesce(n[7])
n[19] = P:case{{n[9], p.y}, default = n[17]}
n[20] = n[13]:choose(n[14], n[17])
n[21] = q:coalesce(n[5], D0)
n[22] = n[19]:gt(-2)
n[23] = P:case{{n[9], n[19]}, default = n[19]}
n[24] = P:case{{n[18], n[16]}, default = n[23]}
n[25] = (n[24] + 2)
n[26] = n[15]:lag{order_by = p.id.key[1]}
n[27] = q:coalesce(n[21], D0)
n[28] = (n[25] + 3)
n[29] = P:case{{n[18], p.x}, default = n[15]}
n[30] = P:case{{p.c, n[25]}, default = n[25]}
n[31] = n[22]:coalesce(n[22])
n[32] = n[22]:choose(n[5], q)
n[33] = n[31]:not_()
n[34] = P:case{{n[33], n[30]}, default = n[26]}
n[35] = n[27]:eq(J1)
n[36] = n[35]:choose(n[17], n[20])
n[37] = n[18]:choose(n[32], n[27])
n[38] = P:case{{n[22], n[37]}, {n[31], n[5]}}
n[39] = n[28]:eq(n[11])
n[40] = n[23]:coalesce(n[34], 0)
n[41] = n[22]:or_(n[35])
n[42] = n[10]:not_()
n[43] = P:case{{n[42], p.b}, {n[7], n[35]}}
n[44] = n[37]:to_month()
n[45] = n[43]:choose(n[30], p.x)
n[46] = n[30]:eq(p.y)
n[47] = n[30]:eq(n[8])
n[48] = n[43]:or_(n[35])
n[49] = n[30]:eq(n[29])
n[50] = n[32]:eq(J2)
n[51] = P:case{{n[41], n[44]}}:max{by = p.g}:at(p.g)
n[52] = n[48]:not_()
out.o1 = n[52]
out.o2 = n[45]
out.o3 = n[51]
out.o4 = n[52]
return out
