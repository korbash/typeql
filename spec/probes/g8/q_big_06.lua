
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = (p.x + p.x)
n[2] = p.e:choose(p.c, p.c)
n[3] = n[1]:gt(4)
n[4] = P:case{{n[3], n[2]}, {n[2], n[3]}, default = n[3]}
n[5] = n[1]:gt(-2)
n[6] = p.x:eq(n[1])
n[7] = n[4]:and_(n[5])
n[8] = n[7]:choose(q2, q)
n[9] = (p.x + p.x)
n[10] = n[3]:choose(n[3], n[7])
n[11] = p.c:choose(n[8], n[8])
n[12] = n[1]:coalesce(n[9], 0)
n[13] = P:case{{n[3], n[10]}, {n[10], n[5]}}
n[14] = P:case{{n[3], n[12]}, default = p.y}
n[15] = n[11]:coalesce(n[11], D0)
n[16] = P:case{{n[13], n[7]}, {n[5], n[10]}}
n[17] = (n[14] + n[1])
n[18] = n[16]:choose(n[7], n[3])
n[19] = n[18]:choose(n[15], n[11])
n[20] = n[18]:coalesce(n[18])
n[21] = (n[14] + 2)
n[22] = n[14]:gt(-2)
n[23] = n[9]:gt(0)
n[24] = n[21]:gt(-2)
n[25] = n[24]:or_(n[22])
n[26] = n[25]:or_(p.c)
n[27] = q:to_month()
n[28] = n[26]:choose(p.c, n[16])
n[29] = P:case{{n[28], n[15]}, {n[28], n[8]}}
n[30] = p.e:choose(n[1], n[21])
n[31] = n[27]:coalesce(n[8], D0)
n[32] = n[14]:coalesce(n[21], 0)
n[33] = n[10]:eq(n[20])
n[34] = n[33]:and_(n[33])
n[35] = P:case{{n[34], n[31]}, {n[34], n[27]}}
n[36] = P:case{{n[25], n[15]}, {n[25], n[35]}}
n[37] = n[24]:choose(n[11], n[35])
n[38] = (n[21] + n[30])
n[39] = n[22]:eq(n[28])
n[40] = n[11]:to_month()
n[41] = (n[38] + n[21])
n[42] = n[32]:gt(4)
n[43] = n[42]:choose(n[38], n[41])
n[44] = n[4]:choose(n[21], n[41])
n[45] = n[34]:or_(n[28])
n[46] = p.x:coalesce(n[30], 0)
n[47] = n[45]:choose(n[40], q)
n[48] = n[43]:coalesce(p.y, 0)
n[49] = p.c:not_()
n[50] = n[40]:to_month()
n[51] = n[49]:not_()
n[52] = n[49]:or_(n[39])
n[53] = n[52]:choose(n[52], n[6])
n[54] = n[49]:choose(n[53], n[22])
n[55] = n[49]:or_(n[49])
n[56] = (n[48] + 3)
out.o1 = n[55]
out.o2 = n[56]
out.o3 = n[50]
out.o4 = n[28]
return out
