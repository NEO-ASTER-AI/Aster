"""Run against locally built Server and Relay executables with temporary TLS identities."""
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile
import time
import uuid

BIN = Path(__file__).resolve().parents[1] / 'target' / os.getenv('PROFILE', 'debug')


def openssl(*args):
    subprocess.run(['openssl', *args], check=True, capture_output=True)


def issue(ca, name, purpose):
    openssl('req', '-new', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256',
            '-nodes', '-subj', '/CN=' + name, '-keyout', name+'.key', '-out', name+'.csr')
    Path('extensions').write_text('extendedKeyUsage='+purpose+'\nsubjectAltName=IP:127.0.0.1\n')
    openssl('x509', '-req', '-in', name+'.csr', '-CA', ca+'.crt', '-CAkey', ca+'.key',
            '-CAcreateserial', '-days', '1', '-extfile', 'extensions', '-out', name+'.crt')


def setup():
    for ca in ('inner', 'outer'):
        openssl('req', '-new', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256',
                '-nodes', '-subj', '/CN='+ca, '-keyout', ca+'.key', '-out', ca+'.crt', '-days', '1',
                '-addext', 'basicConstraints=critical,CA:TRUE',
                '-addext', 'keyUsage=critical,keyCertSign,cRLSign')
    issue('outer', 'relay', 'serverAuth')
    issue('outer', 'link', 'clientAuth')
    issue('inner', 'server', 'serverAuth')
    issue('inner', 'device', 'clientAuth')
    issue('inner', 'unpaired', 'clientAuth')
    sockets = [socket.socket() for _ in range(4)]
    for sock in sockets:
        sock.bind(('127.0.0.1', 0))
    local, register, remote, monitor = [sock.getsockname()[1] for sock in sockets]
    Path('relay.toml').write_text(f'''register="127.0.0.1:{register}"
devices="127.0.0.1:{remote}"
monitor="127.0.0.1:{monitor}"
[identity]
ca="outer.crt"
cert="relay.crt"
key="relay.key"
''')
    Path('server.toml').write_text(f'''listen="127.0.0.1:{local}"
database="test.sqlite"
parallel=2
[agents.text]
program="/bin/sh"
args=["-c", "cat; sleep 1; printf done"]
cwd="/"
timeout_secs=10
protocol="text"
[[relay]]
name="127.0.0.1"
register="127.0.0.1:{register}"
devices=[]
allow_tokens=true
[relay.outer]
ca="outer.crt"
cert="link.crt"
key="link.key"
[relay.inner]
ca="inner.crt"
cert="server.crt"
key="server.key"
''')
    for sock in sockets:
        sock.close()
    return local, remote, monitor


def stop(proc):
    proc.terminate()
    proc.wait(timeout=5)


