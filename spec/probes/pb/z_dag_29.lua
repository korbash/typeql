
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.c:eq(p.e)
n[2] = p.x:coalesce(p.x, 0)
n[3] = (n[2] * 2)
n[4] = P:case{{p.e, p.e}, {p.c, p.c}}
n[5] = p.c:coalesce(n[4])
n[6] = n[1]:choose(q2, q2)
n[7] = n[5]:choose(p.c, p.e)
n[8] = n[2]:eq(n[3])
n[9] = p.b:or_(n[8])
n[10] = n[7]:not_()
n[11] = q2:to_month()
n[12] = n[9]:or_(n[8])
n[13] = n[5]:coalesce(n[12])
n[14] = n[7]:coalesce(n[7])
n[15] = n[5]:not_()
n[16] = (p.y - 2)
n[17] = n[14]:choose(n[11], q)
n[18] = n[14]:choose(n[17], n[6])
n[19] = n[6]:coalesce(n[6], D0)
n[20] = (p.y + p.x)
n[21] = n[6]:coalesce(n[19], D0)
n[22] = n[17]:coalesce(n[19], D0)
n[23] = n[12]:or_(p.c)
n[24] = P:case{{n[23], n[18]}, {n[15], n[22]}}
n[25] = n[15]:eq(n[15])
n[26] = P:case{{n[4], n[18]}, {n[9], n[19]}}
n[27] = n[20]:gt(1)
n[28] = n[14]:choose(n[13], n[10])
n[29] = p.c:and_(n[28])
n[30] = (n[16] + n[3])
n[31] = n[30]:gt(0)
n[32] = n[24]:eq(J3)
n[33] = n[29]:coalesce(n[13])
n[34] = n[20]:gt(1)
n[35] = n[34]:choose(n[33], p.c)
n[36] = n[20]:gt(4)
n[37] = n[26]:coalesce(n[19], D0)
n[38] = n[37]:eq(J1)
n[39] = (n[30] * 2)
n[40] = n[36]:not_()
n[41] = n[34]:choose(p.x, n[39])
n[42] = n[34]:and_(n[40])
n[43] = P:case{{n[36], n[36]}, {n[42], n[40]}}
n[44] = n[42]:not_()
n[45] = (n[16] * 2)
n[46] = n[40]:coalesce(n[43])
n[47] = P:case{{n[46], n[46]}, {n[46], n[46]}}
n[48] = n[47]:choose(n[26], n[26])
out.o1 = n[47]
out.o2 = n[45]
out.o3 = n[48]
out.o4 = n[32]
return out
