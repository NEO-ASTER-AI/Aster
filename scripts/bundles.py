"""Collect verified desktop installers and Linux tools for a tag-triggered draft."""
from pathlib import Path
import hashlib
import os
import shutil
import tarfile
import tomllib

version = tomllib.loads(Path('Cargo.toml').read_text())['workspace']['package']['version']
if version != tomllib.loads(Path('Packager.toml').read_text())['version']:
    raise SystemExit('Package version differs from Cargo workspace')
if os.environ['GITHUB_REF_NAME'] != 'v' + version:
    raise SystemExit('Tag differs from package version')

out = Path('bundles')
out.mkdir()
for artifact in Path('artifacts').iterdir():
    if artifact.name.startswith('server-'):
        with tarfile.open(out / f'{artifact.name}-{version}.tar.gz', 'w:gz') as archive:
            for binary in ('aster-server', 'aster-relay-server', 'aster-update'):
                path = artifact / binary
                path.chmod(0o755)
                archive.add(path, arcname=binary)
            archive.add('deploy', arcname='deploy')
            archive.add('scripts/service.sh', arcname='scripts/service.sh')
            archive.add('docs/UPDATES.md', arcname='docs/UPDATES.md')
            archive.add('docs/DEVICE_PAIRING.md', arcname='docs/DEVICE_PAIRING.md')
            archive.add('docs/SERVER_DAEMON.md', arcname='docs/SERVER_DAEMON.md')
            archive.add('docs/EXTENSIONS.md', arcname='docs/EXTENSIONS.md')
            archive.add('resources/licenses', arcname='licenses')
    elif artifact.name.startswith('desktop-'):
        for path in (artifact / 'dist').iterdir():
            if path.is_file():
                # Keep Arch's archive name consistent with its PKGBUILD.
                name = artifact.name + '-' + path.name if path.suffix == '.dmg' else path.name
                shutil.copyfile(path, out / name)

for pattern, expected in {'server-*.tar.gz': 2, '*.dmg': 2, '*.msi': 1, '*.exe': 1,
                          '*.deb': 1, '*.AppImage': 1, 'PKGBUILD': 1, 'aster-desktop*.tar.gz': 1}.items():
    if len(list(out.glob(pattern))) != expected:
        raise SystemExit(f'Missing or duplicate release package matching {pattern}')

checksums = []
for path in sorted(out.iterdir()):
    checksum = hashlib.sha256(path.read_bytes()).hexdigest()
    checksums.append(f'{checksum}  {path.name}')
(out / 'SHA256SUMS').write_text(chr(10).join(checksums) + chr(10))
