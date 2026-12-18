// Observation only. Lane byte: detect, TX idle, PHY status, RX valid,
// RX idle, RXSTATUS[2:0]. Sticky activity is recorded at native PIPE speed.
module mcpu_x4_core #(parameter TICK_CYCLES=50000)(
 input sys_clk,input pipe_clk,input[31:0]lane_flags,input[7:0]powerdown,
 input[23:0]common_status,output[255:0]payload);
 reg[31:0]lane_hi=0,lane_lo=0,context_pipe=0;
 reg[3:0]responded=0,found=0;integer i;
 always @(posedge pipe_clk)begin
  lane_hi<=lane_hi|lane_flags;lane_lo<=lane_lo|~lane_flags;
  for(i=0;i<4;i=i+1)if(lane_flags[i*8+2]&&lane_flags[i*8]&&powerdown[i*2+:2]==2'b10)begin
   responded[i]<=1;
   if(lane_flags[i*8+5+:3]==3'b011)found[i]<=1;
   if(!responded[i])context_pipe[i*8+:8]<={1'b1,powerdown[i*2+:2],lane_flags[i*8],lane_flags[i*8+2],lane_flags[i*8+5+:3]};
  end
 end
 (* ASYNC_REG="TRUE" *)reg[31:0]hi0=0,hi1=0,lo0=0,lo1=0,flags0=0,flags1=0,ctx0=0,ctx1=0;
 (* ASYNC_REG="TRUE" *)reg[7:0]pd0=0,pd1=0,qualified0=0,qualified1=0;
 (* ASYNC_REG="TRUE" *)reg[23:0]common0=0,common1=0;
 reg[31:0]divider=0,millis=0;
 always @(posedge sys_clk)begin
  hi0<=lane_hi;hi1<=hi0;lo0<=lane_lo;lo1<=lo0;flags0<=lane_flags;flags1<=flags0;
  ctx0<=context_pipe;ctx1<=ctx0;pd0<=powerdown;pd1<=pd0;
  qualified0<={found,responded};qualified1<=qualified0;
  common0<=common_status;common1<=common0;
  if(divider==TICK_CYCLES-1)begin divider<=0;millis<=millis+1'b1;end else divider<=divider+1'b1;
 end
 // Current/status buses and sticky fields are independent CDC observations.
 // The first detector context itself is captured coherently in PIPE domain.
 assign payload={8'b0,ctx1,qualified1,pd1,lo1,hi1,flags1,common1,millis,8'h14,8'd15,32'h4d435034};
endmodule
module mcpu_x4_snapshot(input sys_clk,input jtag_clk,input[255:0]payload,
 input sel,input capture,input shift,output tdo);
 reg request=0,ack=0;
 (* ASYNC_REG="TRUE" *)reg req0=0,req1=0,ack0=0,ack1=0;
 reg[255:0]snapshot=0,serial=0;
 always @(posedge sys_clk)begin req0<=request;req1<=req0;if(req1!=ack)begin snapshot<=payload;ack<=req1;end end
 always @(posedge jtag_clk)begin
  ack0<=ack;ack1<=ack0;
  if(sel&&capture)begin if(ack1==request)begin serial<=snapshot;request<=~request;end else serial<=0;end
  else if(sel&&shift)serial<={1'b0,serial[255:1]};
 end
 assign tdo=serial[0];
endmodule
module mcpu_x4_probe(input sys_clk,input pipe_clk,input jtag_clk,
 input[31:0]lane_flags,input[7:0]powerdown,input[23:0]common_status);
 wire[255:0]payload;wire cap,shift,sel,tdo,unused_tck,unused_tdi;
 mcpu_x4_core core(.sys_clk(sys_clk),.pipe_clk(pipe_clk),.lane_flags(lane_flags),.powerdown(powerdown),.common_status(common_status),.payload(payload));
 (*keep="true"*)BSCANE2 #(.JTAG_CHAIN(1))tap(.CAPTURE(cap),.SHIFT(shift),.SEL(sel),.TDI(unused_tdi),.TCK(unused_tck),.TDO(tdo));
 mcpu_x4_snapshot reader(.sys_clk(sys_clk),.jtag_clk(jtag_clk),.payload(payload),.sel(sel),.capture(cap),.shift(shift),.tdo(tdo));
endmodule
