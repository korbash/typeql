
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
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.e, p.y}, default = p.y}
n[2] = p.x:gt(-2)
n[3] = n[2]:and_(p.c)
n[4] = q2:eq(J1)
n[5] = (p.x + n[1])
n[6] = n[5]:gt(2)
n[7] = p.y:gt(0)
n[8] = q2:eq(J2)
n[9] = p.b:choose(q2, q)
n[10] = q2:coalesce(q2, D0)
n[11] = n[4]:choose(q, n[10])
n[12] = P:case{{n[2], n[5]}, default = p.x}
n[13] = (n[12] + 3)
n[14] = q:to_month()
n[15] = n[5]:coalesce(n[12], 0)
n[16] = n[8]:and_(n[3])
n[17] = n[6]:and_(n[7])
n[18] = n[14]:coalesce(n[9], D0)
n[19] = n[7]:coalesce(n[17])
n[20] = P:case{{n[8], n[15]}, default = n[15]}
n[21] = n[19]:and_(n[7])
n[22] = q:coalesce(n[11], D0)
n[23] = n[21]:coalesce(n[17])
n[24] = n[21]:choose(n[9], q2)
n[25] = P:case{{n[23], n[6]}, {n[7], n[16]}, default = n[19]}
n[26] = n[7]:choose(n[14], q)
n[27] = n[5]:eq(n[20])
n[28] = n[21]:choose(n[25], n[23])
n[29] = n[25]:not_()
n[30] = n[15]:eq(n[20])
n[31] = n[30]:coalesce(n[30])
n[32] = n[23]:choose(n[26], n[24])
n[33] = n[31]:not_()
n[34] = n[32]:coalesce(n[26], D0)
n[35] = n[31]:choose(n[34], n[34])
n[36] = n[23]:not_()
n[37] = n[36]:eq(n[33])
n[38] = (n[20] + n[1])
n[39] = n[2]:choose(n[5], n[38])
n[40] = n[35]:eq(J2)
n[41] = n[24]:to_month()
n[42] = n[21]:and_(n[36])
n[43] = n[42]:choose(n[24], n[41])
n[44] = P:case{{n[40], n[39]}, default = n[39]}
n[45] = n[42]:choose(n[43], n[32])
n[46] = n[35]:to_month()
n[47] = P:case{{n[16], n[45]}, {n[42], n[46]}}
n[48] = (n[39] - n[20])
out.o1 = n[42]
out.o2 = n[48]
out.o3 = n[47]
out.o4 = n[27]
return out
