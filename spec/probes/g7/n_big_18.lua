
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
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
n[1] = p.b:choose(p.b, p.b)
n[2] = (p.x - p.x)
n[3] = n[2]:eq(p.y)
n[4] = P:case{{n[3], q2}, {n[3], q}}
n[5] = p.c:choose(p.y, p.x)
n[6] = n[3]:or_(p.e)
n[7] = p.b:eq(n[3])
n[8] = P:case{{n[7], n[7]}, {n[7], n[1]}}
n[9] = p.x:eq(p.y)
n[10] = n[8]:choose(n[9], n[9])
n[11] = n[10]:choose(n[5], n[5])
n[12] = n[10]:and_(n[10])
n[13] = P:case{{n[7], n[12]}, {n[10], n[6]}, default = n[12]}
n[14] = n[7]:or_(n[7])
n[15] = P:case{{n[8], n[5]}, default = n[5]}
n[16] = (n[2] + 3)
n[17] = n[16]:coalesce(p.y, 0)
n[18] = P:case{{n[14], n[14]}, {n[14], n[8]}, default = n[10]}
n[19] = n[18]:or_(n[18])
n[20] = n[19]:eq(n[14])
n[21] = n[14]:coalesce(n[10])
n[22] = (n[17] - 1)
n[23] = n[4]:to_month()
n[24] = q:coalesce(q2, D0)
n[25] = n[21]:coalesce(n[14])
n[26] = n[24]:to_month()
n[27] = n[25]:choose(n[22], n[22])
n[28] = n[17]:gt(3)
n[29] = n[9]:eq(n[6])
n[30] = n[18]:and_(n[3])
n[31] = n[20]:choose(n[30], n[30])
n[32] = P:case{{n[21], q2}, {n[30], q2}}
n[33] = P:case{{n[28], q2}, {n[3], n[32]}}
n[34] = n[14]:choose(n[22], n[27])
n[35] = (n[2] + n[27])
n[36] = P:case{{n[29], n[4]}, {n[30], n[32]}}
n[37] = p.y:gt(4)
n[38] = P:case{{n[12], n[26]}, {n[28], n[36]}}
n[39] = p.e:and_(n[19])
n[40] = n[35]:gt(3)
n[41] = n[16]:gt(-1)
n[42] = n[22]:coalesce(n[34], 0)
n[43] = n[39]:coalesce(n[30])
n[44] = n[42]:coalesce(n[42], 0)
n[45] = n[41]:choose(n[44], n[44])
n[46] = n[42]:gt(0)
n[47] = n[43]:choose(n[39], n[46])
n[48] = n[38]:coalesce(n[38], D0)
n[49] = n[47]:coalesce(n[46])
n[50] = P:case{{n[43], n[11]}, default = n[2]}
n[51] = n[36]:to_month()
n[52] = n[49]:not_()
n[53] = n[50]:eq(n[50])
n[54] = P:case{{n[53], n[51]}, {n[53], n[36]}}
n[55] = n[43]:not_()
n[56] = n[54]:eq(J1)
out.o1 = n[56]
out.o2 = n[50]
out.o3 = n[54]
out.o4 = n[37]
return out
