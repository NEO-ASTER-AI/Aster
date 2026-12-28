"""Exercise real HTTPS and OpenSSL interoperability with throwaway credentials on Linux."""
import functools
import http.server
import json
import os
from pathlib import Path
import platform
import ssl
import subprocess
import tempfile
import threading
import time

repo = Path(__file__).resolve().parents[1]
binary = repo / 'target' / os.getenv('PROFILE', 'debug') / 'aster-update'
target = 'services-linux-' + platform.machine()


def run(root):
    def openssl(*args):
        return subprocess.check_output(['openssl', *args], cwd=root, stderr=subprocess.PIPE)

    openssl('genpkey', '-algorithm', 'Ed25519', '-out', 'sign.key')
    der = openssl('pkey', '-in', 'sign.key', '-pubout', '-outform', 'DER')
    assert der[:-32].hex() == '302a300506032b6570032100'
    (root / 'public.hex').write_text(der[-32:].hex())
    openssl('req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-subj', '/CN=localhost',
            '-addext', 'subjectAltName=IP:127.0.0.1', '-addext', 'basicConstraints=CA:FALSE',
            '-keyout', 'server.key', '-out', 'cert.pem', '-days', '1')
    source = root / 'source.tar.gz'
    source.write_bytes(os.urandom(280000))
    feed = root / 'feed'
    feed.mkdir()
    subprocess.run(['python3', repo / 'scripts/update-feed.py', target, source, 'sign.key', feed],
                   cwd=root, check=True)
    manifest = feed / target / 'release.json'
    signature = feed / target / 'release.json.sig'
    original = json.loads(manifest.read_bytes())
    artifact = manifest.parent / original['filename']
    dest = root / 'dest'
    dest.mkdir()

    next_version = str(int(original['version'].split('.')[0]) + 1) + '.0.0'

    def sign(version=next_version, **changes):
        data = dict(original, version=version, filename=f'Aster-{target}-{version}.tar.gz')
        data.update(changes)
        manifest.write_text(json.dumps(data))
        openssl('pkeyutl', '-sign', '-inkey', 'sign.key', '-rawin', '-in', manifest, '-out', signature)

    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(root / 'cert.pem', root / 'server.key')
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=feed)
    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler) as server:
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        base = f'https://127.0.0.1:{server.server_port}/'

        def request(success, check=False, url=base):
            cmd = [binary, 'check' if check else 'fetch', 'services', url, 'public.hex']
            result = subprocess.run(cmd if check else cmd + [dest], cwd=root, capture_output=True,
                                    env=dict(os.environ, ASTER_UPDATE_CA='cert.pem', NO_PROXY='127.0.0.1'))
            assert (result.returncode == 0) == success, result.stderr
            return result

        try:
            assert b'current' in request(True, check=True).stdout
            request(False, url=base.replace('https:', 'http:'))
            sign('0.0.0')
            request(False)
            for bad in [dict(target='other'), dict(size=0), dict(expires=int(time.time()) - 1),
                        dict(filename='../outside'), dict(product='Other')]:
                sign(**bad)
                request(False)
            sign()
            manifest.write_bytes(manifest.read_bytes() + b' ')
            request(False)
            sign()
            name = json.loads(manifest.read_bytes())['filename']
            served = manifest.parent / name
            served.write_bytes(bytes(artifact.stat().st_size))
            request(False)
            assert not list(dest.iterdir())
            served.write_bytes(artifact.read_bytes())
            assert b'available' in request(True, check=True).stdout
            assert b'100%' in request(True).stderr
            request(False)
            assert list(dest.iterdir()) == [dest / name]
            assert (dest / name).read_bytes() == source.read_bytes()
        finally:
            server.shutdown()
            thread.join()


with tempfile.TemporaryDirectory() as tmp:
    run(Path(tmp))
print('PASS: signed HTTPS update, target, version, expiry, integrity and no-clobber')
