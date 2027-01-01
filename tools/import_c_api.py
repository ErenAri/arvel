"""Generate an Arvel implementation interface for one selected C prototype."""
import argparse
import json
import re
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('header')
parser.add_argument('symbol')
parser.add_argument('--module', required=True)
args = parser.parse_args()
ident = re.compile('[A-Za-z_][A-Za-z_0-9]*')
if not all(ident.fullmatch(x) for x in [args.symbol, *args.module.split('::')]):
    parser.error('expected identifiers for symbol and module components')
result = subprocess.run(['clang', '-x', 'c-header', '-std=c11', '-Werror', '-include', 'stdint.h',
                         '-fsyntax-only', '-Xclang', '-ast-dump=json', '--', args.header],
                        stdout=subprocess.PIPE)
if result.returncode:
    parser.error('cannot parse header with Clang')
matches = [d for d in json.loads(result.stdout)['inner']
           if d['kind'] == 'FunctionDecl' and d['name'] == args.symbol]
if len(matches) != 1:
    parser.error('expected one declaration of ' + args.symbol)
decl, = matches
params = decl.get('inner', [])
if (decl.get('storageClass') not in (None, 'extern') or decl.get('inline')
        or decl.get('variadic') or any(x['kind'] != 'ParmVarDecl' for x in params)):
    parser.error('expected a plain external prototype without attributes, body or varargs')
types = ', '.join(['int64_t'] * len(params)) or 'void'
if decl['type']['qualType'] != f'int64_t ({types})':
    parser.error('unsupported ABI, expected int64_t result and int64_t arguments or void')
# Parameter names are local to the C declaration. Avoid Arvel keywords.
fields = ', '.join(f'let arg{i}: i64' for i in range(len(params)))
print(f'api module {args.module};\npub fn {args.symbol}({fields}) -> i64;')
