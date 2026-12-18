`timescale 1ns/1ps
// mcpu_scan through mcpu_axil_mailbox (with fabric_engine attached) against an independent
// behavioural reference: buffer contents, dirty count, exact dirty-list order, counters, rejections.
module tb_scan;
reg clk=0;always #12.5 clk=~clk;
reg reset=1;
reg [11:0] awaddr=0,araddr=0;reg awvalid=0,wvalid=0,bready=1,arvalid=0,rready=1;reg[31:0] wdata=0;reg[3:0] wstrb=0;
wire awready,wready,bvalid,arready,rvalid;wire[1:0] bresp,rresp;wire[31:0] rdata;
wire cmd_valid,cmd_ready,done,attention;wire[7:0] op,flags,status;wire[127:0] args;wire[1263:0] snap;
wire dv,df,dl;wire[31:0] dadr;wire[9:0] dlen;wire[63:0] ddat;
mcpu_axil_mailbox mb(clk,reset,awaddr,awvalid,awready,wdata,wstrb,wvalid,wready,bresp,bvalid,bready,
  araddr,arvalid,arready,rdata,rresp,rvalid,rready,cmd_valid,cmd_ready,op,flags,args,done,status,snap,attention,
  dv,1'b1,df,dl,dadr,dlen,ddat,1'b0);
always @(posedge clk) if(dv)$fatal(1,"DMA request with bus mastering off");
fabric_engine eng(clk,cmd_valid,cmd_ready,op,flags,args,done,status,snap);
reg [1:0] lastresp;
task wr(input[11:0] a,input[31:0] d);begin
 @(negedge clk);awaddr=a;wdata=d;wstrb=15;awvalid=1;wvalid=1;
 fork begin while(!(awvalid&&awready))@(posedge clk); @(negedge clk) awvalid=0;end
      begin while(!(wvalid&&wready))@(posedge clk); @(negedge clk) wvalid=0;end join
 while(!bvalid)@(posedge clk); lastresp=bresp; @(negedge clk);end endtask
task rd(input[11:0] a,output[31:0] d);begin
 @(negedge clk);araddr=a;arvalid=1;
 while(!arready)@(posedge clk); @(negedge clk) arvalid=0;
 while(!rvalid)@(posedge clk); lastresp=rresp; d=rdata;@(negedge clk);end endtask
task wok(input[11:0] a,input[31:0] d);begin wr(a,d);if(lastresp!==0)$fatal(1,"write %h=%h rejected",a,d);end endtask
task rok(input[11:0] a,output[31:0] d);begin rd(a,d);if(lastresp!==0)$fatal(1,"read %h rejected",a);end endtask
// ---------------- reference ----------------
reg [31:0] rm[0:65535]; reg rdirty[0:4095]; reg [11:0] rlist[0:4095]; integer rcount=0;
reg [31:0] rx=1, rmask=32'hffffffff, rframes=0, rseen=0, rchanged=0;
function [31:0] xs(input [31:0] v); reg [31:0] t; begin t=v^(v<<13); t=t^(t>>17); xs=t^(t<<5); end endfunction
task ref_write(input [15:0] a, input [31:0] nv); begin
 rseen=rseen+1;
 if(nv!==rm[a])begin rm[a]=nv;rchanged=rchanged+1;if(!rdirty[a[15:4]])begin rdirty[a[15:4]]=1;rlist[rcount]=a[15:4];rcount=rcount+1;end end
end endtask
task ref_frame(input integer k); integer n; reg [31:0] x1,x2; begin
 for(n=0;n<k;n=n+1)begin x1=xs(rx);x2=xs(x1);rx=x2;ref_write(x1[15:0],rm[x1[15:0]]^(x2&rmask));end
 if(k>0)rframes=rframes+1;
end endtask
integer i,k,errs=0;reg[31:0] v,w;
task waitidle; integer p; begin p=0;rok(12'h404,v);while(v[0])begin p=p+1;if(p>10000000)$fatal(1,"busy forever");rok(12'h404,v);end end endtask
task cmd(input [31:0] c); begin wok(12'h420,c); waitidle; end endtask
task check_state(input integer full); integer n; begin
 rok(12'h410,v); if(v!==rcount)$fatal(1,"count hw %0d ref %0d",v,rcount);
 for(n=0;n<rcount;n=n+1)begin
  if(n%128==0)wok(12'h40c,n);
  rok(12'h600+4*(n%128),v); if(v!==rlist[n])$fatal(1,"list[%0d] hw %h ref %h",n,v,rlist[n]);
 end
 rok(12'h418,v); if(v!==rx)$fatal(1,"x");
 rok(12'h424,v); if(v!==rframes)$fatal(1,"frames %0d %0d",v,rframes);
 rok(12'h428,v); if(v!==rseen)$fatal(1,"seen %0d %0d",v,rseen);
 rok(12'h42c,v); if(v!==rchanged)$fatal(1,"changed %0d %0d",v,rchanged);
 // dirty lines: read every dirty line; full: read everything
 for(n=0;n<65536;n=n+1) if(full || rdirty[n[15:4]]) begin
  if(n%512==0 || !full) wok(12'h408,n & 16'hfe00);
  rok(12'h800+4*(n%512),v); if(v!==rm[n])$fatal(1,"mem[%0d] hw %h ref %h",n,v,rm[n]);
 end
end endtask
task clear; integer n; begin cmd(2); for(n=0;n<4096;n=n+1)rdirty[n]=0; rcount=0; check_state(0); end endtask
initial begin
 for(i=0;i<65536;i=i+1)rm[i]=0; for(i=0;i<4096;i=i+1)rdirty[i]=0;
 repeat(8)@(posedge clk);reset=0;
 rok(0,v);if(v!==32'h3150434d)$fatal(1,"mailbox magic");
 rok(12'h400,v);if(v!==32'h314e4353)$fatal(1,"scan id %h",v);
 rok(12'h404,v);if(v!==32'h10040006)$fatal(1,"scan params %h",v);
 // rejections
 wr(12'h420,0); if(lastresp!==2)$fatal(1,"cmd 0 accepted");
 wr(12'h420,4); if(lastresp!==2)$fatal(1,"cmd 4 accepted");
 wr(12'h418,0); if(lastresp!==2)$fatal(1,"zero seed accepted");
 rd(12'h434,v); if(lastresp!==2)$fatal(1,"read 434 accepted");
 wr(12'h410,5); if(lastresp!==2)$fatal(1,"count write accepted");
 cmd(3); check_state(1); $display("zero + full readback OK");
 // 1) dense random frame
 wok(12'h414,3000); wok(12'h418,32'h2545f491); rx=32'h2545f491; cmd(1); ref_frame(3000); check_state(0); $display("frame 3000 OK count=%0d",rcount);
 // busy rejection: start a long frame, poke while busy
 wok(12'h414,200000); wr(12'h420,1); if(lastresp!==0)$fatal(1,"frame start");
 wr(12'h408,0); if(lastresp!==2)$fatal(1,"write while busy accepted");
 rd(12'h800,v); if(lastresp!==2)$fatal(1,"data read while busy accepted");
 rd(12'h600,v); if(lastresp!==2)$fatal(1,"list read while busy accepted");
 rok(12'h410,v); // status reads still work
 waitidle; ref_frame(200000); check_state(1); $display("frame 200000 + busy rejections + full readback OK count=%0d",rcount);
 clear; $display("clear OK");
 // 2) mask 0: writes happen, nothing changes, nothing dirty
 wok(12'h41c,0); rmask=0; wok(12'h414,5000); cmd(1); ref_frame(5000); check_state(0);
 if(rcount!=0)$fatal(1,"mask0 dirty"); $display("mask 0 (writes, no change): 0 dirty OK");
 // 3) sparse: few changes
 wok(12'h41c,32'h0000_0100); rmask=32'h100; for(k=0;k<20;k=k+1)begin wok(12'h414,1+k); cmd(1); ref_frame(1+k); check_state(0); clear; end
 $display("sparse frames OK");
 // 4) host writes through the data window, incl. same-value writes
 wok(12'h41c,32'hffffffff); rmask=32'hffffffff;
 for(k=0;k<300;k=k+1)begin w=xs(k*7919+1); i=w[15:0]; wok(12'h408,i&16'hfe00); wok(12'h800+4*(i%512), k%3==0 ? rm[i] : w); ref_write(i, k%3==0 ? rm[i] : w); end
 check_state(0); $display("host writes OK count=%0d",rcount);
 clear;
 // 5) saturate: every line dirty
 wok(12'h414,400000); cmd(1); ref_frame(400000); check_state(1); if(rcount!=4096)$display("note: count %0d",rcount); $display("saturating frame OK count=%0d",rcount);
 clear; cmd(3); for(i=0;i<65536;i=i+1)rm[i]=0; check_state(1); $display("zero again OK");
 // C11 engine still answers through the mailbox
 rok(8,v); if(v[2]!==1)$fatal(1,"engine not ready");
 $display("ALL_SCAN_TB_PASS");$finish;
end
endmodule
