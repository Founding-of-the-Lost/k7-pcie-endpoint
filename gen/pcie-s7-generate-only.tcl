create_ip -vendor xilinx.com -name pcie_7x -module_name pcie_s7
set obj [get_ips pcie_s7]
set_property -dict [list \
CONFIG.Device_ID {7021} \
CONFIG.PCIe_Blk_Locn {X0Y0} \
CONFIG.Link_Speed {2.5_GT/s} \
CONFIG.Maximum_Link_Width {X1} \
CONFIG.Trgt_Link_Speed {4'h1} \
CONFIG.Ref_Clk_Freq {100_MHz} \
CONFIG.User_Clk_Freq {125} \
CONFIG.Interface_Width {64_bit} \
CONFIG.Max_Payload_Size {512_bytes} \
CONFIG.Buf_Opt_BMA {True} \
CONFIG.Trans_Buf_Pipeline {None} \
CONFIG.Bar0_Enabled {True} \
CONFIG.Bar0_Type {Memory} \
CONFIG.Bar0_64bit {False} \
CONFIG.Bar0_Prefetchable {False} \
CONFIG.Bar0_Scale {Kilobytes} \
CONFIG.Bar0_Size {4} \
CONFIG.Legacy_Interrupt {None} \
CONFIG.IntX_Generation {False} \
CONFIG.MSI_64b {False} \
CONFIG.Multiple_Message_Capable {1_vector} \
] $obj
generate_target all $obj
