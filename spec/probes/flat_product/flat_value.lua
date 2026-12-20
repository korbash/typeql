local ns=tq.use('products')
local A,B,C=tq.Integer,tq.String,tq.Bool
local P=(A*B)*C
ns.First=P
ns.Second=A*(B*C)
ns.Third=tq.product(A,B,C)
local own=ns.First:with_namespace(ns)
own.identifier=tq.tuple(P[1],P[2],P[3])
own.measure=P[1]+1
local flat=tq.tuple(7,'x',false)
local nested=tq.tuple(tq.tuple(7,'x'),false)
local out=tq.Unit:with_namespace(tq.file_namespace('output'))
out.belongs=flat:is(ns.Second)
out.identity=flat:as_type(ns.Third):with_namespace(ns).id.key[1]
out.measure=flat:as_type(ns.First):with_namespace(ns).measure
out.nested_belongs=nested:is(ns.Third)
out.pair=nested[1][0x2]
return out
