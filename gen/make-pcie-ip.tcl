# Generate (not synthesize) the pcie_7x IP "pcie_s7" with your own Vivado.
# usage: vivado -mode batch -source gen/make-pcie-ip.tcl -tclargs <OUTDIR> [LANES]
#   LANES = 1 (default, hardware-tested) or 4 (Gen1 x4 variant, links in hardware; DMA speed not yet measured).
# Result: <OUTDIR>/mcpu_gen1.gen/sources_1/ip/pcie_s7   (point $IPGEN there)
# Use a different OUTDIR for each lane count.
set out [lindex $argv 0]
set lanes [expr {[llength $argv] > 1 ? [lindex $argv 1] : 1}]
set here [file dirname [file normalize [info script]]]
create_project mcpu_gen1 $out -part xc7k325tffg676-2 -force
if {$lanes == 4} {
    source [file join $here x4 pcie-s7-generate-only.tcl]
} elseif {$lanes == 1} {
    source [file join $here pcie-s7-generate-only.tcl]
} else {
    error "LANES must be 1 or 4"
}
close_project
