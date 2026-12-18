module mcpu_oob_core #(parameter TICK_CYCLES=50000,MIN62=61500,MAX62=62700,MIN31=30750,MAX31=31400)(input sys_clk,input source_clk,input[1:0]flags,output[191:0]payload);
reg[23:0]count=0,gray=0;wire[23:0]next_count=count+1'b1;
always @(posedge source_clk)begin count<=next_count;gray<=(next_count>>1)^next_count;end
(* ASYNC_REG="TRUE" *)reg[23:0]g0=0,g1=0;(* ASYNC_REG="TRUE" *)reg[1:0]f0=0,f1=0;
reg valid0=0,valid1=0;reg[1:0]hi=0,lo=0;reg[15:0]divider=0;reg[31:0]millis=0;reg[23:0]prior=0,max_count=0,last_nonzero=0;
reg[15:0]windows62=0,windows31=0,nonzero=0,nonzero_reset_low=0;reg reset_seen=0;
function[23:0]binary(input[23:0]g);integer i;begin for(i=0;i<24;i=i+1)binary[i]=^(g>>i);end endfunction
wire[23:0]sample=binary(g1),delta=sample-prior;
always @(posedge sys_clk)begin
 g0<=gray;g1<=g0;f0<=flags;f1<=f0;valid0<=1;valid1<=valid0;
 if(valid1)begin hi<=hi|f1;lo<=lo|~f1;if(f1[0])reset_seen<=1;end
 if(divider==TICK_CYCLES-1)begin
  divider<=0;prior<=sample;reset_seen<=0;
  millis[7:0]<=millis[7:0]+1'b1;if(millis[7:0]==8'hff)millis[15:8]<=millis[15:8]+1'b1;if(millis[15:0]==16'hffff)millis[23:16]<=millis[23:16]+1'b1;if(millis[23:0]==24'hffffff)millis[31:24]<=millis[31:24]+1'b1;
  if(delta!=0)begin
   last_nonzero<=delta;if(delta>max_count)max_count<=delta;
   if(nonzero!=16'hffff)nonzero<=nonzero+1'b1;
   if(valid1&&!reset_seen&&!f1[0]&&nonzero_reset_low!=16'hffff)nonzero_reset_low<=nonzero_reset_low+1'b1;
  end
  if(delta>=MIN62&&delta<=MAX62&&windows62!=16'hffff)windows62<=windows62+1'b1;
  if(delta>=MIN31&&delta<=MAX31&&windows31!=16'hffff)windows31<=windows31+1'b1;
 end else divider<=divider+1'b1;
end
assign payload={nonzero_reset_low,nonzero,windows31,windows62,last_nonzero,max_count,millis,6'b0,lo,hi,f1,4'hb,32'h4d43504f};endmodule
module mcpu_oob_probe(input sys_clk,input source_clk,input jtag_clk,input[1:0]flags);
wire source_global;BUFG source_buf(.I(source_clk),.O(source_global));wire[191:0]payload;mcpu_oob_core core(.sys_clk(sys_clk),.source_clk(source_global),.flags(flags),.payload(payload));
wire capture,shift,sel,tdi,unused_tck,tdo;
(* keep="true" *)BSCANE2 #(.JTAG_CHAIN(3))tap(.CAPTURE(capture),.SHIFT(shift),.SEL(sel),.TDI(tdi),.TCK(unused_tck),.TDO(tdo));
reg request=0,ack=0;(* ASYNC_REG="TRUE" *)reg req0=0,req1=0,ack0=0,ack1=0;reg[191:0]snapshot=0,serial=0;
always @(posedge sys_clk)begin req0<=request;req1<=req0;if(req1!=ack)begin snapshot<=payload;ack<=req1;end end
always @(posedge jtag_clk)begin ack0<=ack;ack1<=ack0;if(sel&&capture)begin if(ack1==request)begin serial<=snapshot;request<=~request;end else serial<=0;end else if(sel&&shift)serial<={1'b0,serial[191:1]};end
assign tdo=serial[0];endmodule
