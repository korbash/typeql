-- Invoked by the SDK executable; all paths are resolved before Lua starts.
local library = assert(os.getenv('TYPEQL_LIBRARY_ROOT'), 'use typeql --run SCRIPT')
local project = assert(os.getenv('TYPEQL_ROOT'))
package.path = table.concat({library..'/lua/?.lua',library..'/lua/?/init.lua',library..'/?.lua',
  project..'/.typeql/lua/?.lua',project..'/.typeql/lua/?/init.lua'},';')
local script = assert(arg[1], 'usage: typeql --run SCRIPT [ARGS]')
table.remove(arg, 1)
arg[0] = script
tq=require('typeql')
require('typeql.util').install_syntax_markers(require('typeql.runtime.declarations'))
debug.getregistry()['typeql.run']=true
require('typeql.native').command(...)
