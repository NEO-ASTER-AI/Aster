"""Index the locked Rust graph and deduplicate notices shipped in registry archives."""
import json
from pathlib import Path
import subprocess

root = Path(__file__).resolve().parents[1]
metadata = json.loads(subprocess.check_output(
    ['cargo', 'metadata', '--format-version', '1', '--locked', '--offline'], cwd=root))
packages = sorted((p for p in metadata['packages'] if p['source']),
                  key=lambda p: (p['name'], p['version']))
texts = {}
index = ['Aster · Cargo.lock', 'Includes build, test and platform-specific dependencies.', '']
missing = []
for package in packages:
    folder = Path(package['manifest_path']).parent
    name = package['name'] + ' ' + package['version']
    index.append(f"{name} | {package['license']} | {package['repository'] or ''}")
    found = False
    for path in sorted(folder.iterdir()):
        if not path.name.lower().startswith(('license', 'licence', 'notice', 'copying')):
            continue
        for file in sorted(path.rglob('*')) if path.is_dir() else [path]:
            if not file.is_file():
                continue
            body = file.read_text(encoding='utf-8', errors='replace').strip()
            texts.setdefault(body, []).append(name + '/' + str(file.relative_to(folder)))
            found = True
    if not found:
        missing.append(name)
index.extend(['', 'Check upstream notices before distribution (no root license file in archive):', *missing])
for body, sources in texts.items():
    index.extend(['', '---', *sources, '', body])
content = '\n'.join(line.rstrip() for line in '\n'.join(index).splitlines())
(root / 'resources/licenses/THIRD-PARTY.txt').write_text(content+'\n', encoding='utf-8')
print(f'{len(packages)} packages, {len(missing)} pending notice checks')
