"""Run the packaged upgrade script in a temporary filesystem with a fake systemd and health endpoint."""
from pathlib import Path
import os
import subprocess
import tempfile


def executable(path, text):
    path.write_text(text)
    path.chmod(0o755)


script = (Path(__file__).resolve().parents[1] / 'scripts/service.sh').read_text()
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    for d in ('bin', 'units', 'scripts', 'tools'):
        (root / d).mkdir()
    program = root / 'scripts/service.sh'
    executable(program, script.replace('/usr/local/bin/', './bin/').replace('/etc/systemd/system/', './units/'))
    assert 'bin=./bin/' in program.read_text() and 'unit=./units/' in program.read_text()
    executable(root / 'tools/systemctl', """#!/bin/sh
echo "$@" >> calls
case "$1" in
restart) test "$(cat "bin/$2")" != fail-start ;;
is-active|reset-failed) exit 0 ;;
*) exit 2 ;;
esac
""")
    executable(root / 'tools/curl', """#!/bin/sh
case "$*" in *"127.0.0.1:$PORT/healthz") ;; *) exit 2 ;; esac
if [ "$(cat "bin/$BINARY")" = fail-health ]; then exit 1; fi
echo ok
""")
    executable(root / 'tools/sleep', '#!/bin/sh\nexit 0\n')
    for component, name, port in [('server', 'aster-server', 8787), ('relay', 'aster-relay-server', 9445)]:
        (root / 'units' / (name + '.service')).touch()
        current = root / 'bin' / name
        executable(current, 'old')
        env = dict(os.environ, PATH=str(root / 'tools') + ':' + os.environ['PATH'], BINARY=name,
                   PORT=str(port), ASTER_HEALTH_PORT=str(port))
        for update in ('fail-start', 'fail-health', 'new'):
            executable(root / name, update)
            result = subprocess.run([program, 'upgrade', component], cwd=root, env=env,
                                    capture_output=True, timeout=5)
            assert (result.returncode == 0) == (update == 'new'), result.stderr
            assert current.read_text() == ('new' if update == 'new' else 'old')
            assert b'unhealthy' not in result.stderr
        assert (root / 'calls').read_text().count('restart ' + name + '\n') == 5
        assert current.with_suffix('.previous').read_text() == 'old'
print('PASS: Server and Relay upgrade, startup failure and health rollback')