def run():
    local, remote, monitor = setup()
    workspace = Path("project").resolve()
    workspace.mkdir()
    note = workspace / "note.txt"
    note.write_text("first")
    config = Path("server.toml")
    config.write_text(config.read_text().replace('cwd="/"',f'cwd="{workspace}"') +
                      "\n[access.text]\nread_files=true\nwrite_files=true\n")
    token = secrets.token_hex(32)

    def call(method, identity='device', **params):
        if identity:
            context = ssl.create_default_context(cafile='inner.crt')
            context.load_cert_chain(identity+'.crt', identity+'.key')
            conn = http.client.HTTPSConnection('127.0.0.1', remote, timeout=5, context=context)
        else:
            conn = http.client.HTTPConnection('127.0.0.1', local, timeout=3)
        try:
            conn.request('POST', '/v1/call', json.dumps(dict(method=method, **params)),
                         {'Content-Type': 'application/json', 'Authorization': 'Bearer '+token})
            response = conn.getresponse()
            assert response.status == 200, response.status
            return json.load(response)['data']
        finally:
            conn.close()

    def start_relay():
        return subprocess.Popen([BIN/'aster-relay-server', 'relay.toml'])

    relay = start_relay()
    server = subprocess.Popen([BIN/'aster-server', 'server.toml'], env=dict(os.environ, ASTER_TOKEN=token))
    try:
        time.sleep(0.4)
        try:
            call('status')
            raise AssertionError('An unpaired certificate reached Server')
        except (ConnectionResetError, ssl.SSLEOFError, http.client.RemoteDisconnected):
            pass
        pairing = call('pair_start', identity=None, name='test device',
                       certificate=Path('device.crt').read_text())
        device = pairing['device']
        assert pairing['code'].isdigit() and len(pairing['code']) == 6
        active = call('pair_confirm', identity=None, id=device['id'], code=pairing['code'])
        assert active['state'] == 'active'
        assert call('status')['agents'] == ['text']
        for path, expected in [('/healthz', b'ok'), ('/metrics', b'aster_relay_accepted_total 1')]:
            check = http.client.HTTPConnection('127.0.0.1', monitor, timeout=3)
            check.request('GET', path)
            body = check.getresponse().read()
            if path == '/metrics':
                accepted = int(next(line.split()[1] for line in body.decode().splitlines()
                                    if line.startswith('aster_relay_accepted_total ')))
                assert accepted >= 1
            else:
                assert expected in body
            check.close()
        try:
            call('status', identity='unpaired')
            raise AssertionError('An unlisted client certificate reached Server')
        except (ConnectionResetError, ssl.SSLEOFError, http.client.RemoteDisconnected):
            pass
        sid = call('create', title='Relay test', agent='text')['id']
        call('submit', session=sid, id=str(uuid.uuid4()), prompt='offline')
        stop(relay)
        time.sleep(1.5)
        assert call('history', identity=None, session=sid)[0]['output'] == 'offlinedone'
        relay = start_relay()
        time.sleep(3.4)
        assert call('history', session=sid)[0]['state'] == 'completed'
        # An unauthenticated TLS client can only use a separately approved device bearer.
        def token_call(path, payload, bearer=None, expected=200):
            context = ssl.create_default_context(cafile='inner.crt')
            conn = http.client.HTTPSConnection('127.0.0.1', remote, timeout=6, context=context)
            headers = {'Content-Type':'application/json'}
            if bearer:
                headers['Authorization']='Bearer '+bearer
            try:
                conn.request('POST', path, json.dumps(payload), headers)
                reply=conn.getresponse()
                assert reply.status==expected, (reply.status,expected)
                if expected==200:
                    return json.load(reply).get('data')
                reply.read()
            finally:
                conn.close()
        token_call('/v1/call',{'method':'status'},token,401)
        assert call('status')['role']=='operator'
        invite=call('invite',identity=None,role='viewer')
        request=dict(id=invite['id'],code=invite['code'],name='phone')
        key=token_call('/v1/pair',request)
        token_call('/v1/pair',request,expected=401)
        token_call('/v1/call',{'method':'status'},key['token'],401)
        call('authorize_device',identity=None,id=key['id'],fingerprint=key['fingerprint'])
        assert token_call('/v1/call',{'method':'status'},key['token'])['role']=='viewer'
        token_call('/v1/call',{'method':'devices'},key['token'],403)
        invite2 = call('invite', identity=None, role='reviewer')
        approver = token_call('/v1/pair', dict(id=invite2['id'], code=invite2['code'], name='reviewer'))
        call('authorize_device', identity=None, id=approver['id'], fingerprint=approver['fingerprint'])
        # A paired certificate operator proposes an edit. The viewer cannot inspect
        # the proposed text or decide, while a separately enrolled reviewer can.
        change = call('workspace', session=sid, action=dict(op='write', path='note.txt',
                                                             expected='first', content='reviewed'))
        assert change['state'] == 'pending' and note.read_text() == 'first'
        approval = dict(method='decide', id=change['id'], allow=True)
        history = dict(method='approvals', session=sid)
        assert token_call('/v1/call', history, key['token'])[0]['details'] == ''
        token_call('/v1/call', approval, key['token'], 403)
        assert note.read_text() == 'first'
        stop(relay)
        assert call('approvals', identity=None, session=sid)[0]['state'] == 'pending'
        relay = start_relay()
        time.sleep(3.4)
        pending = token_call('/v1/call', history, approver['token'])[0]
        assert pending['id'] == change['id'] and 'reviewed' in pending['details']
        token_call('/v1/call', approval, approver['token'])
        token_call('/v1/call', approval, approver['token'], 400)
        for _ in range(100):
            if note.read_text() == 'reviewed':
                break
            time.sleep(.05)
        assert note.read_text() == 'reviewed'
        assert token_call('/v1/call', history, approver['token'])[0]['state'] == 'completed'
        call('pair_revoke', identity=None, id=approver['id'])
        token_call('/v1/call', history, approver['token'], 401)
        print('PASS: relay outage during file review, redaction, role checks and single approval')
        call('pair_revoke',identity=None,id=key['id'])
        token_call('/v1/call',{'method':'status'},key['token'],401)
        context=ssl.create_default_context(cafile='inner.crt')
        context.load_cert_chain('device.crt','device.key')
        live=http.client.HTTPSConnection('127.0.0.1',remote,timeout=3,context=context)
        headers={'Content-Type':'application/json','Authorization':'Bearer '+token}
        live.request('POST','/v1/call',json.dumps({'method':'devices'}),headers)
        denied=live.getresponse()
        assert denied.status==403
        denied.read()
        live.request('POST','/v1/call',json.dumps(dict(method='events',after=999999,wait_ms=25000)),headers)
        time.sleep(0.1)
        revoked = call('pair_revoke', identity=None, id=device['id'])
        assert revoked['state'] == 'revoked'
        try:
            live.getresponse()
            raise AssertionError('An open stream survived revocation')
        except (ConnectionResetError,ssl.SSLEOFError,http.client.RemoteDisconnected):
            pass
        finally:
            live.close()
        try:
            call('status')
            raise AssertionError('A revoked certificate reached Server')
        except (ConnectionResetError, ssl.SSLEOFError, http.client.RemoteDisconnected):
            pass
        assert call('status', identity=None)['agents'] == ['text']
        print('PASS: mutual TLS, online pairing, live revocation, relay outage and resynchronization')
    finally:
        stop(server)
        stop(relay)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as tmp:
        os.chdir(tmp)
        run()
