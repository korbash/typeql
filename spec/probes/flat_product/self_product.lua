local ns=tq.use('products')
ns.User=tq.dimension()
local U=ns.User:with_namespace(ns)
U:declare('id',tq.Integer,{inverse=true})
local t=tq.catalog{schema=ns.User,rows={{ID=1},{ID=2}}}
t.ID=U.id
ns.Users=t
ns.User:require_storage{from = {ns.Users}}
ns.Product=ns.User*ns.User*ns.User
local P=ns.Product
local out=P:with_namespace(tq.file_namespace('output'))
out.first=P[1].id
out.second=P[2].id
out.third=P[3].id
return out
