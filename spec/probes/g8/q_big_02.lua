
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
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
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
n[1] = P:case{{p.e, q2}, {p.b, q2}}
n[2] = p.b:coalesce(p.e)
n[3] = p.c:and_(p.e)
n[4] = p.e:eq(n[2])
n[5] = n[3]:choose(n[1], n[1])
n[6] = p.x:eq(p.y)
n[7] = P:case{{p.e, q2}, {n[4], n[1]}}
n[8] = n[6]:coalesce(p.e)
n[9] = p.x:eq(p.y)
n[10] = P:case{{n[9], n[1]}, {p.c, n[1]}}
n[11] = P:case{{n[2], n[6]}, {n[9], n[6]}, default = n[8]}
n[12] = n[5]:eq(J2)
n[13] = (p.x * 2)
n[14] = n[9]:coalesce(n[4])
n[15] = n[10]:to_month()
n[16] = n[14]:choose(n[9], n[14])
n[17] = n[13]:eq(n[13])
n[18] = n[2]:not_()
n[19] = q2:to_month()
n[20] = n[13]:gt(1)
n[21] = n[20]:choose(p.y, n[13])
n[22] = n[18]:choose(n[5], n[19])
n[23] = (n[13] - 2)
n[24] = (n[21] * 2)
n[25] = P:case{{n[20], n[24]}, default = p.y}
n[26] = n[20]:coalesce(n[20])
n[27] = n[21]:gt(1)
n[28] = n[15]:coalesce(n[7], D0)
n[29] = (n[13] + n[25])
n[30] = n[26]:choose(n[29], n[29])
n[31] = n[20]:choose(n[20], n[27])
n[32] = n[28]:coalesce(n[28], D0)
n[33] = n[18]:and_(n[31])
n[34] = (n[24] + n[21])
n[35] = P:case{{n[31], n[33]}, {n[4], n[33]}}
n[36] = n[31]:not_()
n[37] = n[31]:choose(n[14], n[12])
n[38] = P:case{{n[27], n[34]}, default = p.y}
n[39] = n[31]:choose(n[33], n[27])
n[40] = (n[25] * 3)
n[41] = n[40]:gt(-2)
n[42] = n[36]:eq(n[41])
n[43] = n[35]:choose(n[39], n[42])
n[44] = n[38]:coalesce(n[40], 0)
n[45] = n[32]:coalesce(n[15], D0)
n[46] = n[43]:choose(n[32], n[32])
n[47] = n[43]:eq(n[8])
n[48] = n[32]:to_month()
n[49] = (n[38] - 2)
n[50] = (n[49] * 3)
n[51] = n[47]:or_(n[42])
n[52] = n[46]:to_month()
n[53] = n[43]:choose(n[41], n[51])
n[54] = n[51]:or_(n[43])
n[55] = n[43]:not_()
n[56] = n[52]:coalesce(n[46], D0)
local o = m.view(P:filter(n[18]))
o.o1 = n[55]
o.o2 = n[50]
o.o3 = n[56]
o.o4 = n[18]
return o
