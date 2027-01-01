# Native interface profile, revision 1

This draft specifies a testable subset of the development compiler for
Linux x86-64 and AArch64. The older V0 design documents and the separate
bootstrap implementation cover different scopes. This profile does not
define the full language or promise compatibility across releases.

## Syntax

The following EBNF describes the exported declarations accepted by this
profile. Quoted tokens are literal, braces indicate repetition and square
brackets indicate an optional part. Separate adjacent words with whitespace.

```text
api        = "api" "module" path ";" declaration { declaration } ;
path       = identifier "::" identifier ;
declaration = { contract } "pub" "fn" identifier "(" [ params ] ")" "->" "i64" ";" ;
params     = param { "," param } ;
param      = "let" identifier ":" "i64" ;
contract   = "@no_alloc" | "@no_block" | "@no_hidden_copy" ;
identifier = letter { letter | digit | "_" } ;
```

Letters and digits are ASCII. Identifiers must be valid nonreserved
names in Arvel and the consuming language. The implementation module
must have the same path. Each declaration requires a definition with
the same function name, argument types in order and result type.
Parameter names are local to each declaration or definition.

## Calling rules

An export uses the platform C calling convention and the unqualified
function name. An i64 value maps to int64_t, passed and returned by
value. Zero arguments correspond to a C prototype with (void).
C++ callers use C linkage. No parameter conveys pointer validity or
storage ownership. Pointers, aggregates, exceptions, variadics and
callbacks lie outside this profile. A caller must satisfy the documented
preconditions of the selected routine.

The compiler must reject a violation of a declared source contract on
a full build. [Contract semantics](../RESOURCE_CONTRACTS.md) define
which operations the verifier can certify. Resource checks on machine
code have a narrower target scope.

## Conformance

The [native migration test](../../examples/native-migration/test.sh)
compiles the original and generated declarations together. A conflicting
result type must fail compilation. Both C and C++ consumers must observe
the same signed clamp results after changing the provider, including the
original C and both Arvel library formats. The test also exercises shared
library replacement without recompiling the consumers.
