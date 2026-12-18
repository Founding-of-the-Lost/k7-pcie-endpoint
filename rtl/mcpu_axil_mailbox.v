// New AXI-Lite control adapter. One command/result, engine-clock domain only.
// v34: offsets 0x400-0xFFF are forwarded to mcpu_scan (change-scan block); 0x000-0x3FF unchanged.
module mcpu_axil_mailbox(
 input clk,input reset,
 input [11:0] s_awaddr,input s_awvalid,output s_awready,
 input [31:0] s_wdata,input [3:0] s_wstrb,input s_wvalid,output s_wready,
 output reg [1:0] s_bresp=0,output reg s_bvalid=0,input s_bready,
 input [11:0] s_araddr,input s_arvalid,output s_arready,
 output reg [31:0] s_rdata=0,output reg [1:0] s_rresp=0,output reg s_rvalid=0,input s_rready,
 output reg cmd_valid=0,input cmd_ready,output [7:0] cmd_op,cmd_flags,
 output [127:0] cmd_args,input engine_done,input [7:0] engine_status,input [1263:0] engine_snapshot,
 output attention,
 // v36: SCN1 DMA request stream (to a write-only LitePCIe master port), same clock domain
 output dma_valid,input dma_ready,output dma_first,output dma_last,output [31:0] dma_adr,output [9:0] dma_len,output [63:0] dma_dat,input dma_bme);
 reg aw_full=0,w_full=0;reg [11:0] aw=0;reg [31:0] wd=0;reg [3:0] ws=0;
 reg [31:0] control=0;reg [127:0] arguments=0;
 reg busy=0,pending=0,discard=0;reg [31:0] seq=0;reg [7:0] result_status=0;reg [1279:0] result=0;
 assign s_awready=!reset&&!aw_full&&!s_bvalid;
 assign s_wready=!reset&&!w_full&&!s_bvalid;
 reg scan_rp=0;
 wire wr_now=aw_full&&w_full&&!s_bvalid;
 wire scan_w=wr_now&&aw>=12'h400&&aw[1:0]==0&&ws==15;
 assign s_arready=!reset&&!s_rvalid&&!scan_rp&&!(wr_now&&aw>=12'h400);
 wire scan_r=s_arvalid&&s_arready&&s_araddr>=12'h400&&s_araddr[1:0]==0;
 wire scan_wr_err;wire [31:0] scan_rdata;wire scan_rerr;
 mcpu_scan scan(.clk(clk),.reset(reset),.wr(scan_w),.wa(aw),.wd(wd),.wr_err(scan_wr_err),.rd(scan_r),.ra(s_araddr),.rdata(scan_rdata),.rerr(scan_rerr),
  .dma_valid(dma_valid),.dma_ready(dma_ready),.dma_first(dma_first),.dma_last(dma_last),.dma_adr(dma_adr),.dma_len(dma_len),.dma_dat(dma_dat),.dma_bme(dma_bme));
 assign cmd_op=control[7:0];assign cmd_flags=control[15:8];assign cmd_args=arguments;
 assign attention=pending;
 function [31:0] merge(input [31:0] old_value,input [31:0] data,input [3:0] strobe);
 integer k;begin merge=old_value;for(k=0;k<4;k=k+1)if(strobe[k])merge[k*8+:8]=data[k*8+:8];end endfunction
 always @(posedge clk)begin
  cmd_valid<=0;scan_rp<=0;
  if(reset)begin
   aw_full<=0;w_full<=0;s_bvalid<=0;s_rvalid<=0;pending<=0;
   // Transport reset cannot cancel a command already accepted by the engine.
   // Quarantine its completion before allowing another submission.
   busy<=busy&&!engine_done;discard<=busy&&!engine_done;
  end else begin
   if(engine_done&&busy)begin
    busy<=0;discard<=0;
    if(!discard)begin pending<=1;result_status<=engine_status;result<={16'd0,engine_snapshot};end
   end
   if(s_bvalid&&s_bready)s_bvalid<=0;
   if(s_rvalid&&s_rready)s_rvalid<=0;
   if(s_awvalid&&s_awready)begin aw<=s_awaddr;aw_full<=1;end
   if(s_wvalid&&s_wready)begin wd<=s_wdata;ws<=s_wstrb;w_full<=1;end
   if(aw_full&&w_full&&!s_bvalid)begin
    aw_full<=0;w_full<=0;s_bvalid<=1;s_bresp<=0;
    if(aw[1:0]!=0)s_bresp<=2;
    else case(aw)
     12'h020:if(!busy&&!pending)control<=merge(control,wd,ws);else s_bresp<=2;
     12'h024,12'h028,12'h02c,12'h030:
      if(!busy&&!pending)arguments[(aw-12'h024)*8+:32]<=merge(arguments[(aw-12'h024)*8+:32],wd,ws);else s_bresp<=2;
     12'h034:if(!busy&&!pending&&cmd_ready&&ws==15)begin seq<=wd;cmd_valid<=1;busy<=1;end else s_bresp<=2;
     12'h038:if(pending&&ws==15&&wd==seq)pending<=0;else s_bresp<=2;
     default:if(!(scan_w&&!scan_wr_err))s_bresp<=2;
    endcase
   end
   if(scan_rp)begin s_rvalid<=1;s_rdata<=scan_rdata;s_rresp<=scan_rerr?2'd2:2'd0;end
   if(s_arvalid&&s_arready)begin
    if(scan_r)scan_rp<=1;else begin s_rvalid<=1;s_rresp<=0;s_rdata<=0;end
    if(scan_r);else if(s_araddr[1:0]!=0)s_rresp<=2;
    else case(s_araddr)
     12'h000:s_rdata<=32'h3150434d; // MCP1 little endian
     12'h004:s_rdata<=1;
     12'h008:s_rdata<={29'd0,cmd_ready,pending,busy};
     12'h00c:s_rdata<=seq;
     12'h010:s_rdata<={24'd0,result_status};
     12'h020:s_rdata<=control;
     12'h024,12'h028,12'h02c,12'h030:s_rdata<=arguments[(s_araddr-12'h024)*8+:32];
     default:if(s_araddr>=12'h100&&s_araddr<12'h1a0&&pending)s_rdata<=result[(s_araddr-12'h100)*8+:32];else s_rresp<=2;
    endcase
   end
  end
 end
endmodule
