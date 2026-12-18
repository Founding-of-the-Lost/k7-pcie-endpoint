# Local BSD-2-Clause derivative of pinned LitePCIe wishbone.py.
# Retain write byte enables and propagate read errors.
# v35: multi-DWORD Memory Reads are answered with multi-DWORD completions.
#   - Each request (1..1024 DW) is read into a 32-DW buffer one 128-byte-aligned block at a time.
#   - One completion is sent per block, so completions only split at 128B-aligned addresses:
#     legal for a Read Completion Boundary of either 64B or 128B, and never above the 128B minimum MPS.
#   - A Wishbone error ends the request with one error completion (no data), as before.
#   - Single-DW reads produce the same single completion as v34.
#
# This file is part of LitePCIe.
#
# Copyright (c) 2015-2026 Florent Kermarrec <florent@enjoy-digital.fr>
# SPDX-License-Identifier: BSD-2-Clause

from migen import *

from litex.gen import *

from litex.soc.interconnect import wishbone

from litepcie.common import *

BLOCK_DW = 32   # 128 bytes

# Helpers ------------------------------------------------------------------------------------------

def map_wishbone_dat(address, data, wishbone_dat, qword_aligned=False):
    # Exit early if data width is 32 bits to avoid a zero-width slice.
    if len(data) == 32:
        return [wishbone_dat.eq(data)]

    return [
        If(qword_aligned,
            If(address[2],
                wishbone_dat.eq(data[:32])
            ).Else(
                wishbone_dat.eq(data[32:])
            )
        ).Else(
            wishbone_dat.eq(data[:32])
        )
    ]

def popcount4(be):
    return sum(be[n] for n in range(4))

# MCPUWishboneMaster -------------------------------------------------------------------------------

