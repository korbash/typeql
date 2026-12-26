local ns=tq.use('products')
ns.User=tq.dimension{key = tq.Integer}
local U=ns.User:with_namespace(ns)

local t=tq.catalog{schema=ns.User,rows={{ID=1},{ID=2}}}
t.ID=U.id.key[1]
ns.Users=t
ns.User:require_storage{from = {ns.Users}}
local P=ns.User*tq.Unit
for _=3,128 do P=P*tq.Unit end
ns.Product=P
P=ns.Product
local out=P:with_namespace(tq.file_namespace('output'))
out.identifier=P[1].id.key[1]
out.role=P[128]:is(tq.Unit)
return out
