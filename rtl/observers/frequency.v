module mcpu_frequency_core #(parameter TICK_CYCLES=50000,parameter REF100_MIN=99000,REF100_MAX=100100,REF125_MIN=123500,REF125_MAX=125100)(input sys_clk,input txout_clk,input user_clk,input[15:0]flags,input[5:0]ltssm,output[511:0]payload);
wire[255:0] base;mcpu_history_core #(.TICK_CYCLES(TICK_CYCLES)) history(.sys_clk(sys_clk),.txout_clk(txout_clk),.flags(flags),.ltssm(ltssm),.payload(base));
reg[23:0] user_count=0,user_gray=0;wire[23:0]user_next=user_count+1'b1;
always @(posedge user_clk)begin user_count<=user_next;user_gray<=(user_next>>1)^user_next;end
(* ASYNC_REG="TRUE" *)reg[23:0] user_sync0=0,user_sync1=0;
function[23:0]binary(input[23:0]g);integer i;begin for(i=0;i<24;i=i+1)binary[i]=^(g>>i);end endfunction
wire[23:0]ref_binary=binary(base[143:120]),out_binary=binary(user_sync1);
reg[31:0]prior_ms=0;reg[23:0]ref_prior=0,out_prior=0;
wire[23:0]ref_delta=ref_binary-ref_prior,out_delta=out_binary-out_prior;
reg[23:0]ref_max=0,ref_last=0,out_max=0,out_last=0;
reg[15:0]ref_100_windows=0,ref_125_windows=0,out_125_windows=0,ref_nonzero_windows=0;
reg[31:0]mmcm_high_cycles=0,first_loss_ms=0;
reg[15:0]lock_rises=0,lock_falls=0;reg prior_lock=0;
wire lock_now=base[41];
always @(posedge sys_clk)begin
 user_sync0<=user_gray;user_sync1<=user_sync0;
 if(lock_now)begin
  if(mmcm_high_cycles!=32'hffffffff)begin
   mmcm_high_cycles[7:0]<=mmcm_high_cycles[7:0]+1'b1;
   if(mmcm_high_cycles[7:0]==8'hff)mmcm_high_cycles[15:8]<=mmcm_high_cycles[15:8]+1'b1;
   if(mmcm_high_cycles[15:0]==16'hffff)mmcm_high_cycles[23:16]<=mmcm_high_cycles[23:16]+1'b1;
   if(mmcm_high_cycles[23:0]==24'hffffff)mmcm_high_cycles[31:24]<=mmcm_high_cycles[31:24]+1'b1;
  end
 end
 prior_lock<=lock_now;
 if(lock_now&&!prior_lock&&lock_rises!=16'hffff)lock_rises<=lock_rises+1'b1;
 if(!lock_now&&prior_lock)begin
  if(lock_falls==0)first_loss_ms<=base[119:88];
  if(lock_falls!=16'hffff)lock_falls<=lock_falls+1'b1;
 end
 if(base[119:88]!=prior_ms)begin
  prior_ms<=base[119:88];ref_prior<=ref_binary;out_prior<=out_binary;
  if(ref_delta!=0)begin
   ref_last<=ref_delta;if(ref_delta>ref_max)ref_max<=ref_delta;
   if(ref_nonzero_windows!=16'hffff)ref_nonzero_windows<=ref_nonzero_windows+1'b1;
  end
  if(ref_delta>=REF100_MIN&&ref_delta<=REF100_MAX&&ref_100_windows!=16'hffff)ref_100_windows<=ref_100_windows+1'b1;
  if(ref_delta>=REF125_MIN&&ref_delta<=REF125_MAX&&ref_125_windows!=16'hffff)ref_125_windows<=ref_125_windows+1'b1;
  if(out_delta!=0)begin out_last<=out_delta;if(out_delta>out_max)out_max<=out_delta;end
  if(out_delta>=REF125_MIN&&out_delta<=REF125_MAX&&out_125_windows!=16'hffff)out_125_windows<=out_125_windows+1'b1;
 end
end
assign payload={ref_nonzero_windows,first_loss_ms,lock_falls,lock_rises,mmcm_high_cycles,out_125_windows,out_last,out_max,ref_125_windows,ref_100_windows,ref_last,ref_max,base[255:40],8'h0a,32'h4d435046};
endmodule
module mcpu_frequency_probe(input sys_clk,input txout_clk,input user_clk,input[15:0]flags,input[5:0]ltssm);
wire[511:0]payload;mcpu_frequency_core core(.sys_clk(sys_clk),.txout_clk(txout_clk),.user_clk(user_clk),.flags(flags),.ltssm(ltssm),.payload(payload));
wire capture,shift,tck,sel,tdi,tck_clk,tdo;
(* keep="true" *)BSCANE2 #(.JTAG_CHAIN(2))tap(.CAPTURE(capture),.SHIFT(shift),.TCK(tck),.SEL(sel),.TDI(tdi),.TDO(tdo));BUFG tck_buf(.I(tck),.O(tck_clk));
reg request=0,ack=0;(* ASYNC_REG="TRUE" *)reg req0=0,req1=0,ack0=0,ack1=0;reg[511:0]snapshot=0,serial=0;
always @(posedge sys_clk)begin req0<=request;req1<=req0;if(req1!=ack)begin snapshot<=payload;ack<=req1;end end
always @(posedge tck_clk)begin ack0<=ack;ack1<=ack0;if(sel&&capture)begin if(ack1==request)begin serial<=snapshot;request<=~request;end else serial<=0;end else if(sel&&shift)serial<={1'b0,serial[511:1]};end
assign tdo=serial[0];endmodule
