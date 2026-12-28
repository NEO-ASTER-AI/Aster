// Run the actual transport code against a private loopback Server. Node substitutes
// for NetworkKit only. This checks wire behavior, not ArkUI, TLS or device APIs.
import { stripTypeScriptTypes } from 'node:module'
import { spawn, execFileSync } from 'node:child_process'
import { readFile, mkdtemp, writeFile, rm } from 'node:fs/promises'
import { createServer } from 'node:net'
import { once } from 'node:events'
import { randomUUID } from 'node:crypto'
import { setTimeout as delay } from 'node:timers/promises'
import { resolve } from 'node:path'
import { tmpdir } from 'node:os'
import assert from 'node:assert/strict'

const raw = await readFile('apps/harmony/entry/src/main/ets/pages/RemoteHost.ets','utf8')
const source = stripTypeScriptTypes(raw.replace("import { http } from '@kit.NetworkKit';","const http = globalThis.networkKit;"))
const probe = createServer().listen(0,'127.0.0.1')
await once(probe,'listening')
const address = '127.0.0.1:' + probe.address().port
probe.close()
await once(probe,'close')
globalThis.networkKit = {
  RequestMethod: { POST:'POST' }, HttpDataType: { STRING:'STRING' },
  createHttp() {
    return {
      destroy() {},
      async request(url, options) {
        const origin = new URL(url)
        assert.equal(origin.origin,'https://' + address)
        assert.equal(options.maxRedirects,0)
        if (origin.pathname === '/v1/pair') assert.equal(options.header.Authorization,undefined)
        const response = await fetch('http://' + address + origin.pathname, {
          method: options.method, headers: options.header, body: options.extraData,
          redirect: 'error', signal: AbortSignal.timeout(3000)
        })
        return {responseCode:response.status,result:await response.text()}
      }
    }
  }
}
const { RemoteHost } = await import('data:text/javascript;base64,' + Buffer.from(source).toString('base64'))
const cwd = await mkdtemp(tmpdir()+'/aster-mobile-')
const program = resolve('target',process.env.PROFILE || 'debug','aster-server')
const token = randomUUID()
const origin = 'https://' + address
const host = new RemoteHost(origin,token,'','')
const serverConfig = `listen="${address}"
database="data.sqlite"
parallel=2
[agents.local]
program="/bin/cat"
cwd="${cwd}"
timeout_secs=10
protocol="text"
[access.local]
read_files=true
write_files=true
git=true
shell="/bin/sh"
`
await writeFile(cwd+'/host.toml',serverConfig)
await writeFile(cwd+'/note.txt','before')
execFileSync('git',['init','-q'],{cwd})
const server = spawn(program,['host.toml'],{cwd,env:{...process.env,ASTER_TOKEN:token},stdio:'ignore'})
try {
  for (let i=0; i<80; i++) {
    try { await host.call('status'); break } catch { await delay(40) }
  }
  assert.throws(()=>new RemoteHost('http://example.org',token,'',''))
  const invite = await host.call('invite',{role:'maintainer'})
  const key = await host.enroll(invite.id,invite.code,'contract')
  const phone = new RemoteHost(origin,key.token,'','')
  await assert.rejects(phone.call('status'),/401/)
  await host.call('authorize_device',{id:key.id,fingerprint:key.fingerprint})
  assert.equal((await phone.call('status')).role,'maintainer')
  const {id:session} = await phone.call('create',{title:'移动端',agent:'local'})
  assert.equal((await phone.workspace(session,'read',{path:'note.txt'})),'before')
  const gate = await phone.workspace(session,'write',{path:'note.txt',expected:'before',content:'after'})
  const pending = await phone.call('approvals',{session})
  assert.equal(pending[0].id,gate.id)
  assert.equal(await readFile(cwd+'/note.txt','utf8'),'before')
  await phone.call('decide',{id:gate.id,allow:true})
  for (let i=0;i<50 && await readFile(cwd+'/note.txt','utf8')!=='after';i++) await delay(30)
  assert.equal(await readFile(cwd+'/note.txt','utf8'),'after')
  assert.match(await phone.workspace(session,'git_status'),/note.txt/)
  const id = await phone.workspace(session,'open_terminal',{rows:24,cols:80})
  assert.ok((await phone.workspace(session,'terminals')).includes(id))
  await phone.workspace(session,'input',{id,data:"printf 'hello%s\\n' world\r"})
  let after=0, output=''
  for(let i=0; i<25 && !output.includes('helloworld');i++) {
    for (const event of await phone.call('events',{session,after,wait_ms:250})) {
      after=event.seq
      if(event.kind==='TerminalOutput') output+=Buffer.from(JSON.parse(event.text).base64,'base64').toString()
    }
  }
  assert.match(output,/helloworld/)
  await phone.workspace(session,'close_terminal',{id})
  await host.call('pair_revoke',{id:key.id})
  await assert.rejects(phone.call('status'),/401/)
  console.log('PASS: Harmony wire contract, pairing, approval, Git, terminal, revocation')
} finally {
  if (server.exitCode===null && server.signalCode===null) {
    const stopped=once(server,'exit')
    server.kill()
    await stopped
  }
  await rm(cwd,{recursive:true,force:true})
}
