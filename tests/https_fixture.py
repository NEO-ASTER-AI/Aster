"""Shared, short-lived HTTPS test helpers. No trust anchors in distributed apps."""
from pathlib import Path
import ssl
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def certificates(folder):
    extensions = """[req]
distinguished_name = dn
[dn]
[root]
basicConstraints=critical,CA:TRUE,pathlen:0
keyUsage=critical,keyCertSign,cRLSign
subjectKeyIdentifier=hash
[leaf]
authorityKeyIdentifier=keyid:always
subjectKeyIdentifier=hash
subjectAltName=DNS:localhost,IP:127.0.0.1
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
"""
    (folder / "test.conf").write_text(extensions)

    def run(*args):
        subprocess.run(["openssl", *args], cwd=folder, check=True, capture_output=True)

    run("req", "-x509", "-newkey", "rsa:2048", "-sha256", "-nodes", "-days", "1",
        "-subj", "/CN=Aster local test", "-config", "test.conf", "-extensions", "root",
        "-keyout", "test.key", "-out", "test.pem")
    run("req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost",
        "-config", "test.conf", "-keyout", "server.key", "-out", "server.csr")
    run("x509", "-req", "-in", "server.csr", "-CA", "test.pem", "-CAkey", "test.key",
        "-set_serial", "2", "-sha256", "-days", "1", "-extensions", "leaf",
        "-extfile", "test.conf", "-out", "server.pem")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(folder / "server.pem", folder / "server.key")
    return context
