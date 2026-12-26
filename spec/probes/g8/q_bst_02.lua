
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.x:lag{partition_by = p.g, order_by = p.id.key[1]}
n[2] = P:case{{p.e, q2}}:max{by = p.g}:at(p.g)
n[3] = p.b:or_(p.c)
n[4] = P:case{{p.b, n[2]}, {p.e, q2}}
n[5] = n[3]:and_(n[3])
n[6] = (n[1] + p.x)
n[7] = n[5]:choose(n[4], n[4])
n[8] = (p.y + n[6])
n[9] = p.e:choose(n[5], n[5])
n[10] = n[9]:eq(n[3])
n[11] = p.b:coalesce(n[10])
n[12] = n[6]:coalesce(p.x, 0)
n[13] = n[11]:and_(n[5])
n[14] = n[9]:choose(q, n[7])
n[15] = (n[1] + 1)
n[16] = P:case{{n[13], n[14]}, {n[13], q2}}
n[17] = n[11]:or_(n[5])
n[18] = n[17]:choose(n[17], n[17])
n[19] = n[14]:eq(J2)
n[20] = n[7]:coalesce(n[2], D0)
n[21] = n[3]:and_(n[10])
n[22] = n[18]:and_(n[11])
n[23] = n[18]:not_()
n[24] = p.y:lag{order_by = p.id.key[1]}
n[25] = n[15]:gt(-1)
n[26] = n[1]:eq(n[6])
n[27] = n[26]:or_(n[26])
n[28] = (n[24] - 3)
n[29] = n[25]:choose(n[6], n[1])
n[30] = P:case{{n[11], q2}, {n[23], n[20]}}
n[31] = n[19]:choose(n[12], n[28])
n[32] = n[27]:eq(n[22])
n[33] = n[15]:gt(0)
n[34] = P:case{{n[26], n[25]}, {n[33], n[33]}, default = n[27]}
n[35] = (n[29] + 3)
n[36] = n[24]:sum{by = p.g}:at(p.g)
n[37] = P:case{{n[34], n[26]}, {n[34], n[34]}}
n[38] = (n[8] + n[35])
n[39] = n[26]:and_(n[34])
n[40] = n[34]:eq(n[39])
n[41] = n[21]:choose(n[16], n[14])
n[42] = n[41]:eq(J1)
n[43] = n[3]:choose(n[41], n[7])
n[44] = n[1]:eq(p.y)
n[45] = n[35]:gt(0)
n[46] = P:case{{n[37], n[34]}, {n[44], n[23]}, default = n[37]}
n[47] = n[46]:and_(n[19])
n[48] = (n[35] - 1)
n[49] = n[27]:coalesce(n[46])
n[50] = n[6]:gt(4)
n[51] = (n[48] - 3)
n[52] = n[46]:choose(n[50], n[50])
out.o1 = n[52]
out.o2 = n[51]
out.o3 = n[43]
out.o4 = n[39]
return out
