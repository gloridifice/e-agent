"""Compatibility entry point for local macOS builds; CI uses tools/package.py."""
import argparse
import subprocess
import sys
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    variants = parser.add_mutually_exclusive_group()
    variants.add_argument('--debug', dest='variant', action='store_const', const='debug')
    variants.add_argument('--preview', dest='variant', action='store_const', const='preview',
                          help='Build an optimized local Preview with experimental Desktop capabilities')
    parser.add_argument('--helpers-dir')
    args = parser.parse_args()
    if sys.platform != 'darwin':
        parser.error('Run on Apple Silicon macOS')
    command = [sys.executable, '-I', Path(__file__).resolve().parents[1] / 'package.py',
               '--variant', args.variant or 'release']
    if args.helpers_dir:
        command.extend(['--helpers-dir', args.helpers_dir])
    subprocess.run(command, check=True)


if __name__ == '__main__':
    main()
