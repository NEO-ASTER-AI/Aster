"""Ephemeral loopback-only sshd for the optional Linux Desktop integration test."""
import os
import pwd
from pathlib import Path
import shutil
import socket
import subprocess
import time


def start(root, server_port, env):
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    for name in ['host', 'client']:
        subprocess.run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', root / name],
                       check=True)
    # No session channels, shell, PTY, password login, public listener or system key store.
    (root / 'sshd.conf').write_text(f"""ListenAddress 127.0.0.1
Port {port}
PidFile {root}/pid
HostKey {root}/host
AuthorizedKeysFile {root}/client.pub
StrictModes no
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM {"yes" if os.getuid()==0 else "no"}
AllowUsers {pwd.getpwuid(os.getuid()).pw_name}
MaxSessions 0
AllowTcpForwarding local
AllowStreamLocalForwarding no
PermitOpen 127.0.0.1:{server_port}
""")
    # qa-desktop stages the private key below world-writable /var/tmp, which
    # sshd's StrictModes rejects before authentication. StrictModes is disabled
    # only on this loopback-only, publickey-only, no-session fixture; the client
    # still enforces StrictHostKeyChecking=yes with a private known_hosts file.
    (root / 'known_hosts').write_text(f'[127.0.0.1]:{port} ' + (root / 'host.pub').read_text())
    config = root / 'ssh.conf'
    config.write_text(f"""Host lab
    HostName 127.0.0.1
    Port {port}
    UserKnownHostsFile {root}/known_hosts
    GlobalKnownHostsFile /dev/null
    IdentityFile {root}/client
    IdentitiesOnly yes
""")
    env.update(ASTER_URL=f'ssh://lab:{server_port}', ASTER_SSH_CONFIG=str(config))
    daemon = Path(shutil.which('sshd') or '/usr/sbin/sshd').resolve()
    proc = subprocess.Popen([daemon, '-D', '-e', '-f', root / 'sshd.conf'],cwd=root)
    try:
        for _ in range(100):
            if proc.poll() is not None:
                raise RuntimeError('test sshd failed')
            if (root / 'pid').exists():
                return proc
            time.sleep(.05)
        raise TimeoutError('waiting for test sshd')
    except BaseException:
        proc.terminate()
        proc.wait(timeout=5)
        raise


def interrupt(app):
    """Disconnect only the OpenSSH channels launched by this test window."""
    import signal
    children = set()
    for file in Path(f'/proc/{app.pid}/task').glob('*/children'):
        children.update(file.read_text().split())
    interrupted = 0
    for pid in children:
        try:
            args = Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')
            if args[0] == b'ssh' and args[-2] == b'lab' and b'-W' in args:
                os.kill(int(pid), signal.SIGTERM)
                interrupted += 1
        except ProcessLookupError:
            pass
        except FileNotFoundError:
            pass
    assert interrupted, 'expected at least one persistent SSH channel'
    print('interrupted SSH channels', interrupted, flush=True)
