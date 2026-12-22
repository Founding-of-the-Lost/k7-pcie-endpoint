#!/bin/bash
# Full build: synth -> prepare -> place/route (seeds) -> assemble (selector fix, IBUF normalize, PCIe input
# delays) -> audits -> fast-boot bitstream.   usage: scripts/build.sh [env.sh]
# LANES=1 (default): Gen1 x1, the hardware-tested build.
# LANES=4: Gen1 x4 variant. Links at Gen1 x4 in hardware (2026-12-22); DMA speed not yet measured.
# Optional: SKIP_SYNTH=1 reuses $OUT/endpoint-hybrid-mapped.json; USE_SEED=N assembles an already routed seed.
set -e
source "${1:-$(dirname "$0")/env.sh}"
LANES=${LANES:-1}; export LANES
case $LANES in
  1) XDC=board.xdc; BIT=mcpu-k7-pcie.bit ;;
  4) XDC=board-x4.xdc; BIT=mcpu-k7-pcie-x4.bit ;;
  *) echo "LANES must be 1 or 4"; exit 1 ;;
esac
echo "== Gen1 x$LANES"
T=$REPO/tools; D=$REPO/data; DB=$PRJXRAY_DB/kintex7; PART=$DB/xc7k325tffg676-1/part.yaml; M=$OUT/impl
mkdir -p $OUT
for f in observers-transplant.json rx-probe-segmented-mapped.json x4-probe-mapped.json; do
  [ -f $D/$f ] || { [ -f $D/$f.gz ] && gzip -dc $D/$f.gz > $D/$f; } || { echo "missing data/$f (see README: observer netlists)"; exit 1; }
done

echo "== 0 stubs"
[ -f $STUBS/PCIE_2_1.v ] || python3 -I $T/make_vendor_stubs.py $VIVADO $STUBS

echo "== 1 synth"
if [ -n "$SKIP_SYNTH" ] && [ -f $OUT/endpoint-hybrid-mapped.json ]; then echo "(reusing synth)"; else python3 -I $REPO/scripts/synth.py; fi

echo "== 2 prepare"
rm -rf $M; mkdir -p $M
MCPU_SYNTH_JSON=$OUT/endpoint-hybrid-mapped.json python3 -I $T/prepare_mcpu37.py $M > $M/prepare.log 2>&1 || { tail -5 $M/prepare.log; echo PREPARE_FAIL; exit 3; }; grep -E "\"pass\"" $M/prepare.log
cp $REPO/constraints/$XDC $M/board.xdc; cp $REPO/constraints/clocks.py $M/

echo "== 3 place/route"
run() {
  s=$1; O=$OUT/seed$s; rm -rf $O; mkdir -p $O/routes $O/logs; cd $O
  ln -sf $M/input.json input.json; cp $M/board.xdc $M/clocks.py .
  C="--chipdb $CHIPDB --seed $s"
  $OPENXC7/nextpnr-xilinx $C --json input.json --xdc board.xdc --pre-place clocks.py --freq 125 --no-route --write routes/placed.json > logs/place.log 2>&1 || { echo "seed $s place FAIL" | tee RESULT; return; }
  $OPENXC7/nextpnr-xilinx $C --json routes/placed.json --no-pack --no-place --pre-route clocks.py --write routes/routed.json --report routes/timing.json --fasm routes/endpoint.fasm > logs/route.log 2>&1 || { echo "seed $s route FAIL" | tee RESULT; return; }
  python3 -I $T/check_timing.py routes/timing.json $s | tee RESULT
}
set +e; P="$USE_SEED"; [ -n "$P" ] && echo "(USE_SEED=$P: skipping place/route, assembling that seed even if timing failed)" && set -- || set -- $SEEDS
while [ $# -gt 0 ] && [ -z "$P" ]; do
  batch=""; for i in $(seq 1 $JOBS); do [ $# -gt 0 ] && { batch="$batch $1"; shift; }; done
  for s in $batch; do run $s & done; wait
  for s in $batch; do grep -q " PASS " $OUT/seed$s/RESULT 2>/dev/null && { P=$s; break; }; done
done
set -e
[ -n "$P" ] || { echo "NO_SEED_PASSED"; exit 2; }
echo "using seed $P"; echo $P > $M/SEED
mkdir -p $M/routes; cp $OUT/seed$P/routes/{placed,routed,timing}.json $OUT/seed$P/routes/endpoint.fasm $M/routes/

echo "== 4 assemble"
cd $M; mkdir -p asm; F=routes/endpoint.fasm
# 4a) legacy nextpnr-xilinx drops the GTX CPLLREFCLKSEL constant ties; route them by hand per lane
#     (data/selector-fix.fasm). Lane i sits on GTX_X0Y(3-i): "<INT_R row> <GTX_CHANNEL tile suffix>".
cp $F asm/a.fasm
set -- "191 3_X219Y202" "180 2_X219Y191" "163 1_X219Y173" "152 0_X219Y162"
for pr in "${@:1:$LANES}"; do
  set -- $pr
  if grep -q "^GTX_CHANNEL_$2\.GTXE2_CHANNEL_CPLLREFCLKSEL0\." $F; then echo "selector $2 routed by nextpnr"; continue; fi
  for w in IMUX15 IMUX14 IMUX11; do ! grep -qE "^INT_R_X89Y$1\.$w\." $F || { echo "SELECTOR MUX CONFLICT $1 $w"; exit 1; }; done
  grep -E "X89Y$1\.|GTX_CHANNEL_$2\." $D/selector-fix.fasm >> asm/a.fasm; echo "selector fix appended for $2"
done
# 4b) IBUFDS_GTE2 IN_USE normalization
python3 -I $T/normalize-ibuf-fabric-flag.py --db-root $DB --prepack input.json --routed routes/routed.json \
  --legacy-fasm asm/a.fasm --output asm/b.fasm --report asm/IBUF-NORMALIZE.json --part xc7k325tffg676-1 || { echo "normalize refused - continuing without"; cp asm/a.fasm asm/b.fasm; }
# 4c) decode to see which PCIE_2_1 inputs are driven, then enable their PCIE_INT_INTERFACE input delays (hold fix)
bits() { $OPENXC7/fasm2frames --db-root $DB --part xc7k325tffg676-1 $1.fasm $1.frames
         $OPENXC7/xc7frames2bit --part_file $PART --part_name xc7k325tffg676-2 --frm_file $1.frames --output_file $1.bit
         $OPENXC7/bitread --part_file $PART -o $1.bits -z -y $1.bit >/dev/null
         $OPENXC7/tabbypy3 $T/b2f.py $DB xc7k325tffg676-1 $1.bits | sort > $1.dec.fasm; }
bits asm/b
python3 -I $T/adddelays.py asm/b.dec.fasm asm/delays.fasm $D/pcie-int-delays.fasm
cat asm/b.fasm asm/delays.fasm > asm/final.fasm
bits asm/final
echo "PCIe input delays added: $(wc -l < asm/delays.fasm)"

echo "== 5 audits"
python3 -I $T/intent.py routes/routed.json asm/final.dec.fasm | tail -3
python3 -I $T/constcheck2.py routes/routed.json asm/final.dec.fasm | tail -3
python3 -I $T/delaygap.py asm/final.dec.fasm routes/routed.json $D/pcie-int-delays.fasm | tail -3

echo "== 6 fast boot"
python3 -I $T/fastboot.py asm/final.bit $OUT/$BIT
sha256sum $OUT/$BIT
echo BUILD_DONE
