"""Build interface-only blackbox stubs of the 7-series hard primitives from YOUR OWN Vivado install.

These stubs are needed only so that yosys-slang can parse the Vivado-generated pcie_7x IP; they are
derived from AMD files and are therefore NOT part of this repository. Run this once after installing
Vivado (any edition; the tested build used 2025.2).

usage: make_vendor_stubs.py VIVADO_DIR OUT_DIR
  VIVADO_DIR  e.g. /mnt/c/AMDDesignTools/2025.2/Vivado  (contains data/verilog/src/unisims)
  OUT_DIR     where the stub .v files are written

For each primitive: keep the header comment, drop `ifdef XIL_TIMING blocks, keep the module header and
every top-level parameter/input/output/inout declaration, drop everything else, mark it (* blackbox *).
BRAM_TDP_MACRO is copied with its simulation-only initial block wrapped in translate_off/on.
"""
import re, sys
from pathlib import Path

PRIMS = ['BUFG', 'BUFGCE', 'BUFGCTRL', 'BUFH', 'BUFHCE', 'FDCE', 'FDPE', 'FDRE', 'FDSE', 'GTXE2_CHANNEL',
         'GTXE2_COMMON', 'IBUFDS_GTE2', 'MMCME2_ADV', 'PCIE_2_1', 'PLLE2_ADV', 'RAMB18E1', 'RAMB36E1']
MARK = '// LOCAL INTERFACE-ONLY DERIVATIVE for native FPGA hard primitive.\n'


def drop_timing(lines):
    out, depth = [], 0
    for ln in lines:
        s = ln.strip()
        if depth:
            if s.startswith('`ifdef') or s.startswith('`ifndef'):
                depth += 1
            elif s.startswith('`endif'):
                depth -= 1
            out.append(None)
            continue
        if re.match(r'`ifdef\s+XIL_TIMING', s):
            depth = 1; out.append(None); continue
        out.append(ln)
    return out


def stub(name, text):
    lines = text.splitlines(keepends=True)
    i = next(k for k, l in enumerate(lines) if l.lstrip().startswith('`timescale'))
    head = ''.join(lines[:i])
    body = drop_timing(lines[i:])
    m = next(k for k, l in enumerate(body) if l is not None and re.match(r'\s*module\s+' + name + r'\b', l))
    hdr, k = [], m
    while True:
        l = body[k]; k += 1
        hdr.append('' if l is None else l)
        if l is not None and re.search(r'\)\s*;', l):
            break
    decls, nest = [], 0
    for l in body[k:]:
        if l is None:
            continue
        s = l.strip()
        if re.match(r'endmodule\b', s):
            break
        if re.match(r'(function|task)\b', s): nest += 1
        if re.match(r'end(function|task)\b', s): nest -= 1; continue
        if nest == 0 and re.match(r'(parameter|input|output|inout)\b', s):
            decls.append(s + '\n')
    hdr[0] = '(* blackbox *) ' + hdr[0].lstrip()
    return head + '\n' + MARK + ''.join(hdr) + ''.join(decls) + 'endmodule\n'


def main():
    viv, out = Path(sys.argv[1]), Path(sys.argv[2]); out.mkdir(parents=True, exist_ok=True)
    src = viv / 'data/verilog/src'
    for p in PRIMS:
        (out / (p + '.v')).write_text(stub(p, (src / 'unisims' / (p + '.v')).read_text(errors='replace')), newline='\n')
    b = (src / 'unimacro/BRAM_TDP_MACRO.v').read_text(errors='replace').splitlines(keepends=True)
    s = next(k for k, l in enumerate(b) if l.rstrip() == '   initial')
    depth, e = 0, None
    for k in range(s + 1, len(b)):
        code = re.sub(r'"[^"]*"', '""', b[k]).split('//')[0]
        depth += len(re.findall(r'\bbegin\b', code)) - len(re.findall(r'\bend\b', code))
        if depth == 0:
            e = k; break
    b[s] = '   // synthesis translate_off\ninitial\n'
    b[e] = b[e] + '// synthesis translate_on\n\n'
    (out / 'BRAM_TDP_MACRO_synthesis.v').write_text(''.join(b), newline='\n')
    print('stubs written:', len(PRIMS) + 1)


if __name__ == '__main__':
    main()
