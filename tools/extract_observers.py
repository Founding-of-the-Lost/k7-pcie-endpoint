"""Reduce a full observer-endpoint netlist to the part prepare_mcpu37.py transplants (project use only).

Keeps: the observer cells (history.*, oob_probe.*, rx_probe.*), which come from project RTL
(rtl/observers/*.v); the port connections (no parameters/attributes) of the four hard cells the
observers attach to; and the net names that carry boundary bits. Everything else is dropped.
usage: extract_observers.py full-endpoint-input.json out.json
"""
import json, sys

PFX = ('history.', 'oob_probe.', 'rx_probe.')
NATIVE = ['GTXE2_CHANNEL', 'PCIE_2_1', 'MMCME2_ADV', 'IBUFDS_GTE2']
j = json.load(open(sys.argv[1])); m = j['modules']['mcpu_pcie_endpoint']
cells = {n: c for n, c in m['cells'].items() if n.startswith(PFX)}
outs = {b for c in cells.values() for p, v in c['connections'].items() if c['port_directions'][p] == 'output' for b in v if isinstance(b, int)}
ins = {b for c in cells.values() for p, v in c['connections'].items() if c['port_directions'][p] == 'input' for b in v if isinstance(b, int)}
boundary = ins - outs
for t in NATIVE:
    found = [(n, c) for n, c in m['cells'].items() if c['type'] == t]
    assert len(found) == 1, t
    n, c = found[0]
    cells[n] = {'hide_name': c['hide_name'], 'type': t, 'parameters': {}, 'attributes': {},
                'port_directions': c['port_directions'], 'connections': c['connections']}
nets = {n: {'hide_name': v['hide_name'], 'bits': v['bits'], 'attributes': {}} for n, v in m['netnames'].items()
        if n.startswith(PFX) or any(isinstance(b, int) and b in boundary for b in v['bits'])}
srcs = sorted({c['attributes'].get('src', '').split(':')[0] for n, c in m['cells'].items() if n.startswith(PFX)} - {''})
out = {'creator': 'extract_observers.py', 'modules': {'mcpu_pcie_endpoint': {'attributes': {}, 'ports': {}, 'cells': cells, 'netnames': nets}}}
json.dump(out, open(sys.argv[2], 'w'), indent=1, sort_keys=True)
print('cells', len(cells), 'nets', len(nets), 'boundary', len(boundary))
print('observer cell sources:', *srcs, sep='\n  ')
