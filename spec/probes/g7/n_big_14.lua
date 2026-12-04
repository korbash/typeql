
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q:to_month()
n[2] = p.y:gt(4)
n[3] = P:case{{p.b, p.c}, {n[2], n[2]}}
n[4] = q2:coalesce(n[1], D0)
n[5] = n[3]:not_()
n[6] = n[3]:eq(n[5])
n[7] = n[4]:to_month()
n[8] = n[3]:and_(n[2])
n[9] = n[4]:coalesce(n[4], D0)
n[10] = P:case{{p.c, q2}, {n[8], n[9]}}
n[11] = P:case{{n[8], n[6]}, {n[8], p.b}, default = n[5]}
n[12] = n[11]:or_(n[8])
n[13] = n[2]:or_(n[12])
n[14] = n[10]:coalesce(n[1], D0)
n[15] = n[8]:choose(n[7], n[14])
n[16] = P:case{{n[12], n[13]}, {n[5], n[5]}, default = n[8]}
n[17] = q2:to_month()
n[18] = P:case{{n[6], n[1]}, {n[13], n[15]}}
n[19] = n[12]:and_(n[11])
n[20] = n[10]:coalesce(n[15], D0)
n[21] = n[20]:to_month()
n[22] = P:case{{n[2], n[20]}, {n[2], n[21]}}
n[23] = n[22]:eq(J2)
n[24] = p.y:eq(p.y)
n[25] = (p.y - 1)
n[26] = p.b:coalesce(n[16])
n[27] = p.y:gt(1)
n[28] = n[27]:choose(p.y, p.y)
n[29] = n[25]:eq(p.x)
n[30] = n[29]:not_()
n[31] = n[28]:gt(-2)
n[32] = n[25]:eq(n[28])
n[33] = (p.y + n[28])
n[34] = n[5]:eq(n[16])
n[35] = n[21]:coalesce(n[18], D0)
n[36] = n[31]:eq(n[3])
n[37] = p.y:coalesce(n[28], 0)
n[38] = n[37]:eq(n[25])
n[39] = (n[33] - 1)
n[40] = P:case{{n[13], n[35]}, {n[31], n[35]}}
n[41] = n[38]:choose(n[21], n[18])
n[42] = n[32]:choose(n[40], q2)
n[43] = (n[39] * 3)
n[44] = n[14]:to_month()
n[45] = n[23]:choose(n[35], n[35])
n[46] = n[43]:gt(3)
n[47] = n[46]:coalesce(n[32])
n[48] = n[24]:choose(n[25], n[37])
n[49] = n[45]:coalesce(n[45], D0)
n[50] = n[33]:gt(1)
n[51] = P:case{{n[31], n[37]}, default = n[28]}
n[52] = (n[43] - 1)
n[53] = P:case{{n[3], n[37]}, default = n[52]}
n[54] = q:eq(J2)
n[55] = (n[52] * 2)
n[56] = n[54]:choose(n[48], n[55])
out.o1 = n[54]
out.o2 = n[56]
out.o3 = n[49]
out.o4 = n[32]
return out