class MCPUWishboneMaster(LiteXModule):
    def __init__(self, endpoint,
        address_decoder = lambda a: 1,
        base_address    = 0x00000000,
        qword_aligned   = False):
        self.bus = self.wishbone = wishbone.Interface()

        # # #

        port = endpoint.crossbar.get_slave_port(address_decoder)
        assert len(port.source.dat) == 64, "v35 completion packing assumes a 64-bit completion stream"

        # Request state.
        request_adr      = Signal(32)
        request_first_be = Signal(4)
        request_last_be  = Signal(4)
        request_req_id   = Signal(16)
        request_tc       = Signal(3)
        request_attr     = Signal(2)
        request_tag      = Signal(8)
        remaining        = Signal(11)                 # DWORDs not yet read (1..1024)
        word_adr         = Signal.like(self.bus.adr)  # next Wishbone word address
        dword_index      = Signal(11)                 # DWORDs read so far in this request
        byte_count       = Signal(12)                 # remaining Byte Count for the next completion
        read_error       = Signal()

        # Block state.
        chunk_n      = Signal(6)    # DWORDs in the current block (1..32)
        chunk_i      = Signal(6)    # DWORDs read into the buffer
        chunk_start  = Signal(11)   # dword_index of the block's first DWORD
        chunk_bytes  = Signal(8)    # enabled bytes in the current block
        beat         = Signal(5)
        buf          = Array(Signal(32, name="rdbuf{}".format(n)) for n in range(BLOCK_DW))

        # Request byte count (unchanged LitePCIe semantics, incl. zero-length reads).
        first_byte_count   = Signal(3)
        last_byte_count    = Signal(3)
        request_byte_count = Signal(12)
        req_len            = Signal(11)
        self.comb += [
            first_byte_count.eq(popcount4(port.sink.first_be)),
            last_byte_count.eq(popcount4(port.sink.last_be)),
            req_len.eq(Mux(port.sink.len == 0, 1024, port.sink.len)),
            If(req_len == 1,
                request_byte_count.eq(Mux(first_byte_count == 0, 1, first_byte_count)),
            ).Else(
                request_byte_count.eq(first_byte_count + last_byte_count + 4*(req_len - 2)),
            ),
        ]

        # Byte enables of the DWORD being read now.
        current_be = Signal(4)
        self.comb += If(dword_index == 0,
                current_be.eq(request_first_be)
            ).Elif(remaining == 1,
                current_be.eq(request_last_be)
            ).Else(
                current_be.eq(0xf)
            )

        # Lower address offset of the first enabled byte of the request.
        first_lower_offset = Signal(2)
        self.comb += If(request_first_be[0] | (request_first_be == 0),
                first_lower_offset.eq(0)
            ).Elif(request_first_be[1],
                first_lower_offset.eq(1)
            ).Elif(request_first_be[2],
                first_lower_offset.eq(2)
            ).Else(
                first_lower_offset.eq(3)
            )

        # Block size: up to the next 128B-aligned address, capped by what remains.
        space = Signal(6)
        self.comb += space.eq(BLOCK_DW - word_adr[0:5])

        # Wishbone Master FSM.
        self.fsm = fsm = FSM(reset_state="IDLE")
        fsm.act("IDLE",
            If(port.sink.valid & port.sink.first,
                If(port.sink.we,
                    If((port.sink.len == 1) & port.sink.last, NextState("DO-WRITE")).Else(NextState("DROP-WRITE"))
                ).Else(
                    NextValue(request_adr,      port.sink.adr),
                    NextValue(request_first_be, port.sink.first_be),
                    NextValue(request_last_be,  port.sink.last_be),
                    NextValue(request_req_id,   port.sink.req_id),
                    NextValue(request_tc,       port.sink.tc),
                    NextValue(request_attr,     port.sink.attr),
                    NextValue(request_tag,      port.sink.tag),
                    NextValue(remaining,        req_len),
                    NextValue(word_adr,         port.sink.adr[2:32] + (base_address >> 2)),
                    NextValue(dword_index,      0),
                    NextValue(byte_count,       request_byte_count),
                    NextValue(read_error,       0),
                    NextState("BLOCK")
                )
            ).Else(
                port.sink.ready.eq(1)
            )
        )
        fsm.act("BLOCK",
            NextValue(chunk_n,     Mux(remaining < space, remaining, space)),
            NextValue(chunk_i,     0),
            NextValue(chunk_start, dword_index),
            NextValue(chunk_bytes, 0),
            NextValue(beat,        0),
            NextState("DO-READ")
        )
        self.comb += [
            self.bus.sel.eq(Mux(fsm.ongoing("DO-READ"), current_be, port.sink.first_be)),
            If(fsm.ongoing("DO-READ"),
                self.bus.adr.eq(word_adr),
            ).Else(
                self.bus.adr.eq(port.sink.adr[2:] + (base_address >> 2)),
            ),
        ]
        self.sync += [
            map_wishbone_dat(
                address       = port.sink.adr,
                data          = port.sink.dat,
                wishbone_dat  = self.bus.dat_w,
                qword_aligned = qword_aligned,
            ),
            If(fsm.ongoing("DO-READ") & self.bus.ack,
                buf[chunk_i[0:5]].eq(self.bus.dat_r)
            ),
        ]
        fsm.act("DROP-WRITE", port.sink.ready.eq(1), If(port.sink.valid & port.sink.last, NextState("IDLE")))
        fsm.act("DO-WRITE",
            self.bus.stb.eq(1),
            self.bus.we.eq(1),
            self.bus.cyc.eq(1),
            If(self.bus.ack | self.bus.err,
                port.sink.ready.eq(1),
                NextState("IDLE")
            )
        )
        fsm.act("DO-READ",
            self.bus.stb.eq(1),
            self.bus.we.eq(0),
            self.bus.cyc.eq(1),
            If(self.bus.err,
                NextValue(read_error, 1),
                NextState("ISSUE-ERROR-COMPLETION")
            ).Elif(self.bus.ack,
                NextValue(chunk_bytes, chunk_bytes + popcount4(current_be)),
                NextValue(word_adr,    word_adr + 1),
                NextValue(dword_index, dword_index + 1),
                NextValue(remaining,   remaining - 1),
                NextValue(chunk_i,     chunk_i + 1),
                If(chunk_i + 1 == chunk_n, NextState("ISSUE-READ-COMPLETION"))
            )
        )

        # Completion stream.
        nbeats    = Signal(6)
        last_beat = Signal()
        self.comb += [
            nbeats.eq((chunk_n + 1) >> 1),
            last_beat.eq(beat + 1 == nbeats),
        ]
        in_error = fsm.ongoing("ISSUE-ERROR-COMPLETION")
        self.comb += [
            port.source.first.eq(in_error | (beat == 0)),
            port.source.last.eq(in_error | last_beat),
            port.source.len.eq(Mux(in_error, 1, chunk_n)),
            port.source.byte_count.eq(byte_count),
            port.source.err.eq(in_error),
            port.source.tag.eq(request_tag),
            port.source.adr.eq(Mux(chunk_start == 0,
                request_adr + first_lower_offset,
                request_adr + 4*chunk_start)),
            port.source.cmp_id.eq(endpoint.phy.id),
            port.source.req_id.eq(request_req_id),
            port.source.tc.eq(request_tc),
            port.source.attr.eq(request_attr),
            port.source.dat.eq(Cat(buf[Cat(0, beat)], buf[Cat(1, beat)])),
        ]
        fsm.act("ISSUE-READ-COMPLETION",
            port.source.valid.eq(1),
            If(port.source.ready,
                If(last_beat,
                    NextValue(byte_count, byte_count - chunk_bytes),
                    If(remaining == 0,
                        port.sink.ready.eq(1),
                        NextState("IDLE"),
                    ).Else(
                        NextState("BLOCK"),
                    )
                ).Else(
                    NextValue(beat, beat + 1),
                )
            )
        )
        fsm.act("ISSUE-ERROR-COMPLETION",
            port.source.valid.eq(1),
            If(port.source.ready,
                port.sink.ready.eq(1),
                NextState("IDLE"),
            )
        )
