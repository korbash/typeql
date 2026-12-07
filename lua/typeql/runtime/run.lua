-- Invoked by the SDK executable; all paths are resolved before Lua starts.
local library = assert(os.getenv('TYPEQL_LIBRARY_ROOT'), 'use typeql --run SCRIPT')
local project = assert(os.getenv('TYPEQL_ROOT'))
package.path = table.concat({library..'/lua/?.lua',library..'/lua/?/init.lua',library..'/?.lua',
  project..'/.typeql/lua/?.lua',project..'/.typeql/lua/?/init.lua'},';')
local script = assert(arg[1], 'usage: typeql --run SCRIPT [ARGS]')
table.remove(arg, 1)
arg[0] = script
tq=require('typeql')
__typeql_index=require('typeql.runtime.declarations').index
require('typeql.native').command(...)
