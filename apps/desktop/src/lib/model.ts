export type Text = (zh:string,en:string)=>string
export type Card = {id:string; type:string; props?: Record<string,unknown>;outputs?:Record<string,string[]>}
export type Graph = { id?:string; nodes:Card[];cfg?:{ enable?:boolean; userData?:{name?:string} } }
export type Event = { at: number; node?:string; did?:string; [key:string]:unknown }
export type Scenario = { start?:string; untilMs:number; events:Event[]; [key:string]:unknown }
export type Draft = { title:string; example:boolean; created?:boolean; before:Graph; after:Graph; scenario:Scenario }
export type Action = {at:number;time:string;node:string;did:string;siid:number;piid?:number;aiid?:number;value?:unknown}
export type Entry = {at:number;time:string;node:string;type:string;event:string;detail:unknown}
export type Report = {
  complete:boolean;windowSufficient:boolean;disabled:boolean;timelineTruncated:boolean
  actions:Action[];timeline:Entry[];warnings:Array<{node?:string;code:string}>
}
export type Comparison = { before:Report; after:Report; complete:boolean; changed:boolean; equivalent:boolean|null; variableChanges?:unknown; execute:false }
export type Service = {mode:'offline'|'local'|'shared'; endpoint?:string; connected:boolean; responsive:boolean;latencyMs?:number;autoLogin?:string}
export const offline:Service={mode:'offline',connected:false,responsive:false}
export type Rule = {id:string;name:string;enable:boolean}
export type Device = {did:string;name?:string;roomName?:string;modelName?:string;model?:string;online?:boolean}
export type Evidence = {siid:number;piid?:number;eiid?:number;aiid?:number;desc?:string;visibility?:string;cards?:string[];unconfirmedCards?:string[]}
export type Agents = {cli:boolean;agents:Array<{id:string;installed:boolean;skill:boolean}>}
export const pretty = (input:unknown)=>JSON.stringify(input,null,2)
export const maxBytes=8*1024*1024
export const mins = 60000

export function example(t:Text):Draft {
  const before:Graph = {nodes:[
    {id:'motion',type:'deviceInput',props:{did:'sensor',siid:2,eiid:1},outputs:{output:['wait.input']}},
    {id:'wait',type:'delay',props:{timeout:2*mins},outputs:{output:['off.trigger']}},
    {id:'off',type:'deviceOutput',props:{did:'lamp',siid:2,piid:1,value:false}}
  ]}
  return {title:t('走廊感应灯','Hallway light'),example:true,before,
    after:delay(before,'wait',5*mins),
    scenario:{start:'23:59:00',weekday:1,untilMs:10*mins,events:[0,3*mins].map(at=>({at,did:'sensor',siid:2,eiid:1}))}}
}

function record(v:unknown):v is Record<string,unknown> {
  return typeof v==='object' && v!==null && !Array.isArray(v)
}
export function parseGraph(v:unknown):Graph {
  const raw=record(v) && 'graph' in v?v.graph:v
  const g=Array.isArray(raw)?{nodes:raw}:raw
  if (!record(g)||!Array.isArray(g.nodes)||g.nodes.length===0||g.nodes.length>2048) throw Error('invalid_graph')
  const ids = new Set<string>()
  for(const n of g.nodes) {
    if(!record(n)||typeof n.id!=='string'||!n.id.trim()||ids.has(n.id)||typeof n.type!=='string'||(n.props!=null&&!record(n.props))) throw Error('invalid_graph')
    ids.add(n.id)
  }
  return g as Graph
}
export function parseScenario(s:unknown):Scenario {
  if(!record(s)||!Array.isArray(s.events)||s.events.length>4096||typeof s.untilMs!=='number'||!Number.isSafeInteger(s.untilMs)||s.untilMs<1||s.untilMs>31*86400000) throw Error('invalid_scenario')
  if(s.start!==undefined&&(typeof s.start!=='string'||!/^([01]\d|2[0-3]):[0-5]\d(:[0-5]\d)?$/.test(s.start))) throw Error('invalid_scenario')
  let last=0
  for(const e of s.events) {
    if(!record(e)||typeof e.at!=='number'||!Number.isSafeInteger(e.at)||e.at<last||e.at>s.untilMs||
      (e.node!==undefined&&typeof e.node!=='string')||(e.did!==undefined&&typeof e.did!=='string')) throw Error('invalid_scenario')
    last=e.at
  }
  return s as Scenario
}
export function draftFrom(v:unknown,fallback:string):Draft {
  if(record(v) && v.format==='oh-my-sage/preview-1'){
    return {title:typeof v.title==='string'?v.title:fallback,example:false,created:v.created===true,
      before:parseGraph(v.before),after:parseGraph(v.after),scenario:parseScenario(v.scenario)}
  }
  const g=parseGraph(v)
  const name=g.cfg?.userData?.name
  return {title:typeof name==='string'&&name.trim()?name:fallback,example:false,before:g,after:structuredClone(g),
    scenario:{start:'08:00:00',untilMs:10*mins,events:[]}}
}
export function delay(g:Graph,id:string,ms:number):Graph {
  return {...g,nodes:g.nodes.map(n=>n.id===id && n.type==='delay'?{...n,props:{...n.props,timeout:ms}}:n)}
}
export function clock(s:Scenario,offset:number):string {
  const [h,m,sec=0]=(s.start||'00:00').split(':').map(Number)
  const n=h*3600+m*60+sec+Math.floor(offset/1000)
  const fmt=(v:number)=>String(v).padStart(2,'0')
  return fmt(Math.floor(n/3600)%24)+':'+fmt(Math.floor(n/60)%60)+(n%60?':'+fmt(n%60):'')
}
export function grouped(actions:Action[]) {
  const batches=new Map<number,number>()
  for(const a of actions)batches.set(a.at,(batches.get(a.at)??0)+1)
  return Array.from(batches, ([at,count])=>({at,count}))
}
export function errorLabel(t:Text,error:unknown){
  const code=error instanceof Error?error.message:String(error)
  const labels:Record<string,string>={
    invalid_endpoint:t('服务地址无效，请使用完整的 HTTP 或 HTTPS 地址。','Enter the full HTTP or HTTPS service URL.'),
    invalid_token:t('令牌不可用，请检查专用授权。','Check your access token.'),
    offline:t('请先连接已有服务。','Connect to a service first.'),
    unavailable:t('服务暂时不可用，请检查地址、权限和网络。','Check the address, credentials and connection.'),
    invalid_response:t('服务返回的数据不完整。','The service returned incomplete data.'),
    invalid_graph:t('请使用包含 nodes 的单条规则 JSON。','Choose a single rule JSON file with a nodes array.'),
    invalid_scenario:t('检查起始时间、事件顺序和预演时长。','Check the start time, event order and duration.'),
    simulation_failed:t('预演未完成，请检查卡片参数和场景输入。','Check the graph and scenario inputs.'),
    too_large:t('文件超过 8 MB。','File exceeds 8 MB.'),
    desktop_only:t('请在桌面程序中打开此功能。','Open this feature in the desktop app.'),
  }
  return Object.hasOwn(labels,code)?labels[code]:t('请求未完成，请检查输入与服务版本。','Check the input and service version.')
}
