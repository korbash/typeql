local _, _, _, triple, pair = tq.use("tuple_role_probes").build()
return tq.one_of{triple:image(), pair:image()}
