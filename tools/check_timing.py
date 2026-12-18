"""PASS/FAIL a nextpnr-xilinx timing report against the design's clock targets (MHz).
usage: check_timing.py timing.json SEED"""
import json, sys

NEED = {'clk125_clk': 125, 'from179_clk': 40, 'from558_clk': 125, 'pclk_clk': 125, 'v32.clk50_global': 50,
        's7pciephy_clkin_signal': 100, 'history.tck_clk': 50, 'oob_probe.source_global': 100, 'rx_probe.ref_global': 50}
f = json.load(open(sys.argv[1]))['fmax']
miss = [k for k in NEED if k not in f]
bad = [k for k, v in NEED.items() if k in f and f[k]['achieved'] < v]
print('seed', sys.argv[2], 'PASS' if not bad and not miss else 'FAIL ' + str(bad) + (' missing ' + str(miss) if miss else ''),
      {k: round(f[k]['achieved'], 1) for k in NEED if k in f})
