local ns=tq.use('products')
ns.User=tq.dimension{key = tq.Integer}
local U=ns.User:with_namespace(ns)

local t=tq.catalog{schema=ns.User,rows={{ID=1},{ID=2}}}
t.ID=U.id.key[1]
ns.Users=t
ns.User:require_storage{from = {ns.Users}}
ns.Product=ns.User*ns.User*ns.User
local P=ns.Product
local out=P:with_namespace(tq.file_namespace('output'))
out.first=P[1].id.key[1]
out.second=P[2].id.key[1]
out.third=P[3].id.key[1]
return out
