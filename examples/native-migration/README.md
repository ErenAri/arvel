# Move one C function to Arvel

From the repository root, build the current compiler with
`cargo build --locked --release -p arvel-cli`, then run
`bash examples/native-migration/test.sh`. The Linux probe uses Clang,
mold, Python 3, CMake 3.20+, Ninja, Meson, binutils and C/C++17 compilers.

Start with the C contract in [legacy.h](legacy.h). To generate a matching
Arvel API for an implementation you write yourself, run

```sh
python3 tools/import_c_api.py examples/native-migration/legacy.h limit_value --module migration::limits
```

This prototype imports one C declaration as an Arvel export. It does
not call an external C library or translate a C function body. Use
trusted headers with standard include paths. The importer expects one
ordinary prototype returning int64_t, with int64_t arguments or (void).
It rejects pointers, variadics, other types and attributed declarations.
Choose names legal in both languages. The [profile](../../docs/spec/native-v1.md)
defines the scope. Arguments are passed by value. No storage changes owner.

The example requires low <= high and clamps signed inputs to that range.
[limits.hpp](limits.hpp) wraps the C ABI. The host sources stay fixed.
CMake uses ARVEL_LIBRARY and Meson uses arvel_library. Set the option
to the absolute path of liblimits.so or liblimits.a beside generated.h.
Clear it to restore legacy.c. The test exercises both build systems,
rejects conflicting declarations, runs the original CMake consumers
against a second shared object, then restores the first binary.
This checks compatibility across two implementations built by one
compiler revision. It makes no cross-release ABI commitment.
