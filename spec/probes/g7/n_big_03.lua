
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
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
n[1] = p.e:choose(p.y, p.x)
n[2] = p.c:and_(p.b)
n[3] = n[2]:not_()
n[4] = p.e:choose(n[1], p.x)
n[5] = q2:eq(J1)
n[6] = P:case{{n[5], p.c}, {n[2], p.e}}
n[7] = P:case{{n[5], p.x}, default = n[4]}
n[8] = (n[7] + 1)
n[9] = n[6]:choose(n[8], n[4])
n[10] = (n[9] * 3)
n[11] = n[6]:choose(n[6], n[6])
n[12] = n[11]:choose(n[11], n[11])
n[13] = q:coalesce(q, D0)
n[14] = (n[7] - n[7])
n[15] = (n[14] * 2)
n[16] = n[11]:choose(n[13], q)
n[17] = n[12]:not_()
n[18] = n[5]:choose(q, n[16])
n[19] = n[18]:eq(J2)
n[20] = n[12]:choose(q2, n[13])
n[21] = n[11]:or_(n[12])
n[22] = n[20]:coalesce(q2, D0)
n[23] = n[13]:to_month()
n[24] = n[23]:coalesce(n[16], D0)
n[25] = n[21]:choose(n[16], n[20])
n[26] = n[21]:not_()
n[27] = n[8]:gt(-2)
n[28] = n[17]:choose(n[19], n[5])
n[29] = P:case{{n[28], n[28]}, {p.e, n[28]}}
n[30] = n[25]:to_month()
n[31] = (p.y + n[9])
n[32] = q:eq(J2)
n[33] = n[32]:and_(n[29])
n[34] = n[21]:eq(n[27])
n[35] = n[34]:and_(n[28])
n[36] = n[35]:eq(n[34])
n[37] = n[24]:to_month()
n[38] = q2:coalesce(n[23], D0)
n[39] = n[35]:or_(p.b)
n[40] = n[5]:and_(n[39])
n[41] = n[9]:gt(2)
n[42] = p.b:or_(n[40])
n[43] = n[31]:gt(3)
n[44] = n[43]:eq(n[41])
n[45] = n[44]:choose(n[37], n[25])
n[46] = n[42]:not_()
n[47] = n[45]:eq(J2)
n[48] = n[25]:to_month()
n[49] = n[48]:coalesce(n[30], D0)
n[50] = n[48]:to_month()
n[51] = n[47]:not_()
n[52] = n[33]:coalesce(p.c)
n[53] = n[46]:choose(n[34], n[34])
n[54] = (n[14] + n[10])
n[55] = n[14]:gt(-2)
n[56] = n[22]:eq(J1)
n[57] = n[15]:coalesce(n[54], 0)
n[58] = n[48]:to_month()
n[59] = n[49]:coalesce(n[50], D0)
n[60] = P:case{{n[52], n[16]}, {n[51], n[37]}}
n[61] = n[5]:choose(n[55], n[42])
n[62] = n[59]:to_month()
n[63] = (n[10] * 3)
n[64] = n[63]:coalesce(n[63], 0)
out.o1 = n[61]
out.o2 = n[64]
out.o3 = n[62]
out.o4 = n[40]
return out
