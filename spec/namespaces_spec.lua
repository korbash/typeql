local tq=require('typeql')
local D=require('typeql.dimensions.core')
local N=require('typeql.namespaces')
local I=require('typeql.inspection')
local expect=require('spec.native_support')
local function model()
  local p=tq.project()
  local raw,core=p:namespace('raw'),p:namespace('core')
  require('spec.namespace_sources_fixture').declare(p,raw)
  require('spec.namespace_fixture').declare(p,raw,core,{raw.Items,raw.Archive})
  return p,raw,core
end
local function named(list,name)
  for _,entry in ipairs(list) do if entry.name==name then return entry end end
  error('missing entry '..name)
end
describe('Project namespaces',function()
  it('retains each same-name export origin when type cells are shared and replay order changes',function()
    local function build(reverse)
      local p=tq.project();local left,right=p:namespace('left'),p:namespace('right')
      local function bind_left() left.Code=tq.String:named('Code') end
      local function bind_right() right.Code=tq.String:named('Code') end
      if reverse then bind_right();bind_left() else bind_left();bind_right() end
      local catalog=N.catalog(p)
      local a=named(named(catalog,'left').exports,'Code')
      local b=named(named(catalog,'right').exports,'Code')
      expect.truthy(a.exportDefinition.line~=b.exportDefinition.line)
      expect.equal(tq.type_of(left.Code),tq.type_of(right.Code))
      return a.exportDefinition,b.exportDefinition
    end
    local a,b=build(false);local c,d=build(true)
    expect.equal(a.path,c.path);expect.equal(a.line,c.line)
    expect.equal(b.path,d.path);expect.equal(b.line,d.line)
  end)
  it('keeps row columns ahead of same-name namespace qualifiers',function()
    local p=tq.project()
    local imports=tq.use{p:namespace('raw')}
    local rows=p:catalog{name='ColumnNamespaceRows',metrics={
      raw=tq.returns(tq.String),amount=tq.returns(tq.Number),
    },rows={{raw='sample',amount=3}}}
    D.scope.with({values={imports=imports}},function()
      local selected=rows:filter(rows.amount:gt(0))
      expect.equal(tq.type_of(selected.raw),tq.String)
      local result=selected:assign{doubled=selected.amount*2}
      expect.equal(tq.type_of(result.raw),tq.String)
      expect.contains(p:compile_sql(result),'"raw"')
    end)
  end)
  it('creates stable project namespaces and validates names and values',function()
    local p=tq.project()
    local core=p:namespace('core')
    expect.truthy(rawequal(core,p:namespace('core')))
    expect.equal(core.absent,nil)
    expect.equal(#N.catalog(p),1)
    expect.raises('identifier',function() p:namespace('bad.name') end)
    expect.raises('identifier',function() p:namespace(nil) end)
    expect.raises('identifier',function() core['bad.name']=tq.Number end)
    expect.raises('identifier',function() core[1]=tq.Number end)
    for _,invalid in ipairs{false,1,'value',{},p,core} do
      expect.raises('dimensions, metrics or functions',function() core.invalid=invalid end)
    end
    expect.raises('dimensions, metrics or functions',function() core.invalid=nil end)
    expect.equal(core.invalid,nil)
    expect.equal(#N.catalog(p)[1].exports,0)
    core.Number=tq.Number
    expect.equal(core.Number,tq.Number)
    local members={};for name,value in pairs(core) do members[name]=value end
    expect.equal(members.Number,tq.Number)
  end)
  it('publishes dimensions, metrics and functions directly to inspection and imports',function()
    local p,raw,core=model()
    local registry={project=p}
    local R=require('typeql.inspection_registry')
    expect.truthy(rawequal(R.resolve(registry,'namespaces.core.Items'),core.Items))
    expect.truthy(rawequal(R.resolve(registry,'namespaces.core.double'),core.double))
    expect.equal(R.resolve(registry,'namespaces.core.query'),core.query)
    local catalog=N.catalog(p)
    local exports=named(catalog,'core').exports
    expect.equal(named(exports,'Items').kind,'dimension')
    expect.equal(named(exports,'double').kind,'metric')
    expect.equal(named(exports,'query').kind,'function')
    expect.equal(named(catalog,'core').functionCount,1)
    local context=I.add_registry(I.context(p),registry)
    expect.equal(context.registryPaths['namespaces.raw.Items'],raw.Items)
    local doc=I.describe(core.double,{context=context})
    expect.equal(doc.description,'Twice the amount.')
    expect.contains(I.definition(core.double).path,'spec/namespace_fixture.lua')
    expect.contains(I.definition(core.query).path,'spec/namespace_fixture.lua')
    local exported=named(exports,'double')
    expect.contains(exported.exportDefinition.path,'spec/namespace_fixture.lua')
    local file=assert(io.open(exported.exportDefinition.path,'r'))
    local lines={};for line in file:lines() do lines[#lines+1]=line end;file:close()
    -- Lua runs __newindex on the final line of a multiline assignment.
    expect.contains(table.concat(lines,'\n',exported.exportDefinition.line-2,exported.exportDefinition.line),'semantic.double=')
    local use=tq.use{core}
    expect.truthy(rawequal(use.Items,core.Items))
    expect.truthy(rawequal(use.double,core.double))
    expect.equal(use.query,core.query)
    expect.contains(tq.compile_sql(core.query()),'UNION ALL')
    expect.truthy(tq.compile_sql(raw.Items.double))
  end)
  it('shares registration with export and reports the first binding on every replacement',function()
    local p=tq.project()
    local ns=p:namespace('core')
    local first_line=debug.getinfo(1,'l').currentline+1
    ns.Value=tq.Number
    local revision=N.revision(p)
    p:export{core={Value=tq.Number,Text=tq.String}}
    ns.Value=tq.Number -- Re-registering the same object is harmless.
    expect.equal(N.revision(p),revision+1)
    local function duplicate(callback,name,line)
      local before=N.revision(p)
      local ok,message=pcall(callback)
      expect.falsy(ok)
      expect.contains(message,'duplicate export core.'..name)
      expect.contains(message,'spec/namespaces_spec.lua:'..line)
      expect.equal(N.revision(p),before)
    end
    duplicate(function() ns.Value=tq.String end,'Value',first_line)
    duplicate(function() ns.Value=nil end,'Value',first_line)
    duplicate(function() p:export{core={Value=tq.String}} end,'Value',first_line)
    expect.equal(ns.Value,tq.Number)
    local text=named(N.catalog(p)[1].exports,'Text')
    duplicate(function() ns.Text=tq.Number end,'Text',text.exportDefinition.line)
    expect.contains(text.exportDefinition.path,'spec/namespaces_spec.lua')
    expect.equal(ns.Text,tq.String)
  end)
  it('resolves completion, documentation and source definitions through the LSP adapters',function()
    local paths=require('typeql.paths')
    local source="local m=require('spec.namespace_fixture').model()\nlocal core=m.project:namespace('core')\nlocal value=core.double\n"
    local request={uri=paths.to_uri(paths.absolute('spec/namespace_buffer.lua')),source=source,
      position={line=2,character=18},syntax={role='field',receiver='core',expression='core.double',prefix='',
        identifier={name='double'},line_start_offset=assert(source:find('local value',1,true))}}
    local completion=require('typeql.lsp.completion').evaluate(request)
    local found={};for _,item in ipairs(completion.items) do found[item.label]=true end
    expect.truthy(found.Items);expect.truthy(found.double);expect.truthy(found.query)
    local hover=require('typeql.lsp.hover').evaluate(request)
    expect.contains(hover.contents.value,'Twice the amount.')
    local definition=require('typeql.lsp.definition').evaluate(request)
    expect.contains(paths.from_uri(definition.uri),'spec/namespace_fixture.lua')
    local p,raw,core=model()
    expect.equal(definition.range.start.line,I.definition(core.double).line-1)
  end)
  it('instantiates one required module independently for different projects',function()
    local module=require('spec.namespace_fixture')
    local first,raw1,core1=model()
    local second,raw2,core2=model()
    expect.equal(require('spec.namespace_fixture'),module)
    expect.falsy(rawequal(core1,core2))
    expect.falsy(rawequal(raw1.Items,raw2.Items))
    expect.falsy(rawequal(core1.double,core2.double))
    expect.equal(D.state(core1.double).project,first)
    expect.equal(D.state(core2.double).project,second)
    core1.only_here=tq.Number
    expect.equal(core2.only_here,nil)
    expect.equal(tq.use{core2}.only_here,nil)
    expect.raises('different projects',function() tq.use{core1,core2} end)
    expect.truthy(tq.compile_sql(core1.query()))
    expect.truthy(tq.compile_sql(core2.query()))
  end)
  it('refreshes imports and declaration indexes after direct registration',function()
    local p=tq.project()
    local raw,core=p:namespace('raw'),p:namespace('core')
    p:import_namespaces{core={'raw'}}
    local use=tq.use{core}
    local context={values={use=use}}
    local before=N.import_index(context)
    expect.equal(use.double,nil)
    require('spec.namespace_sources_fixture').declare(p,raw)
    require('spec.namespace_fixture').declare(p,raw,core,{raw.Items,raw.Archive})
    expect.truthy(rawequal(use.Items,core.Items))
    expect.truthy(rawequal(use.double,core.double))
    expect.falsy(rawequal(before,N.import_index(context)))
    expect.equal(#D.scope.candidates(context,'core.double'),1)
    expect.equal(N.import_index(context).by_name['raw.Items.amount'][1].namespace,'raw')
    D.scope.with(context,function()
      expect.equal(tq.type_of(raw.Items.double),tq.Number)
    end)
  end)
  it('preserves inherited provenance, precedence and qualified metric resolution',function()
    local p=tq.project()
    local Row=p:dimension('NamespaceResolutionRow')
    local raw,core,report=p:namespace('raw'),p:namespace('core'),p:namespace('report')
    raw.Row=Row
    raw.value=p:metric(Row,'value',tq.Number)
    core.value=p:metric(Row,'value',tq.String)
    p:import_namespaces{report={'raw'}}
    report.Row=Row
    report.inherited=raw.value
    local use=tq.use{report,core}
    expect.equal(use.value,core.value) -- Direct namespaces precede inherited ones.
    local context={values={use=use}}
    D.scope.with(context,function()
      expect.equal(tq.type_of(Row.raw.value),tq.Number)
      expect.equal(tq.type_of(Row.core.value),tq.String)
    end)
    local aliases=N.aliases(raw.value,context)
    expect.equal(aliases[1].namespace,'raw')
    local inherited=named(N.catalog(p),'report')
    expect.equal(inherited.metricCount,0)
    local ambiguous=tq.use{raw,core}
    expect.raises('ambiguous export value',function() return ambiguous.value end)
    expect.equal(ambiguous.raw.value,raw.value)
    expect.equal(ambiguous.core.value,core.value)
  end)
end)
