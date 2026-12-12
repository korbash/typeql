local ns=tq.use('products')
ns.User=tq.dimension()
local U=ns.User:with_namespace(ns)
U:declare('id',tq.product(tq.Integer,tq.String),{inverse=true})
local t=tq.catalog{schema=ns.User,rows={{A=7,B='user'}}}
t.A=U.id[1]
t.B=U.id[2]
ns.Users=t
ns.User:require_storage{from = {ns.Users}}
ns:with_fields_in(ns).Named=tq.product{flag=tq.Bool,tag=tq.String}
local P=tq.product(ns.Named,ns.User,tq.Unit)
local user=U.id:inverse(tq.tuple(7,'user'))
local fact=tq.tuple(tq.tuple{flag=false,tag='named'},user,tq.unit)
local out=tq.Unit:with_namespace(tq.file_namespace('output'))
out.belongs=fact:is(P)
out.named=fact[1].tag
out.user=fact[2].id[2]
return out
