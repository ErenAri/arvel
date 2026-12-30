"""Quantize stories15M using the same library as the decode probe."""
import ctypes
import os
import sys

import llama_cpp as llama

params = llama.llama_model_quantize_default_params()
params.ftype = llama.LLAMA_FTYPE_MOSTLY_Q4_0
params.nthread = 3
params.allow_requantize = False
raise SystemExit(llama.llama_model_quantize(os.fsencode(sys.argv[1]), os.fsencode(sys.argv[2]),
                                          ctypes.byref(params)))
