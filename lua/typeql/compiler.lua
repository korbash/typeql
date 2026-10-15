-- Public compilation adapter. SQL lowering and parameter dependencies live in Rust.
local graph = require('typeql.graph')
local native = require('typeql.native')
local metric = require('typeql.metric')
local M = {}
function M.query(value, options)
  assert(metric.is_metric(value), 'compile_sql expects a TypeQL metric')
  return native.request { operation='compile', graph=graph.snapshot(value,options) }
end
function M.compile(value, options) return M.query(value,options).sql end
function M.parameters(value) return M.query(value).parameters end
function M.quote(value) return native.request{operation='compile',method='quote',value=tostring(value)} end
function M.qualified(value) return native.request{operation='compile',method='qualified',value=tostring(value)} end
function M.compile_plan(plan)
  return native.request{operation='compile',graph=graph.snapshot(nil,{plan=plan})}.sql
end
return M
