
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.e:and_(p.e)
n[2] = q2:eq(J2)
n[3] = q2:coalesce(q2, D0)
n[4] = (p.y + p.y)
n[5] = n[3]:coalesce(q2, D0)
n[6] = p.y:eq(n[4])
n[7] = n[2]:eq(n[6])
n[8] = n[6]:or_(n[6])
n[9] = n[5]:eq(J2)
n[10] = (p.x * 2)
n[11] = n[3]:coalesce(n[5], D0)
n[12] = n[8]:eq(n[9])
n[13] = q:eq(J2)
n[14] = n[5]:eq(J1)
n[15] = P:case{{n[9], n[13]}, {n[7], n[14]}, default = n[2]}
n[16] = n[4]:eq(n[10])
n[17] = n[9]:choose(q2, n[3])
n[18] = n[4]:eq(p.y)
n[19] = n[9]:choose(n[17], n[17])
n[20] = P:case{{n[15], n[16]}, {n[18], n[18]}}
n[21] = n[19]:eq(J1)
n[22] = (n[10] - 3)
n[23] = q2:coalesce(q2, D0)
n[24] = n[18]:choose(n[10], n[4])
n[25] = n[23]:coalesce(n[3], D0)
n[26] = (n[22] - p.y)
n[27] = n[22]:eq(p.x)
n[28] = n[14]:eq(n[20])
n[29] = (p.y * 2)
n[30] = (p.x * 2)
n[31] = n[25]:coalesce(n[11], D0)
n[32] = n[29]:coalesce(n[24], 0)
n[33] = (n[24] - n[30])
n[34] = n[17]:coalesce(n[23], D0)
n[35] = n[28]:coalesce(n[28])
n[36] = n[34]:to_month()
n[37] = n[35]:not_()
n[38] = n[27]:choose(n[8], n[16])
n[39] = P:case{{n[21], n[35]}, {n[20], n[7]}, default = n[37]}
n[40] = n[38]:choose(n[37], n[28])
out.o1 = n[40]
out.o2 = n[33]
out.o3 = n[36]
out.o4 = n[8]
return out
