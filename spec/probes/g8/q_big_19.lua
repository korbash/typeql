
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:choose(q2, q)
n[2] = p.b:choose(q2, q2)
n[3] = q:to_month()
n[4] = p.e:and_(p.e)
n[5] = p.y:eq(p.y)
n[6] = p.b:or_(n[5])
n[7] = n[3]:eq(J3)
n[8] = n[7]:choose(n[7], p.c)
n[9] = n[2]:eq(J2)
n[10] = p.y:coalesce(p.x, 0)
n[11] = n[8]:or_(n[9])
n[12] = n[10]:eq(p.y)
n[13] = p.x:gt(4)
n[14] = P:case{{n[9], p.x}, default = p.y}
n[15] = P:case{{n[12], p.y}, default = n[14]}
n[16] = n[8]:choose(n[1], q)
n[17] = n[13]:coalesce(n[11])
n[18] = n[2]:coalesce(q2, D0)
n[19] = n[14]:gt(-1)
n[20] = n[19]:choose(n[3], n[1])
n[21] = n[20]:coalesce(n[20], D0)
n[22] = n[21]:eq(J1)
n[23] = n[17]:or_(n[5])
n[24] = n[17]:choose(n[17], n[12])
n[25] = (n[14] * 2)
n[26] = n[22]:not_()
n[27] = n[26]:eq(n[22])
n[28] = p.x:gt(3)
n[29] = n[27]:or_(n[24])
n[30] = n[15]:gt(2)
n[31] = n[30]:choose(n[20], n[21])
n[32] = n[26]:choose(n[25], p.y)
n[33] = n[30]:choose(n[18], n[31])
n[34] = P:case{{n[29], n[20]}, {n[27], n[16]}}
n[35] = n[24]:choose(n[21], n[1])
n[36] = n[10]:gt(-2)
n[37] = P:case{{n[36], n[17]}, {n[36], n[36]}}
n[38] = n[36]:coalesce(n[36])
n[39] = n[38]:not_()
n[40] = n[25]:coalesce(n[32], 0)
n[41] = n[21]:coalesce(n[20], D0)
n[42] = n[41]:coalesce(n[35], D0)
n[43] = (n[40] * 2)
n[44] = n[43]:coalesce(n[25], 0)
n[45] = n[23]:choose(n[33], n[42])
n[46] = n[36]:choose(n[30], n[37])
n[47] = n[39]:or_(n[8])
n[48] = n[47]:choose(n[44], n[10])
n[49] = n[44]:gt(4)
n[50] = n[34]:to_month()
n[51] = n[38]:choose(n[35], q)
n[52] = n[47]:eq(p.c)
n[53] = n[47]:and_(n[46])
n[54] = (p.x - n[40])
n[55] = n[47]:and_(n[52])
n[56] = n[45]:to_month()
n[57] = n[49]:eq(n[55])
n[58] = P:case{{n[47], n[40]}, default = n[44]}
n[59] = n[5]:not_()
n[60] = n[10]:gt(-2)
n[61] = (n[32] * 2)
n[62] = n[41]:to_month()
n[63] = n[33]:eq(J1)
n[64] = n[55]:choose(n[53], n[60])
local o = m.view(P:filter(n[4]))
o.o1 = n[64]
o.o2 = n[61]
o.o3 = n[62]
o.o4 = n[55]
return o
