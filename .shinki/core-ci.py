"""Build a native library after CoreKit configures the target toolchain."""
import argparse
import json
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target', required=True)
    parser.add_argument('--mode', required=True)
    parser.add_argument('--out', required=True, type=Path)
    args = parser.parse_args()
    targets = json.loads((ROOT / '.shinki/targets.json').read_text(encoding='utf-8'))
    if not any(row['target'] == args.target and row['mode'] == args.mode and
               not args.target.startswith('wasm') for row in targets):
        parser.error('Unsupported native target/mode combination')
    args.out.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    if args.target == 'x86_64-unknown-linux-gnu':
        subprocess.run(['cargo', 'test', '--locked', '--lib'], cwd=ROOT, check=True)
    elif args.target == 'aarch64-apple-ios':
        name = 'shinki.emu.aquaplus-sdat'
        env['RUSTFLAGS'] = (env.get('RUSTFLAGS', '') +
                            f' -C link-arg=-Wl,-install_name,@rpath/{name}.framework/{name}').strip()
    with (args.out / 'cargo.jsonl').open('wb') as log:
        subprocess.run(['cargo', 'build', '--locked', '--release', '--lib', '--target',
                        args.target, '--message-format=json'], cwd=ROOT, env=env, stdout=log, check=True)


if __name__ == '__main__':
    main()
