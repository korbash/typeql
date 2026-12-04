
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
n[1] = m.uo(p.k).bk:coalesce(p.k)
n[2] = m.uo(n[1]).bk:coalesce(n[1])
n[3] = m.uo(n[2]).bk:coalesce(n[2])
n[4] = m.uo(n[3]).bk:coalesce(n[3])
n[5] = m.uo(n[4]).bk:coalesce(n[4])
n[6] = m.uo(n[5]).bk:coalesce(n[5])
n[7] = m.uo(n[6]).bk:coalesce(n[6])
n[8] = m.uo(n[7]).bk:coalesce(n[7])
n[9] = m.uo(n[8]).bk:coalesce(n[8])
n[10] = m.uo(n[9]).bk:coalesce(n[9])
n[11] = m.uo(n[10]).bk:coalesce(n[10])
n[12] = m.uo(n[11]).bk:coalesce(n[11])
n[13] = m.uo(n[12]).bk:coalesce(n[12])
n[14] = m.uo(n[13]).bk:coalesce(n[13])
n[15] = m.uo(n[14]).bk:coalesce(n[14])
n[16] = m.uo(n[15]).bk:coalesce(n[15])
n[17] = m.uo(n[16]).bk:coalesce(n[16])
n[18] = m.uo(n[17]).bk:coalesce(n[17])
n[19] = m.uo(n[18]).bk:coalesce(n[18])
n[20] = m.uo(n[19]).bk:coalesce(n[19])
n[21] = m.uo(n[20]).bk:coalesce(n[20])
n[22] = m.uo(n[21]).bk:coalesce(n[21])
n[23] = m.uo(n[22]).bk:coalesce(n[22])
n[24] = m.uo(n[23]).bk:coalesce(n[23])
n[25] = m.uo(n[24]).bk:coalesce(n[24])
n[26] = m.uo(n[25]).bk:coalesce(n[25])
n[27] = m.uo(n[26]).bk:coalesce(n[26])
n[28] = m.uo(n[27]).bk:coalesce(n[27])
n[29] = m.uo(n[28]).bk:coalesce(n[28])
n[30] = m.uo(n[29]).bk:coalesce(n[29])
n[31] = m.uo(n[30]).bk:coalesce(n[30])
n[32] = m.uo(n[31]).bk:coalesce(n[31])
n[33] = m.uo(n[32]).bk:coalesce(n[32])
n[34] = m.uo(n[33]).bk:coalesce(n[33])
n[35] = m.uo(n[34]).bk:coalesce(n[34])
n[36] = m.uo(n[35]).bk:coalesce(n[35])
n[37] = m.uo(n[36]).bk:coalesce(n[36])
n[38] = m.uo(n[37]).bk:coalesce(n[37])
n[39] = m.uo(n[38]).bk:coalesce(n[38])
n[40] = m.uo(n[39]).bk:coalesce(n[39])
n[41] = m.uo(n[40]).bk:coalesce(n[40])
n[42] = m.uo(n[41]).bk:coalesce(n[41])
n[43] = m.uo(n[42]).bk:coalesce(n[42])
n[44] = m.uo(n[43]).bk:coalesce(n[43])
n[45] = m.uo(n[44]).bk:coalesce(n[44])
n[46] = m.uo(n[45]).bk:coalesce(n[45])
n[47] = m.uo(n[46]).bk:coalesce(n[46])
n[48] = m.uo(n[47]).bk:coalesce(n[47])
n[49] = m.uo(n[48]).bk:coalesce(n[48])
n[50] = m.uo(n[49]).bk:coalesce(n[49])
n[51] = m.uo(n[50]).bk:coalesce(n[50])
n[52] = m.uo(n[51]).bk:coalesce(n[51])
n[53] = m.uo(n[52]).bk:coalesce(n[52])
n[54] = m.uo(n[53]).bk:coalesce(n[53])
n[55] = m.uo(n[54]).bk:coalesce(n[54])
n[56] = m.uo(n[55]).bk:coalesce(n[55])
n[57] = m.uo(n[56]).bk:coalesce(n[56])
n[58] = m.uo(n[57]).bk:coalesce(n[57])
n[59] = m.uo(n[58]).bk:coalesce(n[58])
n[60] = m.uo(n[59]).bk:coalesce(n[59])
n[61] = m.uo(n[60]).bk:coalesce(n[60])
n[62] = m.uo(n[61]).bk:coalesce(n[61])
n[63] = m.uo(n[62]).bk:coalesce(n[62])
n[64] = m.uo(n[63]).bk:coalesce(n[63])
out.v = n[64]
out.nm = m.uo(n[64]).name
return out
