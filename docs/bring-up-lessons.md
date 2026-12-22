# Bring-up lessons: PCIe with the open 7-series flow on a Kintex-7

This is what it took to get a PCIe Gen1 endpoint with DMA working on a Kintex-7 (XC7K325T) using Yosys,
nextpnr-xilinx (openXC7) and prjxray instead of Vivado's implementation flow. Each item cost real debugging time.
Most of them are invisible in simulation: the design simulated fine and the card still did not appear on the bus.

The build script (`scripts/build.sh`) applies every fix below automatically. This page explains why each one is there.

## 1. The card must configure fast enough for the BIOS
- The default bitstream boots from SPI flash in single-bit mode at a low clock. That took tens of seconds,
  far past the moment the BIOS scans the PCIe bus. The card was simply not there yet.
- `tools/fastboot.py` patches the finished `.bit`: it inserts the SPI x4 read command after the sync word and raises
  the configuration clock (the same settings Vivado writes for SPI bus width 4 and a 50 MHz config rate).
- With the patch the FPGA is configured well before enumeration.

## 2. The card only enumerates from flash after a full power-on
- Loading the image over JTAG into the FPGA and then restarting the PC never produced a working card.
- Flashing the image and then fully powering the PC off and on did.
- A normal PC restart does **not** reload the FPGA. After flashing, either power-cycle, or tell the FPGA to reboot from
  flash (Vivado's `boot_hw_device`) and then restart the PC.
- On Windows, "Shut down" with Fast Startup is a hibernate, not a fresh boot. Use Restart for a new PCI scan.

## 3. GTX reference-clock selector ties are dropped (hand-routed)
- The GTX transceiver's `CPLLREFCLKSEL` input is a 3-bit constant (3'b010 here: use GTREFCLK1).
- Legacy nextpnr-xilinx drops these constant ties during I/O packing. The transceiver then has no valid reference
  clock and the link cannot come up.
- `data/selector-fix.fasm` routes the three bits by hand (VCC / ground fan-out through the interconnect tile next to
  each GTX channel). It is 9 routing features per lane. They were derived from prjxray-db.
- `scripts/build.sh` step 4a adds them only if nextpnr did not route the selector, and stops if any of the
  interconnect muxes it needs is already in use.

## 4. `IBUFDS_GTE2` IN_USE normalization
- The reference-clock input buffer's configuration bits written by the legacy flow did not match what a working
  design uses. `tools/normalize-ibuf-fabric-flag.py` fixes them. It reimplements the behaviour of an openXC7
  nextpnr pull request (#97) without copying its code.

## 5. PCIe hard-block input delays (the link never trained without them)
- This was the hardest one. Everything looked correct, but the link never trained.
- Vivado enables an input delay (`DELAYn` on the `PCIE_INT_INTERFACE` IMUX outputs) on every fabric signal that
  drives the `PCIE_2_1` hard block. This is a hold-time fix at the fabric-to-hard-block boundary.
  The open flow does not set these bits.
- The working rule, confirmed against two Vivado reference designs: enable the delay on every
  `PCIE_INT_INTERFACE` IMUX output that drives a used `PCIE_2_1` input. For this design that is 372 features.
- `tools/adddelays.py` decodes the bitstream, finds the driven inputs, and adds the delays.
  `tools/delaygap.py` audits that nothing was missed. `data/pcie-int-delays.fasm` is the reference set for this design.
- A design that drives other hard-block inputs must apply the same rule to those pins.

## 6. PCIe buffer RAM output register had no clock
- After the link trained, received TLPs silently disappeared.
- Cause: the synthesized PCIe buffer RAMs (RAMB36E1) used the port-B output register (`DOB_REG=1`), but `REGCLKB`
  was left unconnected. Read data never left the register.
- `tools/prepare_mcpu37.py` connects `REGCLKB` to the same clock as the read port (8 RAMs).
- Lesson: when a working and a failing build differ, compare every cell next to the hard block, including RAM clock pins.

## 7. Odd-length memory-write TLPs wedge the transmit path
- DMA writes with an odd payload of 3 or more DWORDs hung the card. After the hang even config-space reads failed,
  and only an FPGA reload recovered it.
- The LitePCIe packetizer and the DMA engine RTL were both ruled out in simulation. The root cause is still open.
- Workaround: the DMA engine pads list bursts to an even DWORD count. The padding word lands inside the buffer
  and the host ignores it. See `results/v36-dma-findings-20261202.md`.

## 8. Bus mastering on Windows
- The Windows PCI driver refused the `BUS_INTERFACE_STANDARD` query for this device.
- The driver switches bus mastering on through config-space read/write IRPs instead. See the
  [k7-pcie-driver](https://github.com/Founding-of-the-Lost/k7-pcie-driver) repository.

## 9. BAR words can arrive byte-reversed
- The LitePCIe PHY and the endpoint can disagree on byte order, so each 32-bit BAR word arrives byte-reversed.
  This happened from the v30 images on.
- The host tools and the driver do not assume an order: they read a known magic word and swap if needed.

## 10. Audits that caught real problems
- `tools/constcheck2.py`: every constant-tied hard-block input really is constant in the final bitstream.
- `tools/intent.py`: the routed netlist and the decoded bitstream agree on the hard blocks
  (for the tested build: GTX 294 features OK, PCIE_2_1 773 OK).
- `tools/delaygap.py`: all required input delays are present.
- Run them on every build. A build that fails an audit is not worth flashing.

## Board facts (Kintex-7 "Base C", XC7K325T-2FFG676)
Checked against a working bitstream or a measurement on this board.

| Signal | Pin(s) | Notes |
|---|---|---|
| 50 MHz clock | G22 | LVCMOS33 |
| PCIe PERST# | A12 | LVCMOS33. Some community board files say LVCMOS18; that is wrong for this board. |
| PCIe reference clock (100 MHz) | K6 / K5 | |
| Lane 0 RX / TX | J4, J3 / H2, H1 | GTX_X0Y3 |
| Lane 1 RX / TX | L4, L3 / K2, K1 | GTX_X0Y2 |
| Lane 2 RX / TX | N4, N3 / M2, M1 | GTX_X0Y1 |
| Lane 3 RX / TX | R4, R3 / P2, P1 | GTX_X0Y0 |
| SPI flash D0-D3 | B24, A25, B22, A22 | MX25L256 (32 MB). Program it at a slow JTAG clock (6 MHz worked). |
| Flash chip select | C23 | |

Note the lane order: PCIe lane *i* is on transceiver GTX_X0Y(3-*i*).

Other board notes:
- The board has 1 GB of DDR3 (two 16-bit parts on a 32-bit bus). This repository does not use it; see
  [mcpu-change-filter](https://github.com/Founding-of-the-Lost/mcpu-change-filter).
- Two USB-C ports: one JTAG (FTDI), one UART (CH340).
- If JTAG programming fails with random USB I/O errors, try another cable. A bad cable caused this here.
- Disable the card in Device Manager (`pnputil /disable-device`) before reloading the FPGA, so Windows does not
  see the device vanish while the driver is using it.

## Gen1 x4 (variant, links in hardware)
The x4 build needed only mechanical changes on top of the x1 fixes: four lanes in the generator and the Vivado IP
recipe, pins for lanes 1-3, per-lane placement and selector hand-routing, and the user clock kept at 125 MHz
(LiteX's table used 250 MHz for x4, which is the Gen2 value). The same 372 input delays apply.
Offline it meets timing on seed 14 and passes all audits. On 2026-12-22 it linked at Gen1 x4 on the first hardware
try (results/x4-link-20261222.md).
