# v36 hang hunt: drive the write-only master port like mcpu_scan does and record the RAW beats the
# endpoint hands the PHY (dat + be), with random PHY back-pressure. For every write TLP, check that
# the header length field equals the number of payload DWORDs the PHY is told are valid, and that
# first/last BE follow the spec (len 1 -> last_be 0). Also checks completion TLPs don't get stuck.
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

random.seed(int(sys.argv[1]) if len(sys.argv) > 1 else 1)
STALL = float(sys.argv[2]) if len(sys.argv) > 2 else 0.3
BASE = 0x6fdb9000

class DUT(LiteXModule):
    def __init__(self):
        self.host = Host(64, root_id=0x100, endpoint_id=0x400, bar0_size=4096)
        self.endpoint = LitePCIeEndpoint(self.host.phy, endianness="little", max_pending_requests=4)
        self.port = self.endpoint.crossbar.get_master_port(write_only=True)
        self.comb += self.port.sink.ready.eq(1)

beats = []   # (dat, be, last) as seen on the PHY TX
@passive
def phy_tx(dut):
    s = dut.host.phy.sink   # endpoint -> PHY
    while True:
        r = random.random() >= STALL
        yield s.ready.eq(r)
        yield
        if r and (yield s.valid):
            beats.append(((yield s.dat), (yield s.be), (yield s.last)))

def bursts():
    # exactly the failing op (dirty sync, 7 lines) followed by the k=1 one and odd sizes
    out = [(0x40000, list(range(0x100, 0x107)))]                         # list burst dn=7
    for line in [5, 99, 1234, 2047, 3000, 4000, 4095]:
        out.append((line * 64, [line << 8 | j for j in range(16)]))
    out.append((0x44000, [4]))
    for n in [1, 2, 3, 5, 7, 9, 31, 32]:
        out.append((0x40000 + 128 * n, [n << 16 | j for j in range(n)]))
    return out

def main(dut):
    p = dut.port.source
    for _ in range(20): yield
    for off, words in bursts():
        nb = (len(words) + 1) // 2
        for b in range(nb):
            lo = words[2*b]; hi = words[2*b+1] if 2*b+1 < len(words) else 0xDEADBEEF
            yield p.valid.eq(1); yield p.first.eq(b == 0); yield p.last.eq(b == nb - 1)
            yield p.we.eq(1); yield p.adr.eq(BASE + off); yield p.len.eq(len(words))
            yield p.req_id.eq(0x400); yield p.tag.eq(0); yield p.channel.eq(dut.port.channel); yield p.user_id.eq(0)
            yield p.dat.eq((hi << 32) | lo)
            yield
            while not (yield p.ready): yield
        yield p.valid.eq(0)
        for _ in range(random.choice([0, 1, 4])): yield
    for _ in range(2000): yield
    # split beats into TLPs and check
    tlps, cur = [], []
    for d, be, last in beats:
        cur.append((d, be))
        if last:
            tlps.append(cur); cur = []
    exp = bursts()
    bad = 0
    for i, t in enumerate(tlps):
        dws = []
        for d, be in t:
            for h in range(2):
                bb = (be >> (4 * h)) & 0xf
                if bb:
                    dws.append((d >> (32 * h)) & 0xffffffff)
        h0, h1, h2 = dws[0], dws[1], dws[2]
        fmt, length = (h0 >> 29) & 3, h0 & 0x3ff
        first_be, last_be = h1 & 0xf, (h1 >> 4) & 0xf
        pay = dws[3:]
        ok = fmt == 2 and length == len(pay) and (last_be == 0) == (length == 1) and first_be == 0xf
        if i < len(exp):
            ok = ok and pay == exp[i][1] and h2 == BASE + exp[i][0]
        if not ok:
            bad += 1
            print(f"BAD tlp {i}: fmt {fmt} len {length} payload {len(pay)} first_be {first_be:#x} last_be {last_be:#x} addr {h2:#x} "
                  f"beats_be {[hex(be) for _, be in t]}")
    print("tlps", len(tlps), "expected", len(exp), "bad", bad, "leftover beats", len(cur))
    print("DMA_TLP_TB_PASS" if bad == 0 and len(tlps) == len(exp) and not cur else "DMA_TLP_TB_FAIL")

dut = DUT()
run_simulation(dut, {"sys": [main(dut), phy_tx(dut), dut.host.phy.phy_source.generator()]}, {"sys": 10})
