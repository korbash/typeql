
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:and_(p.c)
n[2] = n[1]:or_(p.e:and_(n[1]:not_()))
n[3] = n[2]:not_():choose(n[2]:eq(p.c), n[2])
n[4] = P:case{{n[3], p.e:not_()}, {n[3]:not_(), p.b}, default = n[3]:coalesce(p.e)}
n[5] = n[4]:eq(n[4]:not_()):coalesce(n[4]:and_(p.c:or_(n[4]:not_())))
n[6] = n[5]:or_(p.e:and_(n[5]:not_()))
n[7] = n[6]:not_():choose(n[6]:eq(p.c), n[6])
n[8] = P:case{{n[7], p.e:not_()}, {n[7]:not_(), p.b}, default = n[7]:coalesce(p.e)}
n[9] = n[8]:eq(n[8]:not_()):coalesce(n[8]:and_(p.c:or_(n[8]:not_())))
n[10] = n[9]:or_(p.e:and_(n[9]:not_()))
n[11] = n[10]:not_():choose(n[10]:eq(p.c), n[10])
n[12] = P:case{{n[11], p.e:not_()}, {n[11]:not_(), p.b}, default = n[11]:coalesce(p.e)}
n[13] = n[12]:eq(n[12]:not_()):coalesce(n[12]:and_(p.c:or_(n[12]:not_())))
n[14] = n[13]:or_(p.e:and_(n[13]:not_()))
n[15] = n[14]:not_():choose(n[14]:eq(p.c), n[14])
n[16] = P:case{{n[15], p.e:not_()}, {n[15]:not_(), p.b}, default = n[15]:coalesce(p.e)}
n[17] = n[16]:eq(n[16]:not_()):coalesce(n[16]:and_(p.c:or_(n[16]:not_())))
n[18] = n[17]:or_(p.e:and_(n[17]:not_()))
n[19] = n[18]:not_():choose(n[18]:eq(p.c), n[18])
n[20] = P:case{{n[19], p.e:not_()}, {n[19]:not_(), p.b}, default = n[19]:coalesce(p.e)}
n[21] = n[20]:eq(n[20]:not_()):coalesce(n[20]:and_(p.c:or_(n[20]:not_())))
n[22] = n[21]:or_(p.e:and_(n[21]:not_()))
n[23] = n[22]:not_():choose(n[22]:eq(p.c), n[22])
n[24] = P:case{{n[23], p.e:not_()}, {n[23]:not_(), p.b}, default = n[23]:coalesce(p.e)}
n[25] = n[24]:eq(n[24]:not_()):coalesce(n[24]:and_(p.c:or_(n[24]:not_())))
n[26] = n[25]:or_(p.e:and_(n[25]:not_()))
n[27] = n[26]:not_():choose(n[26]:eq(p.c), n[26])
n[28] = P:case{{n[27], p.e:not_()}, {n[27]:not_(), p.b}, default = n[27]:coalesce(p.e)}
n[29] = n[28]:eq(n[28]:not_()):coalesce(n[28]:and_(p.c:or_(n[28]:not_())))
n[30] = n[29]:or_(p.e:and_(n[29]:not_()))
n[31] = n[30]:not_():choose(n[30]:eq(p.c), n[30])
n[32] = P:case{{n[31], p.e:not_()}, {n[31]:not_(), p.b}, default = n[31]:coalesce(p.e)}
n[33] = n[32]:eq(n[32]:not_()):coalesce(n[32]:and_(p.c:or_(n[32]:not_())))
n[34] = n[33]:or_(p.e:and_(n[33]:not_()))
n[35] = n[34]:not_():choose(n[34]:eq(p.c), n[34])
n[36] = P:case{{n[35], p.e:not_()}, {n[35]:not_(), p.b}, default = n[35]:coalesce(p.e)}
n[37] = n[36]:eq(n[36]:not_()):coalesce(n[36]:and_(p.c:or_(n[36]:not_())))
n[38] = n[37]:or_(p.e:and_(n[37]:not_()))
n[39] = n[38]:not_():choose(n[38]:eq(p.c), n[38])
n[40] = P:case{{n[39], p.e:not_()}, {n[39]:not_(), p.b}, default = n[39]:coalesce(p.e)}
n[41] = n[40]:eq(n[40]:not_()):coalesce(n[40]:and_(p.c:or_(n[40]:not_())))
n[42] = n[41]:or_(p.e:and_(n[41]:not_()))
n[43] = n[42]:not_():choose(n[42]:eq(p.c), n[42])
n[44] = P:case{{n[43], p.e:not_()}, {n[43]:not_(), p.b}, default = n[43]:coalesce(p.e)}
n[45] = n[44]:eq(n[44]:not_()):coalesce(n[44]:and_(p.c:or_(n[44]:not_())))
n[46] = n[45]:or_(p.e:and_(n[45]:not_()))
n[47] = n[46]:not_():choose(n[46]:eq(p.c), n[46])
n[48] = P:case{{n[47], p.e:not_()}, {n[47]:not_(), p.b}, default = n[47]:coalesce(p.e)}
n[49] = n[48]:eq(n[48]:not_()):coalesce(n[48]:and_(p.c:or_(n[48]:not_())))
n[50] = n[49]:or_(p.e:and_(n[49]:not_()))
n[51] = n[50]:not_():choose(n[50]:eq(p.c), n[50])
n[52] = P:case{{n[51], p.e:not_()}, {n[51]:not_(), p.b}, default = n[51]:coalesce(p.e)}
n[53] = n[52]:eq(n[52]:not_()):coalesce(n[52]:and_(p.c:or_(n[52]:not_())))
n[54] = n[53]:or_(p.e:and_(n[53]:not_()))
n[55] = n[54]:not_():choose(n[54]:eq(p.c), n[54])
n[56] = P:case{{n[55], p.e:not_()}, {n[55]:not_(), p.b}, default = n[55]:coalesce(p.e)}
n[57] = n[56]:eq(n[56]:not_()):coalesce(n[56]:and_(p.c:or_(n[56]:not_())))
n[58] = n[57]:or_(p.e:and_(n[57]:not_()))
n[59] = n[58]:not_():choose(n[58]:eq(p.c), n[58])
n[60] = P:case{{n[59], p.e:not_()}, {n[59]:not_(), p.b}, default = n[59]:coalesce(p.e)}
n[61] = n[60]:eq(n[60]:not_()):coalesce(n[60]:and_(p.c:or_(n[60]:not_())))
n[62] = n[61]:or_(p.e:and_(n[61]:not_()))
n[63] = n[62]:not_():choose(n[62]:eq(p.c), n[62])
n[64] = P:case{{n[63], p.e:not_()}, {n[63]:not_(), p.b}, default = n[63]:coalesce(p.e)}
n[65] = n[64]:eq(n[64]:not_()):coalesce(n[64]:and_(p.c:or_(n[64]:not_())))
out.v = n[65]
out.nv = n[65]:not_()
return out
