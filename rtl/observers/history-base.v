module mcpu_history_core #(parameter TICK_CYCLES=50000)(input sys_clk,input txout_clk,input [15:0] flags,input [5:0] ltssm,output [255:0] payload);
reg [23:0] tx_count=0,tx_gray=0;
wire [23:0] tx_next=tx_count+1'b1;
always @(posedge txout_clk) begin tx_count<=tx_next;tx_gray<=(tx_next>>1)^tx_next;end
(* ASYNC_REG="TRUE" *) reg [23:0] gray0=0,gray1=0;
(* ASYNC_REG="TRUE" *) reg [15:0] flags0=0,flags1=0;
(* ASYNC_REG="TRUE" *) reg [5:0] state0=0,state1=0;
reg [15:0] ever_high=0,ever_low=0;
reg [15:0] divider=0;
reg [31:0] millis=0,last_progress=0,first_mmcm=0,first_cpll=0;
reg [23:0] prior_gray=0;
reg progress_seen=0,mmcm_seen=0,cpll_seen=0,valid0=0,valid1=0;
reg [5:0] state_last=0,state_previous=0;
always @(posedge sys_clk)begin
 gray0<=tx_gray;gray1<=gray0;flags0<=flags;flags1<=flags0;state0<=ltssm;state1<=state0;
 valid0<=1;valid1<=valid0;
 if(divider==TICK_CYCLES-1)begin
  divider<=0;
  millis[7:0]<=millis[7:0]+1'b1;
  if(millis[7:0]==8'hff)millis[15:8]<=millis[15:8]+1'b1;
  if(millis[15:0]==16'hffff)millis[23:16]<=millis[23:16]+1'b1;
  if(millis[23:0]==24'hffffff)millis[31:24]<=millis[31:24]+1'b1;
 end else divider<=divider+1'b1;
 if(valid1)begin
  ever_high<=ever_high|flags1;ever_low<=ever_low|~flags1;
  if(gray1!=prior_gray)begin prior_gray<=gray1;last_progress<=millis;progress_seen<=1;end
  if(flags1[1]&&!mmcm_seen)begin mmcm_seen<=1;first_mmcm<=millis;end
  if(flags1[2]&&!cpll_seen)begin cpll_seen<=1;first_cpll<=millis;end
  if(state1!=state_last)begin state_previous<=state_last;state_last<=state1;end
 end
end
assign payload={1'b0,cpll_seen,mmcm_seen,progress_seen,state_previous,state1,first_cpll,first_mmcm,last_progress,gray1,millis,ever_low,ever_high,flags1,8'h08,32'h4d435048};
endmodule

module mcpu_history_probe(input sys_clk,input txout_clk,input [15:0] flags,input [5:0] ltssm);
wire [255:0] payload;mcpu_history_core core(.sys_clk(sys_clk),.txout_clk(txout_clk),.flags(flags),.ltssm(ltssm),.payload(payload));
wire capture,shift,tck,sel,tdi,tck_clk,tdo;
(* keep="true" *) BSCANE2 #(.JTAG_CHAIN(2)) tap(.CAPTURE(capture),.SHIFT(shift),.TCK(tck),.SEL(sel),.TDI(tdi),.TDO(tdo));
BUFG tck_buf(.I(tck),.O(tck_clk));
reg request=0,ack=0;
(* ASYNC_REG="TRUE" *) reg req0=0,req1=0,ack0=0,ack1=0;
reg [255:0] snapshot=0,serial=0;
always @(posedge sys_clk)begin req0<=request;req1<=req0;if(req1!=ack)begin snapshot<=payload;ack<=req1;end end
always @(posedge tck_clk)begin
 ack0<=ack;ack1<=ack0;
 if(sel&&capture)begin if(ack1==request)begin serial<=snapshot;request<=~request;end else serial<=0;end
 else if(sel&&shift)serial<={1'b0,serial[255:1]};
end
assign tdo=serial[0];
endmodule
