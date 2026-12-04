
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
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
n[1] = q2:coalesce(q2, D0)
n[2] = P:case{{p.c, p.e}, {p.c, p.c}}
n[3] = p.x:gt(1)
n[4] = p.b:or_(n[3])
n[5] = (p.x + 3)
n[6] = (p.y + 3)
n[7] = q:eq(J2)
n[8] = n[1]:coalesce(q, D0)
n[9] = n[7]:choose(n[7], n[7])
n[10] = q2:eq(J1)
n[11] = n[5]:coalesce(n[6], 0)
n[12] = (n[11] * 3)
n[13] = P:case{{p.b, n[12]}, default = p.x}
n[14] = n[1]:eq(J2)
n[15] = P:case{{n[7], n[6]}, default = n[11]}
n[16] = n[5]:eq(n[15])
n[17] = P:case{{n[10], n[3]}, {p.c, p.e}}
n[18] = n[17]:coalesce(n[14])
n[19] = q:eq(J2)
n[20] = n[16]:choose(n[19], n[19])
n[21] = q:coalesce(n[8], D0)
n[22] = n[11]:coalesce(n[13], 0)
n[23] = n[20]:choose(n[18], n[14])
n[24] = P:case{{p.e, n[8]}, {p.e, q2}}
n[25] = n[8]:coalesce(n[8], D0)
n[26] = p.y:coalesce(n[22], 0)
n[27] = (n[6] * 3)
n[28] = P:case{{n[2], n[27]}, default = n[15]}
n[29] = n[25]:coalesce(q2, D0)
n[30] = n[18]:eq(n[2])
n[31] = (n[28] + n[13])
n[32] = P:case{{n[30], n[28]}, default = n[5]}
n[33] = n[19]:not_()
n[34] = n[18]:choose(n[33], n[18])
n[35] = n[32]:eq(n[32])
n[36] = n[35]:and_(n[23])
n[37] = P:case{{n[33], n[33]}, {n[30], n[34]}}
n[38] = n[36]:or_(n[37])
n[39] = (n[28] + n[32])
n[40] = n[30]:or_(n[38])
n[41] = n[32]:gt(2)
n[42] = n[41]:coalesce(n[41])
n[43] = n[24]:to_month()
n[44] = n[42]:choose(n[31], n[39])
n[45] = n[8]:eq(J1)
n[46] = P:case{{n[45], n[29]}, {n[45], n[29]}}
n[47] = n[45]:coalesce(n[37])
n[48] = (n[44] - 1)
local o = m.view(P:filter(n[18]))
o.o1 = n[47]
o.o2 = n[48]
o.o3 = n[46]
o.o4 = n[2]
return o
