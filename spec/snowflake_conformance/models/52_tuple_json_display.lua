
local s,dwh=tq.namespace('s'),tq.namespace('dwh')
tq.use(s)
local base=tq.use('probe_support').build(s,dwh)
local D,d=base('Rows',tq.Integer,{name=tq.String|nil},{{ID=1,NAME='a"\\b'},{ID=2}})
local R,r=base('References',tq.Integer,{label=tq.String},{{ID=2,LABEL='r'}})
R._value=r.label
s.Keys=tq.dimension()
local k=s.Keys:with_namespace(s)
k:declare('id',tq.product{a=tq.Integer,b=tq.String},{inverse=true})
local t=tq.catalog{schema=s.Keys,rows={{A=1,B='x'},{A=2,B='x'}}}
t.A=k.id.a;t.B=k.id.b
dwh.KEYS=t;k:require_storage{from = {dwh.KEYS}}
local out=D:with_namespace(tq.file_namespace('output'))
out.id=d.id
out.named=tq.tuple{amount=d.id,buyer=d.name}
out.positional=tq.tuple(d.id,d.name)
out.nested=tq.tuple{key=tq.tuple(d.id,false),unit=tq.unit}
out.date=tq.tuple(d.id:literal('2026-01-01',tq.Day),true)
out.mixed=d.id:eq(1):choose(tq.tuple(d.id,false),d.id)
out.references=tq.tuple(d.id:inverse(d.id),r.id:inverse(d.id))
out.role=tq.tuple{actor=d.id:eq(1):choose(d.id:inverse(d.id),r.id:inverse(d.id)),flag=true}
out.fact=tq.tuple{k=k.id:inverse(tq.tuple{a=d.id,b='x'}),z=false}
return out
