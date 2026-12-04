
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.b, p.e}, {p.e, p.b}}
n[2] = q2:coalesce(q, D0)
n[3] = p.b:choose(n[2], n[2])
n[4] = p.x:coalesce(p.x, 0)
n[5] = p.c:eq(p.b)
n[6] = p.e:choose(n[2], n[3])
n[7] = P:case{{n[5], p.c}, {n[5], n[5]}}
n[8] = n[7]:eq(n[7])
n[9] = n[8]:choose(n[6], n[2])
n[10] = n[9]:coalesce(n[3], D0)
n[11] = P:case{{n[7], q}, {p.c, n[9]}}
n[12] = (p.y - 1)
n[13] = n[8]:eq(n[8])
n[14] = n[8]:choose(n[2], q2)
n[15] = (p.y + 3)
n[16] = n[3]:coalesce(n[14], D0)
n[17] = n[5]:choose(n[13], n[7])
n[18] = n[8]:choose(n[17], n[1])
n[19] = n[12]:coalesce(n[15], 0)
n[20] = n[13]:and_(n[7])
n[21] = P:case{{n[18], p.x}, default = p.x}
n[22] = n[14]:to_month()
n[23] = P:case{{p.c, n[6]}, {n[18], n[22]}}
n[24] = n[13]:choose(n[14], n[14])
n[25] = n[24]:eq(J2)
n[26] = n[17]:not_()
n[27] = P:case{{n[18], n[22]}, {n[25], n[14]}}
n[28] = n[20]:choose(n[25], n[18])
n[29] = n[21]:eq(n[19])
n[30] = P:case{{n[26], n[25]}, {n[29], n[20]}}
n[31] = n[12]:eq(n[21])
n[32] = n[31]:or_(n[30])
n[33] = (p.y * 3)
n[34] = n[32]:eq(n[32])
n[35] = n[11]:coalesce(q2, D0)
n[36] = n[33]:eq(n[4])
n[37] = n[29]:choose(n[27], n[35])
n[38] = P:case{{n[29], n[1]}, {n[31], n[29]}}
n[39] = n[32]:choose(n[38], n[38])
n[40] = n[39]:or_(n[36])
n[41] = p.b:choose(n[18], n[40])
n[42] = n[33]:gt(4)
n[43] = n[41]:and_(n[38])
n[44] = P:case{{n[43], n[15]}, default = n[19]}
n[45] = n[43]:eq(n[40])
n[46] = n[45]:choose(n[37], n[22])
n[47] = P:case{{n[45], n[21]}, default = n[44]}
n[48] = P:case{{n[39], n[23]}, {n[45], n[37]}}
n[49] = (n[21] * 3)
n[50] = P:case{{n[43], n[24]}, {n[45], n[37]}}
n[51] = n[43]:choose(n[12], n[33])
n[52] = n[2]:eq(J2)
n[53] = n[52]:eq(n[42])
n[54] = n[27]:coalesce(n[50], D0)
n[55] = n[53]:eq(p.e)
n[56] = n[43]:and_(n[52])
n[57] = n[34]:choose(n[35], n[50])
n[58] = n[45]:or_(n[56])
n[59] = n[31]:choose(n[57], n[14])
n[60] = P:case{{n[53], n[33]}, default = n[21]}
n[61] = n[52]:choose(n[59], n[54])
n[62] = n[55]:choose(n[49], n[51])
n[63] = n[52]:eq(n[56])
n[64] = P:case{{n[63], n[49]}, default = p.y}
local o = m.view(P:filter(n[42]))
o.o1 = n[63]
o.o2 = n[64]
o.o3 = n[61]
o.o4 = n[38]
return o
