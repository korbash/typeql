// Development-only compatibility baseline, never used by the LSP launcher.
import {createApp} from './app.ts';
import {settings} from './settings.ts';
const root=process.env.TYPEQL_ROOT!;
const config=settings(root);
const app=createApp({...config,databaseId:'SQLMESH_DB',backend:{
  databases:async()=>[{id:'SQLMESH_DB',name:'Fixture warehouse',engine:'snowflake'}],
  execute:async(database,preview)=>({columns:[{name:'date',displayName:'date',type:'type/Date'},{name:'purchases',displayName:'purchases',type:'type/Integer'},{name:'revenue',displayName:'revenue',type:'type/Float'}],rows:[['2026-09-01',1432,12483.52],['2026-09-02',1528,13921.04],['2026-09-03',1281,null]],rowCount:3,truncated:false,elapsedMs:184,database,executedSql:preview.sql+'\nLIMIT 501'}),
}});
app.listen(config.port,'127.0.0.1');
process.on('SIGTERM',()=>{app.close();app.closeAllConnections();});
