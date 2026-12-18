import sys, importlib.util, importlib.machinery
loader = importlib.machinery.SourceFileLoader("b2f", "/root/.apio/packages/openxc7/libexec/bit2fasm")
spec = importlib.util.spec_from_loader("b2f", loader)
m = importlib.util.module_from_spec(spec); loader.exec_module(m)
m.bits_to_fasm(sys.argv[1], sys.argv[2], sys.argv[3], True, False)
