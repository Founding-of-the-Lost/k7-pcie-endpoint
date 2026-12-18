`timescale 1ns/1ps
// v36 SCN1 DMA through mcpu_axil_mailbox, against an independent reference.
// A model of the LitePCIe write-only master port (random ready stalls) captures every request,
// checks the fence and PCIe burst rules on every beat, and rebuilds host memory from the writes.
module tb_dma;
reg clk=0;always #12.5 clk=~clk;
reg reset=1;
reg [11:0] awaddr=0,araddr=0;reg awvalid=0,wvalid=0,bready=1,arvalid=0,rready=1;reg[31:0] wdata=0;reg[3:0] wstrb=0;
wire awready,wready,bvalid,arready,rvalid;wire[1:0] bresp,rresp;wire[31:0] rdata;
wire cmd_valid,cmd_ready,done,attention;wire[7:0] op,flags,status;wire[127:0] args;wire[1263:0] snap;
wire dv,df,dl;wire[31:0] dadr;wire[9:0] dlen;wire[63:0] ddat; reg dready=0, bme=1;
mcpu_axil_mailbox mb(clk,reset,awaddr,awvalid,awready,wdata,wstrb,wvalid,wready,bresp,bvalid,bready,
  araddr,arvalid,arready,rdata,rresp,rvalid,rready,cmd_valid,cmd_ready,op,flags,args,done,status,snap,attention,
  dv,dready,df,dl,dadr,dlen,ddat,bme);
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
task wbad(input[11:0] a,input[31:0] d);begin wr(a,d);if(lastresp===0)$fatal(1,"write %h=%h accepted, expected reject",a,d);end endtask
task rok(input[11:0] a,output[31:0] d);begin rd(a,d);if(lastresp!==0)$fatal(1,"read %h rejected",a);end endtask
// ---------------- reference buffer ----------------
reg [31:0] rm[0:65535]; reg rdirty[0:4095]; reg [11:0] rlist[0:4095]; integer rcount=0;
reg [31:0] rx=1, rmask=32'hffffffff;
function [31:0] xs(input [31:0] v); reg [31:0] t; begin t=v^(v<<13); t=t^(t>>17); xs=t^(t<<5); end endfunction
task ref_write(input [15:0] a, input [31:0] nv); begin
 if(nv!==rm[a])begin rm[a]=nv;if(!rdirty[a[15:4]])begin rdirty[a[15:4]]=1;rlist[rcount]=a[15:4];rcount=rcount+1;end end
end endtask
task ref_frame(input integer k); integer n; reg [31:0] x1,x2; begin
 for(n=0;n<k;n=n+1)begin x1=xs(rx);x2=xs(x1);rx=x2;ref_write(x1[15:0],rm[x1[15:0]]^(x2&rmask));end
end endtask
integer i,k;reg[31:0] v;
task waitidle; integer p; begin p=0;rok(12'h404,v);while(v[0])begin p=p+1;if(p>10000000)$fatal(1,"busy forever");rok(12'h404,v);end end endtask
task cmd(input [31:0] c); begin wok(12'h420,c); waitidle; end endtask
task frame(input integer kk); begin wok(12'h414,kk); cmd(1); ref_frame(kk); end endtask
task clear; integer n; begin cmd(2); for(n=0;n<4096;n=n+1)rdirty[n]=0; rcount=0; end endtask
// ---------------- host memory + port model ----------------
localparam [31:0] BASE=32'h1234_5000, SIZE=32'h45000;
reg [31:0] hm[0:(32'h45000/4)-1]; reg [31:0] wrote[0:(32'h45000/4)-1];
integer first_after=0, bursts=0, beats_left=0, cur_word=0, cur_len=0, after_disarm=0, total_beats=0;
reg armed_view; reg [31:0] stall_seed=32'h9e3779b9;
always @(negedge clk) begin stall_seed=xs(stall_seed); dready = stall_seed[2:0]!=0; end   // ~1/8 cycles stalled
always @(posedge clk) begin
 if (dv && df && !mb.scan.dma_en) $fatal(1,"FENCE: burst started while DMA disarmed");
 if (dv && df && !bme) $fatal(1,"FENCE: burst started while bus mastering off");
 if (dv && dready) begin
  total_beats=total_beats+1;
  if (df) begin
   if (beats_left!=0) $fatal(1,"first beat inside a burst");
   if (dadr<BASE || dadr+dlen*4>BASE+SIZE) $fatal(1,"FENCE: burst %h len %0d outside [%h,%h)",dadr,dlen,BASE,BASE+SIZE);
   if (dlen==0 || dlen>32) $fatal(1,"burst length %0d",dlen);
   if (dlen>=3 && dlen[0]) $fatal(1,"v37: odd burst length %0d >= 3 (wedges the hardware TX path)",dlen);
   if (dadr[1:0]!=0) $fatal(1,"unaligned burst %h",dadr);
   if ((dadr & 32'hfff) + dlen*4 > 32'h1000) $fatal(1,"burst crosses 4 KiB: %h len %0d",dadr,dlen);
   if (!mb.scan.dma_en) first_after=first_after+1;
   cur_word=(dadr-BASE)/4; cur_len=dlen; beats_left=(dlen+1)/2; bursts=bursts+1;
  end else if (beats_left==0) $fatal(1,"beat outside a burst");
  if (cur_len>0) begin hm[cur_word]=ddat[31:0]; wrote[cur_word]=1; cur_word=cur_word+1; cur_len=cur_len-1; end
  if (cur_len>0) begin hm[cur_word]=ddat[63:32]; wrote[cur_word]=1; cur_word=cur_word+1; cur_len=cur_len-1; end
  beats_left=beats_left-1;
  if ((beats_left==0) != dl) $fatal(1,"last flag wrong (beats_left %0d last %0d)",beats_left,dl);
 end
end
task hm_junk; integer n; begin for(n=0;n<32'h45000/4;n=n+1)begin hm[n]=32'hdead0000|n[15:0]; wrote[n]=0; end end endtask
task wait_seq(input [31:0] s); integer p; begin p=0; while(hm[32'h44000/4]!==s) begin @(posedge clk); p=p+1; if(p>5000000)$fatal(1,"sequence %0d never arrived",s); end end endtask
task check_full(input [31:0] s); integer n; begin
 wait_seq(s);
 for(n=0;n<65536;n=n+1) if(hm[n]!==rm[n]) $fatal(1,"full DMA word %0d: host %h ref %h",n,hm[n],rm[n]);
 for(n=65536;n<32'h44000/4;n=n+1) if(wrote[n]) $fatal(1,"full DMA wrote list region word %0d",n);
end endtask
task check_dirty(input [31:0] s); integer n,l; begin
 wait_seq(s);
 for(n=0;n<rcount;n=n+1) if(hm[32'h40000/4+n]!=={20'd0,rlist[n]}) $fatal(1,"list entry %0d: host %h ref %h",n,hm[32'h40000/4+n],rlist[n]);
 for(n=rcount+rcount%2;n<4096;n=n+1) if(wrote[32'h40000/4+n]) $fatal(1,"list entry %0d written past count %0d",n,rcount);
 for(l=0;l<4096;l=l+1) for(n=0;n<16;n=n+1)
  if(rdirty[l]) begin if(hm[l*16+n]!==rm[l*16+n]) $fatal(1,"dirty line %0d word %0d: host %h ref %h",l,n,hm[l*16+n],rm[l*16+n]); end
  else if(wrote[l*16+n]) $fatal(1,"clean line %0d was written",l);
end endtask
initial begin
 for(i=0;i<65536;i=i+1)rm[i]=0; for(i=0;i<4096;i=i+1)rdirty[i]=0; hm_junk;
 repeat(5)@(posedge clk); reset=0; repeat(5)@(posedge clk);
 rok(12'h404,v); if(v!==32'h10040006)$fatal(1,"scan params %h",v);
 wok(12'h41c,32'hffffffff); wok(12'h418,32'h2545f491); rx=32'h2545f491; cmd(3);
 // --- arming rules ---
 wbad(12'h420,4); wbad(12'h420,5); $display("DMA commands rejected while disarmed OK");
 wbad(12'h448,1); $display("enable rejected without a buffer size OK");
 wok(12'h440,BASE); wok(12'h444,32'h44000); wbad(12'h448,1); $display("enable rejected with size below 0x45000 OK");
 wbad(12'h444,32'h45004); wbad(12'h444,32'h200000); $display("unaligned / oversize size rejected OK");
 wok(12'h444,SIZE); wok(12'h448,1);
 wbad(12'h440,32'h0); wbad(12'h444,32'h100000); $display("base/size locked while armed OK");
 rok(12'h440,v); if(v!==BASE)$fatal(1,"base %h",v); rok(12'h44c,v); if(v!==32'h6)$fatal(1,"status %h",v);
 // --- full image ---
 frame(3000);
 cmd(4); check_full(1); rok(12'h450,v); if(v!==1)$fatal(1,"ops %0d",v);
 $display("DMA FULL: 65536 words match reference, list region untouched, sequence 1 OK (bursts %0d)",bursts);
 // --- dirty: list + lines only (count not a multiple of 32) ---
 clear; frame(1000); hm_junk; cmd(5); check_dirty(2);
 $display("DMA DIRTY: %0d list entries + %0d lines exact, clean lines untouched, sequence 2 OK",rcount,rcount);
 clear; frame(37); hm_junk; cmd(5); check_dirty(3); $display("DMA DIRTY small (%0d lines) OK",rcount);
 clear; frame(200000); hm_junk; cmd(5); check_dirty(4); $display("DMA DIRTY saturated (%0d lines) OK",rcount);
 clear; hm_junk; cmd(5); wait_seq(5);
 for(i=0;i<32'h44000/4;i=i+1) if(wrote[i]) $fatal(1,"nothing dirty, but word %0d written",i);
 $display("DMA DIRTY with nothing dirty: sequence only OK");
 // --- mask 0: writes that change nothing -> nothing to send ---
 wok(12'h41c,0); rmask=0; frame(5000); hm_junk; cmd(5); wait_seq(6);
 for(i=0;i<32'h44000/4;i=i+1) if(wrote[i]) $fatal(1,"no-change frame, but word %0d written",i);
 wok(12'h41c,32'hffffffff); rmask=32'hffffffff; $display("no-change writes -> no data DMA OK");
 // --- bus mastering off: commands rejected, no requests ---
 bme=0; wbad(12'h420,4); wbad(12'h420,5); bme=1; $display("bus mastering off -> DMA rejected OK");
 // --- disarm mid-transfer: accepted while busy, nothing sent afterwards ---
 rok(12'h44c,v); k=v[31:16];
 hm_junk; wok(12'h420,4); repeat(3000)@(posedge clk);
 wok(12'h448,0); after_disarm=bursts; repeat(200)@(posedge clk);
 if(bursts!==after_disarm || first_after!==0) $fatal(1,"%0d bursts started after disarm",bursts-after_disarm);
 if(beats_left!==0) $fatal(1,"burst left unfinished after disarm");
 waitidle; rok(12'h44c,v);
 if(v[0]!==0||v[1]!==0) $fatal(1,"status after disarm %h",v);
 if(v[31:16]<=k) $fatal(1,"dropped bursts not counted");
 if(hm[32'h44000/4]===7) $fatal(1,"sequence written after disarm");
 $display("disarm mid-transfer: accepted while busy, %0d bursts dropped, no burst started after it, open burst completed OK",v[31:16]-k);
 // --- re-arm with a new buffer, then reset disarms ---
 wok(12'h440,BASE); wok(12'h448,1); cmd(4); rok(12'h450,v); check_full(v);
 reset=1; repeat(3)@(posedge clk); reset=0; repeat(3)@(posedge clk);
 rok(12'h448,v); if(v!==0)$fatal(1,"reset did not disarm"); wbad(12'h420,4);
 $display("reset disarms DMA OK");
 $display("ALL_DMA_TB_PASS bursts=%0d beats=%0d",bursts,total_beats);
 $finish;
end
endmodule
