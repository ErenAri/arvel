project('arvel-migration', 'c', 'cpp', default_options: ['cpp_std=c++17'])
lib = get_option('arvel_library')
if lib == ''
  limits = declare_dependency(link_with: static_library('limits', 'legacy.c'))
else
  dir = import('fs').parent(lib)
  limits = declare_dependency(compile_args: ['-DUSE_ARVEL', '-I' + dir],
    link_args: [lib, '-lm', '-Wl,-rpath,' + dir])
endif
foreach lang : ['c', 'cpp']
  test(lang, executable('host_' + lang, 'host.' + lang, dependencies: limits))
endforeach
