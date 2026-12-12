local factory = tq.use("scan_variants")
local out = factory.lookup(false)
return out.score:image{"score"}
