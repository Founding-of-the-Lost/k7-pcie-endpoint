# Read the x4 status probe (JTAG USER1, 256 bits) three times. Read-only: it does not reconfigure the FPGA.
# Usage: vivado -mode batch -source tools/read-x4-probe.tcl   (set your cable serial first)
# Decoding: results/x4-link-20261222.md. The first read after power-up can return zeros (snapshot handshake).
open_hw_manager
if {[catch {connect_hw_server -url localhost:3121}]} { connect_hw_server }
set t [get_hw_targets -quiet *Digilent/REPLACE_WITH_YOUR_CABLE_SERIAL]
if {[llength $t] != 1} {error "Expected reviewed target"}
current_hw_target [lindex $t 0]
set_property PARAM.FREQUENCY 6000000 [current_hw_target]
open_hw_target -jtag_mode on
foreach n {1 2 3} {
  scan_ir_hw_jtag 6 -tdi 02
  set v [scan_dr_hw_jtag 256 -tdi 0]
  puts "X4PROBE_READ$n=$v"
  after 300
}
close_hw_target
