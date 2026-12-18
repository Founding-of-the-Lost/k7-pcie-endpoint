// Observation only: no output feeds the endpoint clock/reset/data path.
module mcpu_rx_diagnostic_core #(
 parameter TICK_CYCLES=50000, REF50_MIN=49500, REF50_MAX=50100
)(input sys_clk,input pipe_clk,input ref_clk,input[7:0]pipe_flags,
 input[1:0]cpll_lost,input[7:0]config_flags,output[511:0]payload);
// pipe_flags: [0]TXDETECTRX [1]TXELECIDLE [2]PHYSTATUS [3]RXVALID
// [4]RXELECIDLE [7:5]RXSTATUS. All are sampled in their native PIPE domain.
reg[31:0]pipe_cycles=0,pipe_gray=0;
reg carry8=0,carry16=0,carry24=0;
wire[31:0]pipe_next={(pipe_cycles[31:24]+{7'b0,carry24}),(pipe_cycles[23:16]+{7'b0,carry16}),(pipe_cycles[15:8]+{7'b0,carry8}),(pipe_cycles[7:0]+8'd1)};
reg[7:0]pipe_hi=0,pipe_lo=0,status_seen=0;
reg prior_detect=0;
wire[5:0]event_enable={pipe_flags[2]&&(pipe_flags[7:5]!=3),
 pipe_flags[2]&&(pipe_flags[7:5]==3),!pipe_flags[4],pipe_flags[3],
 pipe_flags[2],pipe_flags[0]&&!prior_detect};
reg[15:0]event_count[0:5];reg[15:0]event_gray[0:5];
integer e;
initial begin for(e=0;e<6;e=e+1)begin event_count[e]=0;event_gray[e]=0;end end
always @(posedge pipe_clk)begin
 carry8<=pipe_cycles[7:0]==8'hfe;carry16<=pipe_cycles[15:0]==16'hfffe;carry24<=pipe_cycles[23:0]==24'hfffffe;
 pipe_cycles<=pipe_next;pipe_gray<=(pipe_next>>1)^pipe_next;
 prior_detect<=pipe_flags[0];pipe_hi<=pipe_hi|pipe_flags;pipe_lo<=pipe_lo|~pipe_flags;
 if(pipe_flags[2])status_seen<=status_seen|(8'b1<<pipe_flags[7:5]);
 for(e=0;e<6;e=e+1)if(event_enable[e]&&event_count[e]!=16'hffff)begin
  event_count[e]<=event_count[e]+1'b1;
  event_gray[e]<=((event_count[e]+16'd1)>>1)^(event_count[e]+16'd1);
 end
end
// Critical event counts are retained and Gray-transferred independently: a
// one-PIPE-cycle pulse is not synchronized as a pulse, and survives PIPE stop.
(* ASYNC_REG="TRUE" *)reg[15:0]event_sync0[0:5],event_sync1[0:5];
(* ASYNC_REG="TRUE" *)reg[31:0]pipe_sync0=0,pipe_sync1=0;
(* ASYNC_REG="TRUE" *)reg[7:0]flags0=0,flags1=0,hi0=0,hi1=0,lo0=0,lo1=0,status0=0,status1=0;
(* ASYNC_REG="TRUE" *)reg[1:0]lost0=0,lost1=0;
reg valid0=0,valid1=0;reg[1:0]lost_hi=0,lost_lo=0;
integer s;
initial begin for(s=0;s<6;s=s+1)begin event_sync0[s]=0;event_sync1[s]=0;end end
function[15:0]bin16(input[15:0]g);integer i;begin for(i=0;i<16;i=i+1)bin16[i]=^(g>>i);end endfunction
function[23:0]bin24(input[23:0]g);integer i;begin for(i=0;i<24;i=i+1)bin24[i]=^(g>>i);end endfunction
function[31:0]bin32(input[31:0]g);integer i;begin for(i=0;i<32;i=i+1)bin32[i]=^(g>>i);end endfunction
wire[15:0]detect_rises=bin16(event_sync1[0]),phy_cycles=bin16(event_sync1[1]),
 valid_cycles=bin16(event_sync1[2]),active_cycles=bin16(event_sync1[3]),
 status3_cycles=bin16(event_sync1[4]),other_status_cycles=bin16(event_sync1[5]);
reg[23:0]ref_count=0,ref_gray=0;wire[23:0]ref_next=ref_count+1'b1;
always @(posedge ref_clk)begin ref_count<=ref_next;ref_gray<=(ref_next>>1)^ref_next;end
(* ASYNC_REG="TRUE" *)reg[23:0]ref0=0,ref1=0;
wire[23:0]ref_sample=bin24(ref1);
reg[23:0]ref_prior=0,ref_delta=0,ref_last=0,ref_max=0;
wire[23:0]delta=ref_sample-ref_prior;
reg[15:0]ref_nonzero=0,ref_50windows=0;
reg[31:0]divider=0,millis=0,ref_last_progress=0;
reg[31:0]first_phy_ms=0,first_detect_ms=0,first_valid_ms=0,first_active_ms=0;
reg seen_phy=0,seen_detect=0,seen_valid=0,seen_active=0;
always @(posedge sys_clk)begin
 pipe_sync0<=pipe_gray;pipe_sync1<=pipe_sync0;
 flags0<=pipe_flags;flags1<=flags0;hi0<=pipe_hi;hi1<=hi0;
 lo0<=pipe_lo;lo1<=lo0;status0<=status_seen;status1<=status0;
 lost0<=cpll_lost;lost1<=lost0;valid0<=1;valid1<=valid0;
 ref0<=ref_gray;ref1<=ref0;
 for(s=0;s<6;s=s+1)begin event_sync0[s]<=event_gray[s];event_sync1[s]<=event_sync0[s];end
 if(valid1)begin lost_hi<=lost_hi|lost1;lost_lo<=lost_lo|~lost1;end
 if(!seen_phy&&phy_cycles!=0)begin seen_phy<=1;first_phy_ms<=millis;end
 if(!seen_detect&&detect_rises!=0)begin seen_detect<=1;first_detect_ms<=millis;end
 if(!seen_valid&&valid_cycles!=0)begin seen_valid<=1;first_valid_ms<=millis;end
 if(!seen_active&&active_cycles!=0)begin seen_active<=1;first_active_ms<=millis;end
 if(divider==TICK_CYCLES-1)begin
  divider<=0;millis<=millis+1'b1;ref_prior<=ref_sample;ref_delta<=delta;
  if(delta!=0)begin
   ref_last<=delta;if(delta>ref_max)ref_max<=delta;ref_last_progress<=millis+1'b1;
   if(ref_nonzero!=16'hffff)ref_nonzero<=ref_nonzero+1'b1;
  end
  if(delta>=REF50_MIN&&delta<=REF50_MAX&&ref_50windows!=16'hffff)ref_50windows<=ref_50windows+1'b1;
 end else divider<=divider+1'b1;
end
assign payload={ref_delta,first_active_ms,first_valid_ms,first_detect_ms,first_phy_ms,
 other_status_cycles,status3_cycles,status1,active_cycles,valid_cycles,phy_cycles,
 detect_rises,bin32(pipe_sync1),lo1,hi1,flags1,ref_last_progress,ref_50windows,
 ref_nonzero,ref_max,ref_last,2'b0,lost_lo,lost_hi,lost1,millis,config_flags,
 8'd13,32'h4d435052};
endmodule

// Same request/acknowledge snapshot protocol as qualified v11. Capture returns
// the previous completed snapshot and requests the next. Discard initial zero
// frame; wait for sys clock and round-trip synchronization before recapturing.
module mcpu_rx_jtag_snapshot(input sys_clk,input jtag_clk,input[511:0]payload,
 input sel,input capture,input shift,output tdo);
reg request=0,ack=0;
(* ASYNC_REG="TRUE" *)reg req0=0,req1=0,ack0=0,ack1=0;
reg[511:0]snapshot=0,serial=0;
always @(posedge sys_clk)begin
 req0<=request;req1<=req0;
 if(req1!=ack)begin snapshot<=payload;ack<=req1;end
end
always @(posedge jtag_clk)begin
 ack0<=ack;ack1<=ack0;
 if(sel&&capture)begin
  if(ack1==request)begin serial<=snapshot;request<=~request;end else serial<=0;
 end else if(sel&&shift)serial<={1'b0,serial[511:1]};
end
assign tdo=serial[0];
endmodule

module mcpu_rx_diagnostic_probe(input sys_clk,input pipe_clk,input ref_clk,
 input jtag_clk,input[7:0]pipe_flags,input[1:0]cpll_lost,input[7:0]config_flags);
wire ref_global;BUFG ref_buf(.I(ref_clk),.O(ref_global));
wire[511:0]payload;
mcpu_rx_diagnostic_core core(.sys_clk(sys_clk),.pipe_clk(pipe_clk),.ref_clk(ref_global),
 .pipe_flags(pipe_flags),.cpll_lost(cpll_lost),.config_flags(config_flags),.payload(payload));
wire capture,shift,sel,tdi,unused_tck,tdo;
(* keep="true" *)BSCANE2 #(.JTAG_CHAIN(4))tap(.CAPTURE(capture),.SHIFT(shift),
 .SEL(sel),.TDI(tdi),.TCK(unused_tck),.TDO(tdo));
mcpu_rx_jtag_snapshot reader(.sys_clk(sys_clk),.jtag_clk(jtag_clk),.payload(payload),
 .sel(sel),.capture(capture),.shift(shift),.tdo(tdo));
endmodule
