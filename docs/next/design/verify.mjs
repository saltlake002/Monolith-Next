// Node.js 22+ · Pure state contracts. Does not access the desktop or the clipboard.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
const html=readFileSync(new URL('./scenarios.html',import.meta.url),'utf8')
const js=html.split('<script id="engine">')[1].split('</script>')[0]
const {run,step,status,cases}=vm.runInNewContext(js+'\n;({run,step,status,cases})',{}, {timeout:1000})
const simulate=(...ev)=>run(ev)
let count=0
function test(name,condition){ assert.ok(condition,name); console.log('ok',++count,name) }
const finish=i=>run(cases[i][1].map(row=>row[0]))
test('history disabled but pin survives',finish(0).tray.length===0 && finish(0).pins.length===1 && finish(0).writes===1)
test('one snapshot despite editing',finish(0).freeze===1)
test('current AI state after preview',status(finish(0)).primary==='任务完成')
test('peek preserves focus',status(simulate('edge')).focus==='原应用')
test('peek retreats',simulate('edge','leave').island==='pill')
test('slider fixes panel',simulate('edge','slide','leave').island==='open')
test('video on second display',status(simulate('video','edge')).primary==='悬停预览' && status(simulate('video')).second==='已让位')
test('game suppresses edge',status(simulate('game','edge')).glass==='已停止')
test('game and device work independently',status(simulate('game')).casePanel==='独立运行')
test('exit game scoped to main display',status(finish(2)).second==='已让位' && !finish(2).game)
test('cancelled capture never publishes',simulate('capture','cancel','ready 1').writes===0)
test('late result leaves new request intact',simulate('capture','cancel','capture','commit','ready 1').stage==='send')
test('external copy wins',finish(3).clip==='外部内容 B' && finish(3).writes===0)
test('duplicate completion is idempotent',simulate('capture','commit','ready 1','ready 1').writes===1)
test('explicit second capture gets own commit',simulate('capture','commit','ready 1','capture','commit','ready 2').writes===2)
test('reject old generation',simulate('frame 1/3','reset','frame 1/5').frame===0)
test('reject older frame',simulate('frame 1/3','frame 1/2').frame===3)
test('lock cancels pending publish',finish(4).writes===0&&finish(4).provisional===null)
test('capture excludes live glass',status(simulate('capture','edit')).glass==='已停止')
test('cannot commit while locked',simulate('lock','capture','commit','ready 1').writes===0)
const busy=simulate('offer 1/1','offer 1/2','offer 1/3','offer 1/4')
test('coalesce to one pending frame',busy.busy===1&&busy.queued===4&&busy.merged===2)
const completed=step(busy,'finish 1/1')
test('present intermediate live result',completed.frame===1&&completed.busy===4&&!completed.queued)
test('release after newest',step(completed,'finish 1/4').busy===0)
test('render and command are independent',finish(5).writes===1&&finish(5).stale===1)
test('game drains render demand',!step(busy,'game').busy&&!step(busy,'game').queued)
test('device reset drops queued work',!step(busy,'reset').busy&&!step(busy,'reset').queued)
test('capture revokes old render generation',simulate('offer 1/1','capture','cancel','finish 1/1').frame===0)
let burst=run([])
for(let i=1;i<=10000;i++)burst=step(burst,'offer 1/'+i)
test('bounded under 10000 inputs',burst.busy===1&&burst.queued===10000&&burst.merged===9998)
let transitions=0
for(const [,list] of cases){
 let s=run([])
 for(const [op] of list){
  const old=JSON.stringify(s),next=step(s,op)
  assert.equal(JSON.stringify(s),old)
  assert.ok(next.writes<=next.freeze)
  assert.equal(next.stage==='send',!!next.provisional)
  if(next.game||next.locked||next.stage!=='idle')assert.equal(status(next).glass,'已停止')
  s=next;transitions++
 }
}
console.log({count,scenarios:cases.length,transitions})