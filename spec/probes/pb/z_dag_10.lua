
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:not_()
n[2] = p.x:coalesce(p.x, 0)
n[3] = n[1]:not_()
n[4] = n[1]:and_(n[1])
n[5] = q:coalesce(q2, D0)
n[6] = (n[2] * 2)
n[7] = p.b:coalesce(n[1])
n[8] = (n[6] * 2)
n[9] = p.c:eq(n[7])
n[10] = q:eq(J1)
n[11] = n[7]:choose(n[3], n[4])
n[12] = n[11]:eq(n[10])
n[13] = n[5]:to_month()
n[14] = n[12]:choose(n[12], n[7])
n[15] = p.b:choose(n[13], n[13])
n[16] = n[12]:choose(n[14], n[14])
n[17] = P:case{{p.b, n[16]}, {n[16], n[12]}, default = n[11]}
n[18] = n[14]:choose(n[7], n[14])
n[19] = n[17]:or_(n[12])
n[20] = n[13]:to_month()
n[21] = n[18]:coalesce(n[17])
n[22] = n[2]:coalesce(n[8], 0)
n[23] = p.b:choose(n[21], n[21])
n[24] = n[20]:eq(J3)
n[25] = (n[22] * 3)
n[26] = n[21]:coalesce(n[9])
n[27] = n[24]:choose(n[15], n[13])
n[28] = n[8]:gt(2)
n[29] = n[24]:eq(n[24])
n[30] = p.e:not_()
n[31] = P:case{{n[26], p.x}, default = n[8]}
n[32] = n[25]:gt(4)
n[33] = n[27]:to_month()
n[34] = n[30]:eq(n[28])
n[35] = P:case{{n[26], n[22]}, default = n[31]}
n[36] = n[31]:eq(n[35])
n[37] = n[27]:coalesce(n[27], D0)
n[38] = (n[22] * 2)
n[39] = n[30]:and_(n[36])
n[40] = n[25]:gt(2)
n[41] = n[40]:and_(n[36])
n[42] = n[23]:eq(n[34])
n[43] = n[35]:eq(n[25])
n[44] = P:case{{n[40], n[43]}, {n[43], n[42]}}
n[45] = n[37]:coalesce(n[13], D0)
n[46] = P:case{{n[44], n[44]}, {n[42], n[4]}}
n[47] = (n[31] * 3)
n[48] = P:case{{n[44], n[20]}, {n[10], n[45]}}
n[49] = n[46]:coalesce(n[46])
n[50] = (n[31] - n[8])
n[51] = n[41]:and_(n[49])
n[52] = (n[50] - n[50])
n[53] = n[44]:or_(n[43])
n[54] = (n[52] * 3)
n[55] = n[46]:choose(n[16], n[43])
n[56] = n[35]:eq(p.y)
local o = m.view(P:filter(n[21]))
o.o1 = n[56]
o.o2 = n[54]
o.o3 = n[48]
o.o4 = n[14]
return o
