# Copy to env.sh and edit. All paths are inside the Linux/WSL build environment. env.sh is not committed.
export REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)   # this repository
export LANES=${LANES:-1}                                          # 1 = Gen1 x1 (hardware-tested); 4 = Gen1 x4 (untested in hardware)
export OUT=/tmp/mcpu-k7-build-x$LANES                             # build directory (needs ~2 GB)
export OSS=$HOME/.apio/packages/oss-cad-suite                     # Yosys 0.63+ with the slang plugin
export OPENXC7=$HOME/.apio/packages/openxc7/bin                   # nextpnr-xilinx, fasm2frames, xc7frames2bit, bitread, tabbypy3
export CHIPDB=/opt/chipdb/xc7k325tffg676.bin                      # nextpnr-xilinx chip database for xc7k325tffg676
export PRJXRAY_DB=/opt/prjxray-db                                 # openXC7/prjxray-db checkout (contains kintex7/)
export VIVADO=/opt/Xilinx/Vivado/2025.2                           # only for: IP generation, xpm_cdc.sv, stub generation
export IPGEN=$OUT/ipgen/mcpu_gen1.gen/sources_1/ip/pcie_s7        # where Vivado generated pcie_s7 (see README); x1 and x4 IP differ
export STUBS=$OUT/stubs                                           # output of tools/make_vendor_stubs.py
export MCPU_DEPS=/opt/litex-deps                                  # migen, litex, litepcie checkouts (only to regenerate gen/)
# nextpnr seeds to try; the first passing one is used. Seed 2 passed for x1; seed 14 passed for x4 (18 tried).
if [ "$LANES" = 4 ]; then export SEEDS=${SEEDS:-"14"}; else export SEEDS=${SEEDS:-"2"}; fi
export JOBS=${JOBS:-2}                                            # parallel seeds (~7 GB RAM each)
