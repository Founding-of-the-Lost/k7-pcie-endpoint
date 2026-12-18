# v36 debug: do MMIO reads/writes still complete when the endpoint also has a write-only master port
# (idle, wired like generate-endpoint.py v36)? Same PC model as test_multidw_read.py.
import sys
from pathlib import Path
import os
G = Path(os.environ['MCPU_DEPS'])  # checkouts of migen, litex, litepcie
GEN = Path(__file__).resolve().parent.parent / 'gen'
for name in ['migen', 'litex', 'litepcie']:
    sys.path.insert(0, str(G / name))
sys.path.insert(0, str(G / 'litepcie'))
sys.path.insert(0, str(GEN))
from migen import *
from migen.sim import run_simulation, passive
from litex.gen import LiteXModule
from litepcie.core import LitePCIeEndpoint
from test.model.host import Host
from test.model.tlp import RD32, CPLD
from mcpu_wishbone_control import MCPUWishboneMaster

WITH_MASTER = sys.argv[1] == "1"
MEM = [0x1000 + i for i in range(1024)]

class DUT(LiteXModule):
    def __init__(self):
        self.host = Host(64, root_id=0x100, endpoint_id=0x400, bar0_size=4096)
        self.endpoint = LitePCIeEndpoint(self.host.phy, endianness="little", max_pending_requests=4)
        if WITH_MASTER:
            dport = self.endpoint.crossbar.get_master_port(write_only=True)
            ds = dport.source
            self.comb += [ds.we.eq(1), ds.req_id.eq(self.host.phy.id), ds.tag.eq(0), ds.channel.eq(dport.channel),
                          ds.user_id.eq(0), dport.sink.ready.eq(1), ds.valid.eq(0)]
        self.bridge = MCPUWishboneMaster(self.endpoint)

@passive
def wb_slave(dut):
    bus = dut.bridge.bus
    while True:
        yield bus.ack.eq(0)
        yield
        if (yield bus.cyc) and (yield bus.stb):
            a = (yield bus.adr) % 1024
            if (yield bus.we): MEM[a] = (yield bus.dat_w)
            yield bus.dat_r.eq(MEM[a]); yield bus.ack.eq(1)
            yield
            yield bus.ack.eq(0)

def rd(dut, word, length=1):
    phy = dut.host.phy
    r = RD32(); r.fmt = 0; r.type = 0; r.tc = 0; r.attr = 0; r.length = length; r.first_be = 0xf
    r.last_be = 0 if length == 1 else 0xf; r.address = word << 2; r.requester_id = 0x100; r.tag = 5
    yield from phy.send_blocking(r.encode_dwords())
    for _ in range(3000):
        d = phy.receive()
        if d is not None:
            return CPLD(d)
        yield
    return None

def main(dut):
    for _ in range(50): yield
    res = []
    for w in [0, 1, 0x100, 0x200]:
        c = yield from rd(dut, w)
        res.append(None if c is None else (c.status, c.data[:1]))
    yield from dut.host.chipset.wr32(3, [0xabcd1234])
    for _ in range(200): yield
    c = yield from rd(dut, 3)
    res.append(None if c is None else (c.status, [hex(x) for x in c.data[:1]]))
    print("with_master", WITH_MASTER, res)

dut = DUT()
run_simulation(dut, {"sys": [main(dut), wb_slave(dut), dut.host.phy.phy_sink.generator(), dut.host.phy.phy_source.generator()]}, {"sys": 10})
