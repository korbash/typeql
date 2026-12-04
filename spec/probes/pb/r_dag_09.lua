
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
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
n[1] = p.e:or_(p.e)
n[2] = P:case{{p.c, q}, {n[1], q}}
n[3] = p.c:coalesce(n[1])
n[4] = p.c:choose(p.e, p.c)
n[5] = P:case{{n[4], q2}, {n[4], q2}}
n[6] = P:case{{n[4], p.x}, default = p.x}
n[7] = (n[6] - 1)
n[8] = n[7]:eq(p.y)
n[9] = n[6]:gt(0)
n[10] = P:case{{n[9], n[6]}, default = p.y}
n[11] = P:case{{n[8], n[9]}, {p.e, n[8]}, default = n[9]}
n[12] = n[1]:eq(n[9])
n[13] = n[6]:coalesce(p.x, 0)
n[14] = n[4]:choose(n[2], q)
n[15] = n[11]:and_(n[8])
n[16] = p.y:eq(n[10])
n[17] = n[5]:eq(J1)
n[18] = p.c:choose(n[12], n[17])
n[19] = (n[13] + n[10])
n[20] = p.y:coalesce(n[10], 0)
n[21] = n[18]:eq(n[8])
n[22] = n[11]:or_(n[17])
n[23] = (n[20] - n[20])
n[24] = P:case{{n[22], n[2]}, {n[18], n[14]}}
n[25] = n[16]:choose(n[23], n[19])
n[26] = n[15]:eq(n[21])
n[27] = n[15]:not_()
n[28] = n[14]:coalesce(n[24], D0)
n[29] = (n[25] - 3)
n[30] = n[26]:choose(n[6], n[25])
n[31] = n[20]:gt(-1)
n[32] = p.c:and_(n[12])
n[33] = (n[29] * 2)
n[34] = n[25]:coalesce(n[13], 0)
n[35] = n[34]:eq(n[29])
n[36] = n[35]:choose(n[33], n[34])
n[37] = P:case{{n[35], n[35]}, {n[31], n[35]}}
n[38] = n[2]:to_month()
n[39] = n[24]:to_month()
n[40] = n[36]:gt(-2)
n[41] = P:case{{n[31], n[29]}, default = n[25]}
n[42] = n[27]:choose(n[4], n[8])
n[43] = n[37]:choose(n[30], n[13])
n[44] = n[26]:and_(n[37])
n[45] = n[6]:eq(n[25])
n[46] = n[39]:coalesce(n[24], D0)
n[47] = n[25]:coalesce(n[10], 0)
n[48] = n[46]:coalesce(n[39], D0)
n[49] = n[48]:coalesce(n[46], D0)
n[50] = P:case{{n[44], n[48]}, {n[44], n[49]}}
n[51] = n[36]:coalesce(n[23], 0)
n[52] = n[41]:eq(n[29])
n[53] = n[52]:and_(n[45])
n[54] = p.y:gt(2)
n[55] = P:case{{n[44], p.c}, {n[54], n[52]}, default = n[3]}
n[56] = n[54]:choose(n[43], n[10])
out.o1 = n[55]
out.o2 = n[56]
out.o3 = n[50]
out.o4 = n[15]
return out
