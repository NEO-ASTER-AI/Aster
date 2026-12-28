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
devices=["device.crt"]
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
        assert call('status')['agents'] == ['text']
        for path, expected in [('/healthz', b'ok'), ('/metrics', b'aster_relay_accepted_total 1')]:
            check = http.client.HTTPConnection('127.0.0.1', monitor, timeout=3)
            check.request('GET', path)
            assert expected in check.getresponse().read()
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
        print('PASS: mutual TLS, device allowlist, relay outage and resynchronization')
    finally:
        stop(server)
        stop(relay)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as tmp:
        os.chdir(tmp)
        run()
