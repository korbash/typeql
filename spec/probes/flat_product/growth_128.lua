local ns=tq.use('products')
ns.User=tq.dimension()
local U=ns.User:with_namespace(ns)
U:declare('id',tq.Integer,{inverse=true})
local t=tq.catalog{schema=ns.User,rows={{ID=1},{ID=2}}}
t.ID=U.id
ns.Users=t
ns.User:require_storage{from = {ns.Users}}
local P=ns.User*tq.Unit
for _=3,128 do P=P*tq.Unit end
ns.Product=P
P=ns.Product
local out=P:with_namespace(tq.file_namespace('output'))
out.id=P[1].id
out.role=P[128]:is(tq.Unit)
return out
