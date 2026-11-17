local tq=require('typeql')
local D=require('typeql.dimensions.core')
local N=require('typeql.namespaces')
local I=require('typeql.inspection')
local expect=require('spec.native_support')
local S=require('typeql.dimensions.set')
local fixture=require('spec.namespace_fixture')
local sources=require('spec.namespace_sources_fixture')
-- Imports belong to this definition file, including its test callbacks. Each
-- family uses distinct public names so the file has no accidental candidates.
tq.use('NamespaceCompound', {prefix='compound_'})
tq.use('NamespaceLate', {prefix='late_'})
tq.use('NamespaceResolutionRaw', {prefix='raw_'})
tq.use('NamespaceResolutionCore', {prefix='core_'})
tq.use('NamespaceResolutionReport', {prefix='report_'})
tq.use('NamespaceResolutionReport', {only={'value'},rename={value='conflicting_value'}})
tq.use('NamespaceResolutionCore', {only={'value'},rename={value='conflicting_value'}})
local function named(list,name)
  for _,entry in ipairs(list) do if entry.name==name then return entry end end
  error('missing entry '..name)
end
describe('Namespaces',function()
  it.skip('retains shared type origins and rejects repeated factory exports',"step 4: 4.4 retained behavior requires target declaration API",function()
    local left,right=tq.namespace('NamespaceOriginLeft'),tq.namespace('NamespaceOriginRight')
    local function bind_left() left.Code=tq.String end
    local function bind_right() right.Code=tq.String end
    local function build(reverse)
      if reverse then bind_right();bind_left() else bind_left();bind_right() end
      local catalog=N.catalog()
      local a=named(named(catalog,'NamespaceOriginLeft').exports,'Code')
      local b=named(named(catalog,'NamespaceOriginRight').exports,'Code')
      expect.truthy(a.definition.line~=b.definition.line)
      expect.equal(N.semantic_id(left.Code),N.semantic_id(right.Code))
      expect.equal(tq.import('NamespaceOriginLeft','Code'),tq.String)
      expect.equal(tq.import('NamespaceOriginRight','Code'),tq.String)
      return a.definition,b.definition
    end
    local a,b=build(false)
    expect.raises('duplicate export NamespaceOriginRight.Code',function() build(true) end)
    expect.contains(a.path,'spec/namespaces_spec.lua')
    expect.contains(b.path,'spec/namespaces_spec.lua')
    right.OtherCode=right.Code
    expect.equal(N.semantic_id(right.OtherCode),N.semantic_id(right.Code))
  end)
  it.skip('keeps row columns ahead of same-name namespace qualifiers',"step 5: physical catalog, filter, assignment and SQL bindings",function()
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
  it.skip('creates stable global namespaces and validates names and values',"step 4: 4.4 retained behavior requires target declaration API",function()
    local core=tq.namespace('NamespaceValidation')
    expect.truthy(rawequal(core,tq.namespace('NamespaceValidation')))
    expect.truthy(rawequal(core,tq.ns('NamespaceValidation')))
    expect.equal(core.absent,nil)
    expect.equal(#named(N.catalog(),'NamespaceValidation').exports,0)
    for _,invalid in ipairs{false,1,{}} do
      expect.raises('non-empty string',function() tq.namespace(invalid) end)
    end
    expect.raises('non-empty string',function() tq.namespace(nil) end)
    expect.raises('non-empty string',function() tq.namespace('') end)
    expect.raises('non-empty string',function() tq.namespace('bad\0name') end)
    expect.raises('identifier',function() core['bad.name']=tq.Number end)
    expect.raises('identifier',function() core[1]=tq.Number end)
    expect.raises('identifier',function() core[{}]=tq.Number end)
    expect.raises('identifier',function() core['']=tq.Number end)
    for _,invalid in ipairs{false,1,'value',{},core} do
      expect.raises('dimensions, metrics or functions',function() core.invalid=invalid end)
    end
    core.missing=nil
    expect.truthy(tq.is_metric(core.missing))
    expect.equal(tq.type_of(core.missing),tq.type_of(nil))
    expect.equal(#named(N.catalog(),'NamespaceValidation').exports,1)
    core.Number=tq.Number
    local dynamic='Text';core[dynamic]=tq.String
    expect.equal(tq.import('NamespaceValidation','Number'),tq.Number)
    expect.equal(tq.import('NamespaceValidation','Text'),tq.String)
    expect.equal(select('#',tq.import('NamespaceValidation','Text')),1)
    expect.raises('no namespace export',function() tq.import('NamespaceValidation','absent') end)
    local members={};for name,value in pairs(core) do members[name]=value end
    expect.equal(members.Number,tq.Number);expect.equal(members.Text,tq.String)
    expect.equal(#named(N.catalog(),'NamespaceValidation').exports,3)
  end)
  it.skip('publishes logical dimensions and metrics to the catalog and imports',"step 4: 4.4 retained behavior requires target declaration API",function()
    local raw=tq.namespace('NamespaceFixtureRaw')
    local core=tq.namespace('NamespaceFixtureCore')
    sources.declare(raw)
    fixture.declare(raw,core)
    local catalog=N.catalog()
    local exports=named(catalog,'NamespaceFixtureCore').exports
    expect.truthy(tq.is_dimension(tq.import('NamespaceFixtureCore','Items')))
    expect.truthy(tq.is_metric(tq.import('NamespaceFixtureCore','double')))
    expect.equal(named(exports,'Items').path,'namespaces.NamespaceFixtureCore.Items')
    expect.equal(N.semantic_id(tq.import('NamespaceFixtureCore','Items')),N.semantic_id(core.Items))
    expect.equal(N.semantic_id(tq.import('NamespaceFixtureCore','double')),N.semantic_id(core.double))
    expect.truthy(S.equal(core.Items,raw.Items | raw.Archive))
    expect.equal(I.describe(core.double).description,'Twice the amount.')
    expect.contains(I.definition(core.double).path,'spec/namespace_fixture.lua')
    local exported=named(exports,'double')
    expect.contains(exported.definition.path,'spec/namespace_fixture.lua')
    local file=assert(io.open(exported.definition.path,'r'))
    local lines={};for line in file:lines() do lines[#lines+1]=line end;file:close()
    expect.contains(table.concat(lines,'\n',exported.definition.line-2,exported.definition.line),'semantic.double=')
  end)
  it.skip('publishes compound-domain metrics independently of a row owner',"step 4: 4.4 retained behavior requires target declaration API",function()
    local ns=tq.namespace('NamespaceCompound')
    ns.Items=tq.dimension(tq.Number);ns.Archive=tq.dimension(tq.Number);ns.Other=tq.dimension(tq.Number)
    ns.amount=tq.metric(ns.Items | ns.Archive,tq.Number)
    local rows=D.scope.candidates(nil,'compound_amount')
    expect.equal(#rows,1);expect.equal(rows[1].entry.kind,'metric')
    expect.equal(N.semantic_id(rows[1].value),N.semantic_id(ns.amount))
    expect.equal(tq.type_of(ns.Items.compound_amount),tq.Number)
    expect.equal(tq.type_of(ns.Archive.compound_amount),tq.Number)
    expect.equal(tq.type_of((ns.Items | ns.Archive).compound_amount),tq.Number)
    expect.equal(tq.type_of(ns.Items.compound_amount*2),tq.Number)
    expect.equal(tq.type_of((ns.Items | ns.Archive | ns.Other).compound_amount),tq.Number | nil)
  end)
  it.skip('projects callable namespace queries and compiles union sources',"step 5: physical catalog bindings and callable inspection projection",function()
    local p=tq.project()
    local raw,core=p:namespace('raw'),p:namespace('core')
    raw.Items=p:catalog{name='NamespaceItems',metrics={amount=tq.returns(tq.Number)},rows={{amount=5}}}
    raw.Archive=p:catalog{name='NamespaceArchive',metrics={amount=tq.returns(tq.Number)},rows={{amount=2}}}
    core.Items=tq.one_of({raw.Items,raw.Archive})
    core.double=p:metric(raw.Items,'double',tq.Number,{formula=function(row) return row.amount*2 end})
    core.query=function() return core.Items.amount end
    local exports=named(N.catalog(p),'core').exports
    expect.equal(named(exports,'query').kind,'function')
    expect.equal(named(N.catalog(p),'core').functionCount,1)
    local R=require('typeql.inspection_registry')
    expect.truthy(rawequal(R.resolve({project=p},'namespaces.core.Items'),core.Items))
    expect.truthy(rawequal(R.resolve({project=p},'namespaces.core.double'),core.double))
    expect.equal(R.resolve({project=p},'namespaces.core.query'),core.query)
    expect.contains(I.definition(core.query).path,'spec/namespaces_spec.lua')
    local context=I.add_registry(I.context(p),{project=p})
    expect.equal(context.registryPaths['namespaces.raw.Items'],raw.Items)
    expect.contains(tq.compile_sql(core.query()),'UNION ALL')
    expect.truthy(tq.compile_sql(raw.Items.double))
  end)
  it.skip('shares registration with export and reports the first binding on every replacement',"step 4: 4.4 retained behavior requires target declaration API",function()
    local ns=tq.namespace('NamespaceReplacement')
    local first_line=debug.getinfo(1,'l').currentline+1
    ns.Value=tq.Number
    local first=named(named(N.catalog(),'NamespaceReplacement').exports,'Value').definition
    expect.equal(first.line,first_line)
    local function duplicate(value)
      expect.raises('duplicate export NamespaceReplacement.Value',function() ns.Value=value end)
      expect.equal(ns.Value,tq.Number)
      local current=named(named(N.catalog(),'NamespaceReplacement').exports,'Value').definition
      expect.equal(current.path,first.path);expect.equal(current.line,first.line)
      local errors=require('typeql.native').request{operation='module_graph',method='diagnostics'}
      local found=false
      for _,diagnostic in ipairs(errors) do
        if diagnostic.message:find('duplicate export NamespaceReplacement.Value',1,true) then
          for _,place in ipairs(diagnostic.related or {}) do
            if place.path==first.path and place.line==first.line then found=true end
          end
        end
      end
      expect.truthy(found,'replacement must retain the first declaration location')
    end
    local memoized=tq.Number
    local function factory(key) ns[key]=memoized end
    expect.raises('duplicate export NamespaceReplacement.Value',function() factory('Value') end)
    factory('OtherValue')
    expect.equal(ns.OtherValue,ns.Value)
    duplicate(tq.Number);duplicate(tq.String);duplicate(nil);duplicate(function() return true end)
    local action=function() return true end
    ns.Action=action
    expect.raises('duplicate export NamespaceReplacement.Action',function() ns.Action=action end)
    expect.truthy(rawequal(ns.Action,action))
    expect.raises('duplicate export NamespaceReplacement.Action',function() ns.Action=tq.Number end)
    expect.raises('step 5: callable replacement is unsupported',function() ns.Action=function() return false end end)
    expect.truthy(rawequal(ns.Action,action))
    -- An anonymous declaration is bound once by its namespace assignment.
    ns.Row=tq.dimension(tq.String)
    ns.amount=tq.metric(ns.Row,tq.Number)
    local amount=ns.amount
    expect.raises('duplicate export NamespaceReplacement.amount',function() ns.amount=amount end)
    ns.amount_alias=amount
    expect.equal(N.semantic_id(ns.amount_alias),N.semantic_id(amount))
  end)
  it.skip('instantiates one required module independently for different projects',"step 5: independent store factories and store boundary",function()
    -- Store isolation remains required; this old setup awaits command-store API.
    local function model()
      local p=tq.project()
      local raw,core=p:namespace('raw'),p:namespace('core')
      raw.Items=p:catalog{name='NamespaceItems',metrics={amount=tq.returns(tq.Number)},rows={{amount=5}}}
      core.double=p:metric(raw.Items,'double',tq.Number,{formula=function(row) return row.amount*2 end})
      core.query=function() return raw.Items.amount end
      return p,raw,core
    end
    local first,raw1,core1=model()
    local second,raw2,core2=model()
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
  it.skip('refreshes file imports and receiver lookup after direct registration',"step 4: 4.4 retained behavior requires target declaration API",function()
    local ns=tq.namespace('NamespaceLate')
    ns.Row=tq.dimension(tq.Number)
    local Row=tq.import('NamespaceLate','Row')
    expect.equal(ns.double,nil)
    expect.raises('no metric late_double',function() return tq.type_of(Row.late_double) end)
    ns.amount=tq.metric(Row,tq.Number)
    ns.double=Row.late_amount*2
    expect.truthy(S.equal(tq.type_of(Row.late_double),tq.Number))
    expect.equal(N.semantic_id(tq.import('NamespaceLate','double')),N.semantic_id(ns.double))
    local exports=named(N.catalog(),'NamespaceLate').exports
    expect.contains(named(exports,'double').definition.path,'spec/namespaces_spec.lua')
    expect.truthy(named(exports,'double').definition.line>named(exports,'amount').definition.line)
  end)
  it.skip('requires explicit reexports and resolves equal-domain conflicts by renamed file imports',"step 4: 4.4 retained behavior requires target declaration API",function()
    local raw=tq.namespace('NamespaceResolutionRaw')
    local core=tq.namespace('NamespaceResolutionCore')
    local report=tq.namespace('NamespaceResolutionReport')
    raw.Row=tq.dimension(tq.Number)
    local Row=raw.Row
    local first_line=debug.getinfo(1,'l').currentline+1
    raw.value=tq.metric(Row,tq.Number)
    local second_line=debug.getinfo(1,'l').currentline+1
    core.value=tq.metric(Row,tq.String)
    report:include(tq.ns('NamespaceResolutionRaw'):only{'value'})
    report.inherited=raw.value
    expect.truthy(S.equal(tq.type_of(Row.raw_value),tq.Number))
    expect.truthy(S.equal(tq.type_of(Row.core_value),tq.String))
    expect.truthy(S.equal(tq.type_of(Row.report_value),tq.Number))
    expect.truthy(S.equal(tq.type_of(Row.report_inherited),tq.Number))
    -- A reexport does not acquire priority over another equal-domain candidate.
    local close=require('typeql.runtime.declarations').error_scope()
    local ok,message=pcall(function() return tq.type_of(Row.conflicting_value) end)
    close()
    expect.falsy(ok)
    expect.contains(message,'ambiguous')
    local diagnostics=require('typeql.native').request{operation='module_graph',method='diagnostics'}
    local conflict
    for _,diagnostic in ipairs(diagnostics) do
      if diagnostic.message=='ambiguous metric conflicting_value' then conflict=diagnostic end
    end
    expect.truthy(conflict)
    local origins={}
    for _,place in ipairs(conflict.related) do origins[place.name]=place end
    local first=origins['NamespaceResolutionRaw.value']
    local second=origins['NamespaceResolutionCore.value']
    expect.truthy(first);expect.truthy(second)
    expect.contains(first.path,'spec/namespaces_spec.lua');expect.equal(first.line,first_line)
    expect.contains(second.path,'spec/namespaces_spec.lua');expect.equal(second.line,second_line)
  end)
end)
