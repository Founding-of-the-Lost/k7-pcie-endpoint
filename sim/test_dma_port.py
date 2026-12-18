# v36: drive a LitePCIe write-only master port exactly as mcpu_scan's DMA engine does
# (adr = bytes, len = DWORDs, dat = {DW[2b+1], DW[2b]} per 64-bit beat, first/last per burst, we=1)
# and check, through LitePCIe's PC model, that every DWORD lands at the right host address.
# Also reports the byte-lane convention host software must apply (same endianness setting as v35).
import random, sys
from pathlib import Path
import os
G = Path(os.environ['MCPU_DEPS'])  # checkouts of migen, litex, litepcie
GEN = Path(__file__).resolve().parent.parent / 'gen'
for name in ['migen', 'litex', 'litepcie']:
    sys.path.insert(0, str(G / name))
sys.path.insert(0, str(G / 'litepcie'))
from migen import *
from migen.sim import run_simulation, passive
from litex.gen import LiteXModule
from litepcie.core import LitePCIeEndpoint
from test.model.host import Host

BASE, SIZE = 0x0012_0000, 0x45000
random.seed(7)

class DUT(LiteXModule):
    def __init__(self):
        self.host = Host(64, root_id=0x100, endpoint_id=0x400, bar0_size=4096)
        self.endpoint = LitePCIeEndpoint(self.host.phy, endianness="little", max_pending_requests=4)
        self.port = self.endpoint.crossbar.get_master_port(write_only=True)
        self.comb += self.port.sink.ready.eq(1)

def bursts():
    out = []
    for b in range(64):                                    # full-image style: 32 DW, 128 B aligned
        out.append((b * 128, [random.getrandbits(32) for _ in range(32)]))
    for n in [1, 2, 3, 15, 16, 17, 31]:                    # list-style partial bursts
        out.append((0x40000 + 128 * n, [random.getrandbits(32) for _ in range(n)]))
    for line in [0, 1, 777, 4095]:                         # dirty-line style: 16 DW at line*64
        out.append((line * 64, [random.getrandbits(32) for _ in range(16)]))
    out.append((0x44000, [0x00000007]))                    # sequence word
    return out

def main(dut):
    p = dut.port.source
    dut.host.malloc(BASE, SIZE)
    dut.host.chipset.enable()
    for _ in range(20): yield
    expect = {}
    for off, words in bursts():
        nb = (len(words) + 1) // 2
        for b in range(nb):
            lo = words[2*b]; hi = words[2*b+1] if 2*b+1 < len(words) else 0
            yield p.valid.eq(1); yield p.first.eq(b == 0); yield p.last.eq(b == nb - 1)
            yield p.we.eq(1); yield p.adr.eq(BASE + off); yield p.len.eq(len(words))
            yield p.req_id.eq(0x400); yield p.tag.eq(0); yield p.channel.eq(dut.port.channel); yield p.user_id.eq(0)
            yield p.dat.eq((hi << 32) | lo)
            yield
            while not (yield p.ready): yield
        yield p.valid.eq(0)
        for _ in range(random.choice([0, 0, 3])): yield
        for i, w in enumerate(words): expect[off // 4 + i] = w
    for _ in range(3000): yield
    buf = dut.host.buffer
    bs = lambda x: int.from_bytes(x.to_bytes(4, 'little'), 'big')
    ident = all(buf[k] == v for k, v in expect.items())
    swapped = all(buf[k] == bs(v) for k, v in expect.items())
    untouched = sum(1 for k in range(len(buf)) if k not in expect and buf[k] != 0)
    print("dwords checked", len(expect), "identity", ident, "byteswap", swapped, "stray writes", untouched)
    if (ident or swapped) and untouched == 0:
        print("lane convention:", "identity" if ident else "byteswap")
        print("DMA_PORT_TB_PASS")
    else:
        bad = [(k, hex(buf[k]), hex(v)) for k, v in expect.items() if buf[k] != v][:8]
        print("FAIL", bad)

dut = DUT()
run_simulation(dut, {"sys": [main(dut), dut.host.generator(), dut.host.chipset.generator(),
                             dut.host.phy.phy_sink.generator(), dut.host.phy.phy_source.generator()]},
               {"sys": 10})
