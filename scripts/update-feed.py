"""Stage a single stable release for an offline Ed25519 signer."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time
import tomllib


def stage(root, target, package, key):
    repo = Path(__file__).resolve().parents[1]
    version = tomllib.loads((repo / 'Cargo.toml').read_text())['workspace']['package']['version']
    if not re.fullmatch(r'\d+\.\d+\.\d+', version):
        raise ValueError('stable versions only')
    if not re.fullmatch(r'(services-linux|desktop-(?:linux|windows|macos))-(x86_64|aarch64)', target):
        raise ValueError('unsupported target')
    suffix = '.tar.gz' if package.name.endswith('.tar.gz') else package.suffix
    if suffix not in ('.tar.gz', '.msi', '.exe', '.deb', '.AppImage', '.dmg'):
        raise ValueError('unsupported package')
    if target.startswith('services-') and suffix != '.tar.gz':
        raise ValueError('expected a service bundle')
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        dest = Path(tmp)
        name = f'Aster-{target}-{version}{suffix}'
        artifact = dest / name
        shutil.copyfile(package, artifact)
        size = artifact.stat().st_size
        if not 0 < size <= 2**31:
            raise ValueError('invalid package size')
        with artifact.open('rb') as f:
            digest = hashlib.file_digest(f, 'sha256').hexdigest()
        meta = dict(product='Aster', version=version, target=target, sha256=digest,
                    filename=name, size=size, expires=int(time.time()) + 30 * 86400)
        manifest = dest / 'release.json'
        manifest.write_bytes(json.dumps(meta, sort_keys=True).encode())
        signature = dest / 'release.json.sig'
        subprocess.run(['openssl', 'pkeyutl', '-sign', '-inkey', key, '-rawin',
                        '-in', manifest, '-out', signature], check=True)
        if signature.stat().st_size != 64:
            raise ValueError('expected Ed25519 signature')
        # A new staging root prevents accidental replacement of a live feed.
        (root / target).mkdir()
        for file in (artifact, signature, manifest):
            file.rename(root / target / file.name)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('target')
    parser.add_argument('package', type=Path)
    parser.add_argument('key', type=Path)
    parser.add_argument('staging_directory', type=Path)
    args = parser.parse_args()
    stage(args.staging_directory, args.target, args.package, args.key)
