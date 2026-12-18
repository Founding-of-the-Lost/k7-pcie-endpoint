// MCPU change-scan block (SCN1), mailbox offsets 0x400-0xFFF, MCPU clock domain.
// 256 KiB on-card buffer (64 banks x 1024 x 32 bit). Every write - from the on-card producer or
// from the host - is compared with the stored word; only a real value change is stored and marks
// its 64-byte line dirty. The first change to a line appends the line index to a dirty list,
// so the host can learn exactly which lines changed without reading the buffer.
//
// Registers (word access only):
//  0x400 R  'SCN1' (0x314e4353)
//  0x404 R  {8'd16 log2 words, 8'd4 log2 words/line, 13'd0, dma 1'b1, multi-DW reads 1'b1, busy}
//  0x408 RW window base (word index; bits 15:9 used)   0x40c RW list base (entry index; bits 11:7 used)
//  0x410 R  dirty line count (0..4096)
//  0x414 RW producer writes per FRAME (24 bit)          0x418 RW producer xorshift32 state (nonzero)
//  0x41c RW producer value mask: new = old ^ (rand & mask)  (mask 0 -> writes that change nothing)
//  0x420 W  command: 1 FRAME, 2 CLEAR dirty set, 3 ZERO buffer + clear,
//                    4 DMA FULL image, 5 DMA DIRTY list + lines (4/5 need DMA enabled and bus mastering)
//  0x424 R  frames   0x428 R writes seen   0x42c R words changed   0x430 R clocks of last command
//  v36 DMA (host buffer = one driver-owned common buffer; card fences every burst to it):
//  0x440 RW DMA base, bus address (4 KiB aligned; bits 11:0 ignored)  - write rejected while enabled
//  0x444 RW DMA size in bytes (4 KiB units, <= 1 MiB)                  - write rejected while enabled
//  0x448 RW DMA control: bit0 enable. Enabling needs size >= 0x45000. Any reset disables.
//  0x44c R  {violations[15:0], 13'd0, bus master enable, enable, busy}
//  0x450 R  DMA operations completed (also the sequence number written last by each operation)
//  Host buffer layout: 0x00000-0x3ffff data image (same offsets as the card buffer),
//                      0x40000-0x43fff dirty list entries {20'd0, line}, 0x44000 sequence word.
//  A burst is at most 32 DWORDs (128 B), 128 B aligned: never above the minimum Max Payload Size and
//  never across a 4 KiB boundary. A burst outside [base, base+size), or issued while DMA is disabled or
//  bus mastering is off, is dropped and counted as a violation. The sequence word is written after all
//  data of an operation on the same ordered write stream: once the host sees it, the data is in memory.
//  0x600-0x7fc R  dirty list window (128 entries from list base), {20'd0, line}
//  0x800-0xffc RW data window (512 words from window base); host writes go through the same compare
//  Disarming (0x448 <- 0) is accepted in any state: every burst not yet started is dropped.
// Reads complete one clock after the request (rdata/rerr valid in the following cycle).
// While busy, every write and every list/data-window read is rejected (err).
module mcpu_scan(
 input clk, input reset,
 input wr, input [11:0] wa, input [31:0] wd, output wr_err,
 input rd, input [11:0] ra, output reg [31:0] rdata, output reg rerr,
 output dma_valid, input dma_ready, output dma_first, output dma_last,
 output [31:0] dma_adr, output [9:0] dma_len, output [63:0] dma_dat, input dma_bme);
 localparam IDLE=0, P0=1, P1=2, ZERO=3, CL0=4, CL1=5, DFILL=6, DSEND=7, DLREQ=8, DLGOT=9, DNEXT=10, DSEQW=11;
 localparam M_FULL=0, M_LIST=1, M_LINE=2, M_SEQ=3;
 localparam [8:0] NEED_PAGES = 9'd69;  // 0x45000 bytes
 reg [3:0] st=IDLE;
 wire busy=st!=IDLE;
 reg [15:0] winbase=0; reg [11:0] listbase=0; reg [12:0] count=0;
 reg [23:0] kwrites=0, left=0; reg [31:0] x=32'h1; reg [31:0] mask=32'hffffffff;
 reg [31:0] frames=0, seen=0, changed=0, clocks=0, run=0;
 reg host=0; reg [31:0] hval=0, delta=0; reg [15:0] fa=0; reg [12:0] ci=0;
 // DMA state
 reg [19:0] dma_base=0; reg [8:0] dma_pages=0; reg dma_en=0; reg [15:0] dma_viol=0; reg [31:0] dma_ops=0;
 reg [1:0] dmode=M_FULL; reg [16:0] dsrc=0; reg [19:0] doff=0; reg [5:0] dn=0, dk=0, dc=0; reg cap=0;
 reg [4:0] dbeat=0; reg [12:0] dli=0; reg [11:0] dblk=0;
 reg [31:0] dbuf [0:31];
 function [31:0] xs(input [31:0] v); reg [31:0] t; begin t=v^(v<<13); t=t^(t>>17); xs=t^(t<<5); end endfunction
 wire [31:0] x1=xs(x), x2=xs(x1);
 // host decode
 wire hdata_w = wa>=12'h800, hdata_r = ra>=12'h800, hlist_r = ra>=12'h600 && ra<12'h800;
 wire [15:0] hwaddr = {winbase[15:9], wa[10:2]}, hraddr = {winbase[15:9], ra[10:2]};
 wire [11:0] hlistaddr = {listbase[11:7], ra[8:2]};
 wire dma_cfg_w = wa==12'h440||wa==12'h444;
 wire reg_w = wa==12'h408||wa==12'h40c||wa==12'h414||wa==12'h418||wa==12'h41c||wa==12'h420||dma_cfg_w||wa==12'h448;
 wire dma_cmd = wa==12'h420 && (wd==4 || wd==5);
 assign wr_err = (busy && !(wa==12'h448 && !wd[0])) || !(hdata_w || reg_w) || (wa==12'h420 && (wd==0 || wd>5)) || (wa==12'h418 && wd==0)
              || (dma_cmd && !(dma_en && dma_bme))
              || (dma_cfg_w && dma_en)
              || (wa==12'h444 && (wd[11:0]!=0 || wd>32'h100000))
              || (wa==12'h448 && wd[0] && dma_pages<NEED_PAGES);
 // ---- DMA issue (reads into the burst buffer) ----
 wire dissue = st==DFILL && dk<dn;
 wire dissue_data = dissue && dmode!=M_LIST;
 wire dissue_list = dissue && dmode==M_LIST;
 wire [16:0] dsrc_k = dsrc + dk;
 // ---- data banks ----
 wire start_host = wr && !wr_err && hdata_w;
 wire [15:0] raddr = st==IDLE ? (start_host ? hwaddr : hraddr) : (dissue_data ? dsrc_k[15:0] : x1[15:0]);
 wire data_re = (st==P0) || dissue_data || (st==IDLE && (start_host || (rd && hdata_r)));
 reg [5:0] rbank=0; wire [2047:0] douts;
 wire [31:0] old = douts[rbank*32+:32];
 wire [31:0] nv = host ? hval : old ^ delta;
 wire do_change = st==P1 && nv!=old;
 wire zero_w = st==ZERO && ci<13'd1024;
 genvar g;
 generate for (g=0; g<64; g=g+1) begin : bank
  reg [31:0] mem [0:1023]; reg [31:0] q=0; integer i;
  initial for (i=0;i<1024;i=i+1) mem[i]=0;
  assign douts[g*32+:32]=q;
  always @(posedge clk) begin
   if ((do_change && fa[15:10]==g) || zero_w) mem[zero_w ? ci[9:0] : fa[9:0]] <= zero_w ? 32'd0 : nv;
   if (data_re && raddr[15:10]==g) q <= mem[raddr[9:0]];
  end
 end endgenerate
 // ---- dirty bits and dirty list ----
 reg dirty [0:4095]; reg dirty_q=0;
 reg [11:0] list [0:4095]; reg [11:0] list_q=0; integer j;
 initial for (j=0;j<4096;j=j+1) begin dirty[j]=0; list[j]=0; end
 initial for (j=0;j<32;j=j+1) dbuf[j]=0;
 wire dirty_re = data_re;
 wire set_dirty = do_change && !dirty_q;
 wire [11:0] clear_line = list_q;
 always @(posedge clk) begin
  if (dirty_re) dirty_q <= dirty[raddr[15:4]];
  if (set_dirty) dirty[fa[15:4]] <= 1'b1;
  else if (st==ZERO) dirty[ci[11:0]] <= 1'b0;
  else if (st==CL1) dirty[clear_line] <= 1'b0;
  if (set_dirty) list[count[11:0]] <= fa[15:4];
  if (st==CL0 || st==DLREQ || dissue_list || (st==IDLE && rd && hlist_r))
   list_q <= list[st==CL0 ? ci[11:0] : st==DLREQ ? dli[11:0] : dissue_list ? dsrc_k[11:0] : hlistaddr];
 end
 // Burst buffer: ONE synchronous write port and two asynchronous read ports, so it maps to LUT RAM
 // (captured data/list words, or the sequence word in DSEQW).
 wire dbuf_we = cap || st==DSEQW;
 wire [4:0] dbuf_wa = st==DSEQW ? 5'd0 : dc[4:0];
 wire [31:0] dbuf_wd = st==DSEQW ? dma_ops+1 : (dmode==M_LIST ? {20'd0, list_q} : old);
 always @(posedge clk) if (dbuf_we) dbuf[dbuf_wa] <= dbuf_wd;
 // ---- DMA send (one burst from dbuf) ----
 wire [4:0] nbeats_m1 = (dn - 6'd1) >> 1;
 wire [20:0] dend = {1'b0, doff} + {13'd0, dn, 2'b00};          // byte offset just past the burst
 wire fence_ok = dma_en && dma_bme && dn!=0 && dend <= {dma_pages, 12'd0};
 // The fence is decided once per burst, at its first beat; a started burst always completes, so the
 // write stream never carries a truncated packet (base/size cannot change while busy).
 reg sending=0;
 assign dma_valid = st==DSEND && (sending || fence_ok);
 assign dma_first = dbeat==0;
 assign dma_last  = dbeat==nbeats_m1;
 assign dma_adr   = {dma_base, 12'd0} + {12'd0, doff};
 assign dma_len   = {4'd0, dn};
 assign dma_dat   = {dbuf[{dbeat,1'b1}], dbuf[{dbeat,1'b0}]};
 wire [12:0] list_left = count - dsrc[12:0];
 // v37: list bursts always carry an EVEN number of DWORDs (an odd tail is padded with one stale entry the
 // host ignores; it stays inside the 16 KB list region). On hardware, 3-DW-header TLPs whose payload is odd
 // and >= 3 (full last 64-bit beat, >= 3 beats) wedge the TX path; even payloads end on a half beat.
 wire [12:0] list_rem = list_left - {7'd0, dn};
 // ---- control ----
 reg [11:0] ra_q=0; reg rsel_list=0, rsel_data=0, rbad=0;
 always @(posedge clk) begin
  if (reset) begin
   st<=IDLE; sending<=0; // buffer, dirty set and list survive transport reset (a reset mid-command leaves it partial: ZERO)
   dma_en<=0; // a reset always disarms DMA; the driver re-arms it with a fresh buffer
  end else begin
   if (busy) run<=run+1;
   if (wr && wa==12'h448 && !wd[0]) dma_en<=1'b0; // disarm is accepted in any state (in-flight bursts are then dropped)
   // burst capture: data/list read issued last cycle lands in dbuf
   cap <= dissue;
   if (cap) dc <= dc+1;
   case (st)
    IDLE: begin
     if (wr && !wr_err) begin
      case (wa)
       12'h408: winbase<=wd[15:0];
       12'h40c: listbase<=wd[11:0];
       12'h414: kwrites<=wd[23:0];
       12'h418: x<=wd;
       12'h41c: mask<=wd;
       12'h440: dma_base<=wd[31:12];
       12'h444: dma_pages<=wd[20:12];
       12'h448: if (wd[0]) dma_en<=1'b1;
       12'h420: begin
        run<=1;
        if (wd==1) begin if (kwrites!=0) begin left<=kwrites; host<=0; st<=P0; end else clocks<=1; end
        else if (wd==2) begin ci<=0; st<=CL0; end
        else if (wd==3) begin ci<=0; st<=ZERO; end
        else if (wd==4) begin dmode<=M_FULL; dblk<=0; dsrc<=0; doff<=0; dn<=32; dk<=0; dc<=0; st<=DFILL; end
        else begin // 5: dirty list then dirty lines; with nothing dirty only the sequence word is sent
         if (count==0) begin dmode<=M_SEQ; doff<=20'h44000; dn<=1; dbeat<=0; st<=DSEQW; end
         else begin dmode<=M_LIST; dsrc<=0; doff<=20'h40000; dn<=(count>=32) ? 6'd32 : count[5:0]+{5'd0,count[0]}; dk<=0; dc<=0; st<=DFILL; end
        end
       end
       default: begin host<=1; hval<=wd; fa<=hwaddr; rbank<=hwaddr[15:10]; run<=1; st<=P1; end // data window
      endcase
     end
     if (rd && hdata_r) rbank<=hraddr[15:10];
    end
    P0: begin fa<=x1[15:0]; rbank<=x1[15:10]; delta<=x2&mask; x<=x2; st<=P1; end
    P1: begin
     seen<=seen+1;
     if (nv!=old) begin changed<=changed+1; if (!dirty_q) count<=count+1; end
     if (host || left==1) begin st<=IDLE; if (!host) begin frames<=frames+1; clocks<=run+1; end end
     else begin left<=left-1; st<=P0; end
    end
    ZERO: begin ci<=ci+1; if (ci==13'd4095) begin count<=0; st<=IDLE; clocks<=run+1; end end
    CL0: begin if (ci==count) begin count<=0; st<=IDLE; clocks<=run+1; end else st<=CL1; end
    CL1: begin ci<=ci+1; st<=CL0; end
    // ---- DMA ----
    DFILL: begin
     if (dissue) begin dk<=dk+1; if (dissue_data) rbank<=dsrc_k[15:10]; end
     if (cap && dc+1==dn) begin dbeat<=0; st<=DSEND; end
    end
    DSEND: begin
     if (!sending && !fence_ok) begin dma_viol<=dma_viol+1; st<=DNEXT; end  // dropped, never started
     else if (dma_ready) begin
      if (dma_last) begin sending<=0; st<=DNEXT; end else begin sending<=1; dbeat<=dbeat+1; end
     end
    end
    DSEQW: st<=DSEND;                                                  // dbuf[0] <= sequence (write port below)
    DLREQ: st<=DLGOT;                                                  // list_q <= list[dli]
    DLGOT: begin dsrc<={1'b0, list_q, 4'd0}; doff<={4'd0, list_q, 6'd0}; dn<=16; dk<=0; dc<=0; st<=DFILL; end
    DNEXT: begin // after a burst (or to start the sequence word): pick the next burst
     case (dmode)
      M_FULL: if (dblk==12'd2047) begin dmode<=M_SEQ; doff<=20'h44000; dn<=1; dbeat<=0; st<=DSEQW; end
              else begin dblk<=dblk+1; dsrc<=dsrc+32; doff<=doff+128; dk<=0; dc<=0; st<=DFILL; end
      M_LIST: if (dsrc[12:0]+dn >= count) begin dmode<=M_LINE; dli<=0; st<=DLREQ; end
              else begin
               dsrc<=dsrc+dn; doff<=doff+{dn,2'b00};
               dn<=(list_rem >= 32) ? 6'd32 : list_rem[5:0]+{5'd0,list_rem[0]}; dk<=0; dc<=0; st<=DFILL;
              end
      M_LINE: if (dli+1==count) begin dmode<=M_SEQ; doff<=20'h44000; dn<=1; dbeat<=0; st<=DSEQW; end
              else begin dli<=dli+1; st<=DLREQ; end
      M_SEQ:  begin dma_ops<=dma_ops+1; clocks<=run+1; st<=IDLE; end      // sequence word sent (or dropped)
     endcase
    end
    default: st<=IDLE;
   endcase
  end
  // read response (registered request; data valid next cycle)
  ra_q<=ra; rsel_list<=rd && hlist_r; rsel_data<=rd && hdata_r;
  rbad<= rd && (((hdata_r||hlist_r) && busy) || (!hdata_r && !hlist_r && (ra[1:0]!=0 || ra>12'h450 || (ra>12'h430 && ra<12'h440))));
 end
 always @* begin
  rerr=rbad; rdata=0;
  if (rsel_data) rdata=old;
  else if (rsel_list) rdata={20'd0,list_q};
  else case (ra_q)
   12'h400: rdata=32'h314e4353;
   12'h404: rdata={8'd16,8'd4,13'd0,1'b1,1'b1,busy}; // bit1 multi-DWORD MMIO reads, bit2 DMA (v36)
   12'h408: rdata={16'd0,winbase};
   12'h40c: rdata={20'd0,listbase};
   12'h410: rdata={19'd0,count};
   12'h414: rdata={8'd0,kwrites};
   12'h418: rdata=x;
   12'h41c: rdata=mask;
   12'h424: rdata=frames;
   12'h428: rdata=seen;
   12'h42c: rdata=changed;
   12'h430: rdata=clocks;
   12'h440: rdata={dma_base,12'd0};
   12'h444: rdata={11'd0,dma_pages,12'd0};
   12'h448: rdata={31'd0,dma_en};
   12'h44c: rdata={dma_viol,13'd0,dma_bme,dma_en,busy};
   12'h450: rdata=dma_ops;
   default: rdata=0;
  endcase
 end
endmodule
