# v36 DMA bring-up findings (2026-11-30 .. 2026-12-02)

Image: v36 seed 4 (`c11-v36-fast.bit`, sha 0579339e...94), Gen1 x1, card in the x4 slot.
Driver: mcpubar 1.2.1.0 (source: `mcpubar.c` in the k7-pcie-driver repository; 1.2.1.0 is in its history notes).

## What works
- v36 on the plain MMIO path: `mcpu-scan-v36.exe test` passes (19 checks, also with k=3 and k=7 change lists).
  `widetest` passes (63 checks); full 256 KB scan takes 169 / 91 / 49 / 28 ms with 4 / 8 / 16 / 32-byte loads (same as v35).
- Driver 1.2.1 arms DMA. The card reports bus mastering on (status 0x6).
  Windows' PCI driver refuses BUS_INTERFACE_STANDARD (0xC00000BB), so the driver switches bus mastering on through
  IRP_MN_READ_CONFIG / IRP_MN_WRITE_CONFIG instead (1.2.0 failed here). DMA_INFO word 6 now reports that query status.
- Real DMA into PC RAM is correct for:
  - full 256 KB image copies (2048 x 128-byte bursts plus a sequence word);
  - empty syncs (sequence word only);
  - change-list syncs with 1 and 2 lines.
- No bursts were dropped at the address fence, and Windows logged no WHEA or PCIe errors.

## What fails (deterministic)
- A DMA "dirty" sync with **3 lines** (probe, 2026-12-02) or **7 lines** (test, 2026-11-30) wedges the card.
  - Its sequence word never arrives, and every MMIO read then returns 0xFFFFFFFF.
  - JTAG USER1 (MCP4 status block): the physical link is still up, so this is not a link reset.
  - `pnputil /restart-device` afterwards gives Code 10: even config-space reads fail. The transmit path is wedged,
    and that blocks the hard block's own config completions too.
  - Recovery needs an FPGA reload: a JTAG boot from flash (`vendor_flash\reload-from-flash.tcl`) and then a PC Restart,
    or a full power cycle. A plain Restart does not reload the FPGA.
- The list burst length equals the line count (`dn` = count, up to 32):

  | List length (DWORDs) | Result |
  |---|---|
  | 1, 2 | OK |
  | 3, 7 | Hang |
  | 16 (line bursts), 32 (full bursts) | OK |

  So far the failing lengths are **odd and 3 or more**, i.e. 2+ beats on the 64-bit port with a half-used last beat.

## Already ruled out
- The LitePCIe packetizer. `v36\test_dma_tlp.py` records raw PHY beats with random back-pressure for lengths
  1, 2, 3, 5, 7, 9, 31, 32 and the exact failing pattern. Every TLP is well-formed: header length = payload,
  last_be = 0 only for length 1.
- The engine RTL with a port model (`tb_dma.sv`: 9354 bursts with random stalls).
- Clock-domain crossings: the endpoint, mailbox and engine all run on the same 50 MHz sys clock.
- A link reset (the link stayed up).

## Most likely next steps
1. **Quick workaround (one rebuild):** always send list bursts with an even DWORD count by padding odd lengths with
   one extra word. That word lands inside the 16 KB list region, and the host ignores entries past `count`.
   If the hang is the odd-length path, this removes it. Re-run `--dma dmaprobe` and `--dma test`.
2. **Root cause:** co-simulate the real engine RTL against the generated LitePCIe endpoint, including the S7 PHY
   TX datapath (tkeep/be conversion), not the idealized port driver. Also run a post-synthesis (Yosys netlist)
   simulation of `mcpu_scan` under `tb_dma.sv`. The burst buffer was changed to LUTRAM late, to fix congestion.
3. Then run the planned `--dma bench` and `--dma run` offload comparisons.

## Tools added
- `mcpu-scan-v36.exe --dma dmaprobe`: steps sync sizes, printing each step before it runs.
- `vendor_flash\reload-from-flash.tcl`: JTAG reload of the FPGA from flash (no write).
- JTAG status readers: `jtag-status-readers\read-x4.tcl` + `decode-x4.py` (USER1 MCP4: link up, width, uptime ms).
