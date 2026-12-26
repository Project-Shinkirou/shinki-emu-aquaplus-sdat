"""Build one native target. CoreKit resolves, stages and verifies the Cargo output."""
import argparse
import json
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]
TARGETS = json.loads((ROOT / '.shinki/targets.json').read_text(encoding='utf-8'))
NDK = '30.0.16248370'


def expose(name, value):
    os.environ[name] = str(value)
    if path := os.environ.get('GITHUB_ENV'):
        with open(path, 'a', encoding='utf-8') as output:
            print(f'{name}={value}', file=output)


def redist():
    if path := os.environ.get('VCToolsRedistDir'):
        return Path(path)
    finder = Path(os.environ['ProgramFiles(x86)']) / 'Microsoft Visual Studio/Installer/vswhere.exe'
    install = subprocess.check_output([
        finder, '-latest', '-products', '*', '-requires',
        'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath',
    ], text=True).strip()
    versions = Path(install) / 'VC/Redist/MSVC'
    return max((p for p in versions.iterdir() if (p / 'x64').is_dir() and all(
        part.isdigit() for part in p.name.split('.'))), key=lambda p: tuple(map(int, p.name.split('.'))))


def android(target):
    if os.environ.get('RUNNER_ENVIRONMENT') == 'github-hosted':
        sdk = Path(os.environ['ANDROID_HOME'])
        ndk = sdk / 'ndk' / NDK
        if not (ndk / 'source.properties').is_file():
            subprocess.run([sdk / 'cmdline-tools/latest/bin/sdkmanager', f'--sdk_root={sdk}',
                            f'ndk;{NDK}'], check=True)
    else:
        ndk = Path(os.environ['ANDROID_NDK_HOME']).resolve()
    properties = (ndk / 'source.properties').read_text(encoding='utf-8')
    if not any(line.replace(' ', '') == f'Pkg.Revision={NDK}' for line in properties.splitlines()):
        raise RuntimeError(f'Expected Android NDK {NDK} at {ndk}')
    expose('ANDROID_NDK_HOME', ndk)
    tools = ndk / 'toolchains/llvm/prebuilt/linux-x86_64/bin'
    key = target.replace('-', '_')
    clang = str(tools / f'{target}28-clang')
    os.environ.update({
        f'CARGO_TARGET_{key.upper()}_LINKER': clang,
        f'CC_{key}': clang,
        f'CXX_{key}': clang + '++',
        f'AR_{key}': str(tools / 'llvm-ar'),
        f'CARGO_TARGET_{key.upper()}_RUSTFLAGS': '-C link-arg=-Wl,--no-undefined,-z,max-page-size=16384',
    })


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target', required=True)
    parser.add_argument('--mode', required=True)
    parser.add_argument('--out', required=True, type=Path)
    args = parser.parse_args()
    if not any(row['target'] == args.target and row['mode'] == args.mode for row in TARGETS):
        parser.error('Unsupported target/mode combination')
    if args.target.endswith('-ohos'):
        parser.error('Use CoreKit build_first_party_ohos.py with the .shinki/core.toml workflow row')
    args.out.mkdir(parents=True, exist_ok=True)
    subprocess.run(['rustup', 'target', 'add', args.target], cwd=ROOT, check=True)
    # Cross targets exercise the same VM and callback tests on the build host.
    subprocess.run(['cargo', 'test', '--locked', '--lib'], cwd=ROOT, check=True)
    if args.target.endswith('-windows-msvc'):
        expose('VCToolsRedistDir', redist())
    elif args.target.endswith('-android'):
        android(args.target)
    elif args.target.endswith('-apple-ios'):
        expose('IPHONEOS_DEPLOYMENT_TARGET', '15.0')
    elif args.target.endswith('-apple-darwin'):
        expose('MACOSX_DEPLOYMENT_TARGET', '13.0')
    with (args.out / 'cargo.jsonl').open('wb') as log:
        subprocess.run(['cargo', 'build', '--locked', '--release', '--lib', '--target',
                        args.target, '--message-format=json'], cwd=ROOT, stdout=log, check=True)


if __name__ == '__main__':
    main()
