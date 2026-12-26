local factory = tq.use("scan_variants")
local i = factory.item(false)
local out = i:with_namespace(tq.namespace("out"))
out.identifier = i.id.key[1]
out.score = i.score
return out
