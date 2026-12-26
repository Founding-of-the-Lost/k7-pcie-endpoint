// MCPU change-scan block (SCN1), mailbox offsets 0x400-0xFFF, MCPU clock domain.
// 256 KiB on-card buffer (64 banks x 1024 x 32 bit). Every write - from the on-card producer or
// from the host - is compared with the stored word; only a real value change is stored and marks
// its 64-byte line dirty. The first change to a line appends the line index to a dirty list,
// so the host can learn exactly which lines changed without reading the buffer.
//
// DMA ENGINE v2 (dma-engine-v2). Hardware-tested 2026-12-24 in the Gen1 x4 build: all DMA tests pass,
// full 256 KB DMA ~980 us (v37 engine ~2.7 ms). Register map, host buffer layout,
// burst shapes (address, length, order, payload) and fence rules are unchanged from v36/v37; only the
// timing changes:
//  - Word interleave: word w lives in bank {w[15:11], w[0]} at row w[10:1], so the two words of a 64-bit
//    beat sit in a bank pair at the same row and are read in ONE cycle (v37: one 32-bit word per cycle).
//    Same 64 x 1024 x 32 memories, one write and one read port each; only the address decode changed.
//  - Fill and send overlap: a producer reads beats into a 32-beat FIFO (two full bursts) while the sender
//    transmits the previous burst (v37: fill 32 cycles, then send, strictly alternating).
//  - A burst starts only when ALL its beats are in the FIFO, so valid never drops inside a burst (as v37).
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
//  Burst lengths are 32 (image), 16 (line), even 2..32 (list, odd tail padded) or 1 (sequence): never odd >= 3.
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
 localparam IDLE=0, P0=1, P1=2, ZERO=3, CL0=4, CL1=5, DRUN=6;
 localparam M_FULL=0, M_LIST=1, M_LINE=2, M_SEQ=3;
 localparam PS_DESC=0, PS_DATA=1, PS_LREQ=2, PS_LGOT=3, PS_DONE=4;
 localparam [8:0] NEED_PAGES = 9'd69;  // 0x45000 bytes
 localparam [5:0] BDEPTH = 6'd32;      // beat FIFO depth (two 32-DWORD bursts)
 reg [3:0] st=IDLE;
 wire busy=st!=IDLE;
 reg [15:0] winbase=0; reg [11:0] listbase=0; reg [12:0] count=0;
 reg [23:0] kwrites=0, left=0; reg [31:0] x=32'h1; reg [31:0] mask=32'hffffffff;
 reg [31:0] frames=0, seen=0, changed=0, clocks=0, run=0;
 reg host=0; reg [31:0] hval=0, delta=0; reg [15:0] fa=0; reg [12:0] ci=0;
 // DMA configuration / status
 reg [19:0] dma_base=0; reg [8:0] dma_pages=0; reg dma_en=0; reg [15:0] dma_viol=0; reg [31:0] dma_ops=0;
 function [31:0] xs(input [31:0] v); reg [31:0] t; begin t=v^(v<<13); t=t^(t>>17); xs=t^(t<<5); end endfunction
 function [5:0] bk(input [15:0] w); bk={w[15:11], w[0]}; endfunction   // word -> bank (pair interleave)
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
 // ---- DMA producer state (reads beats into the FIFO) ----
 reg [1:0] pmode=M_FULL; reg [2:0] pst=PS_DONE;
 reg [15:0] p_src=0;        // next data word (even) of the current burst
 reg [11:0] p_lidx=0;       // next list entry to read
 reg [12:0] p_lpos=0;       // first list entry of the current list burst
 reg [12:0] p_li=0;         // dirty line being sent (index into the list)
 reg [11:0] p_blk=0;        // full-image block
 reg [19:0] p_off=0; reg [5:0] p_dn=0; reg [4:0] p_beats=0; reg p_half=0;
 reg [5:0] reserved=0;      // beats allocated in the FIFO (issued, not yet popped)
 // ---- read pipeline (issue -> memory output -> FIFO write) ----
 wire room = reserved < BDEPTH;
 wire p_pair_re = st==DRUN && pst==PS_DATA && pmode!=M_LIST && room;                  // one 64-bit data beat
 wire p_list_re = st==DRUN && ((pst==PS_DATA && pmode==M_LIST && (p_half || room)) || pst==PS_LREQ);
 wire p_seq     = st==DRUN && pst==PS_DESC && pmode==M_SEQ && room;                     // (needs desc room too, below)
 reg s1_pair=0, s1_list=0, s1_lhi=0, s1_seq=0; reg [4:0] s1_bp=0; reg [11:0] list_lo=0;
 // ---- descriptor FIFO (4) and beat FIFO (32 x 64, LUT RAM, async read) ----
 reg [19:0] dq_off [0:3]; reg [5:0] dq_dn [0:3]; reg [1:0] dq_wr=0, dq_rd=0; reg [2:0] dq_count=0;
 reg [63:0] bfifo [0:31]; reg [4:0] b_wr=0, b_rd=0; reg [5:0] bcount=0;
 integer j;
 initial for (j=0;j<4;j=j+1) begin dq_off[j]=0; dq_dn[j]=0; end
 initial for (j=0;j<32;j=j+1) bfifo[j]=0;
 // ---- data banks ----
 wire start_host = wr && !wr_err && hdata_w;
 wire [15:0] raddr = st==IDLE ? (start_host ? hwaddr : hraddr) : (p_pair_re ? p_src : x1[15:0]);
 wire data_re = (st==P0) || p_pair_re || (st==IDLE && (start_host || (rd && hdata_r)));
 reg [5:0] rbank=0; wire [2047:0] douts;
 wire [31:0] old = douts[rbank*32+:32];
 wire [31:0] nv = host ? hval : old ^ delta;
 wire do_change = st==P1 && nv!=old;
 wire zero_w = st==ZERO && ci<13'd1024;
 wire [5:0] fbank = bk(fa);
 genvar g;
 generate for (g=0; g<64; g=g+1) begin : bank
  reg [31:0] mem [0:1023]; reg [31:0] q=0; integer i;
  initial for (i=0;i<1024;i=i+1) mem[i]=0;
  assign douts[g*32+:32]=q;
  wire re = data_re && raddr[15:11]==g[5:1] && (p_pair_re || raddr[0]==g[0]);
  always @(posedge clk) begin
   if ((do_change && fbank==g) || zero_w) mem[zero_w ? ci[9:0] : fa[10:1]] <= zero_w ? 32'd0 : nv;
   if (re) q <= mem[raddr[10:1]];
  end
 end endgenerate
 // ---- dirty bits and dirty list ----
 reg dirty [0:4095]; reg dirty_q=0;
 reg [11:0] list [0:4095]; reg [11:0] list_q=0;
 initial for (j=0;j<4096;j=j+1) begin dirty[j]=0; list[j]=0; end
 wire dirty_re = data_re;
 wire set_dirty = do_change && !dirty_q;
 wire [11:0] clear_line = list_q;
 wire [11:0] p_list_addr = pst==PS_LREQ ? p_li[11:0] : p_lidx;
 always @(posedge clk) begin
  if (dirty_re) dirty_q <= dirty[raddr[15:4]];
  if (set_dirty) dirty[fa[15:4]] <= 1'b1;
  else if (st==ZERO) dirty[ci[11:0]] <= 1'b0;
  else if (st==CL1) dirty[clear_line] <= 1'b0;
  if (set_dirty) list[count[11:0]] <= fa[15:4];
  if (st==CL0 || p_list_re || (st==IDLE && rd && hlist_r))
   list_q <= list[st==CL0 ? ci[11:0] : p_list_re ? p_list_addr : hlistaddr];
 end
 // ---- beat FIFO write (stage 1: memory outputs are valid this cycle) ----
 wire b_push = s1_pair || s1_seq || (s1_list && s1_lhi);
 wire [63:0] b_in = s1_seq ? {32'd0, dma_ops+32'd1} : s1_list ? {20'd0, list_q, 20'd0, list_lo} : douts[s1_bp*64+:64];
 always @(posedge clk) if (b_push) bfifo[b_wr] <= b_in;
 // ---- DMA sender (one burst from the FIFO head; starts only when all its beats are buffered) ----
 wire [19:0] c_off = dq_off[dq_rd]; wire [5:0] c_dn = dq_dn[dq_rd];
 wire [4:0] c_nb_m1 = (c_dn - 6'd1) >> 1; wire [5:0] c_nb = {1'b0, c_nb_m1} + 6'd1;
 wire c_full = dq_count!=0 && bcount >= c_nb;
 wire [20:0] dend = {1'b0, c_off} + {13'd0, c_dn, 2'b00};          // byte offset just past the burst
 wire fence_ok = dma_en && dma_bme && c_dn!=0 && dend <= {dma_pages, 12'd0};
 // The fence is decided once per burst, at its first beat; a started burst always completes, so the
 // write stream never carries a truncated packet (base/size cannot change while busy).
 reg sending=0; reg [4:0] dbeat=0;
 wire c_drop = st==DRUN && !sending && c_full && !fence_ok;
 assign dma_valid = st==DRUN && (sending || (c_full && fence_ok));
 assign dma_first = dbeat==0;
 assign dma_last  = dbeat==c_nb_m1;
 assign dma_adr   = {dma_base, 12'd0} + {12'd0, c_off};
 assign dma_len   = {4'd0, c_dn};
 assign dma_dat   = bfifo[b_rd];
 wire c_take = dma_valid && dma_ready;
 wire c_end  = c_drop || (c_take && dma_last);                     // head burst leaves the queue
 wire [5:0] pop_n = c_drop ? c_nb : {5'd0, c_take};
 // ---- producer descriptor push ----
 wire dq_room = dq_count < 3'd4;
 wire [12:0] list_left = count - p_lpos;
 wire [5:0] list_dn = (list_left >= 32) ? 6'd32 : list_left[5:0] + {5'd0, list_left[0]};   // even (v37 rule)
 wire d_full = pst==PS_DESC && pmode==M_FULL && dq_room;
 wire d_list = pst==PS_DESC && pmode==M_LIST && dq_room;
 wire d_line = pst==PS_LGOT && dq_room;
 wire d_seq  = p_seq && dq_room;
 wire dq_push = st==DRUN && (d_full || d_list || d_line || d_seq);
 wire [19:0] dq_push_off = d_full ? {p_blk, 7'd0} : d_list ? (20'h40000 + {5'd0, p_lpos[11:0], 2'b00}) : d_line ? {2'd0, list_q, 6'd0} : 20'h44000;
 wire [5:0]  dq_push_dn  = d_full ? 6'd32 : d_list ? list_dn : d_line ? 6'd16 : 6'd1;
 wire alloc = p_pair_re || (p_list_re && pst==PS_DATA && !p_half) || d_seq;
 // ---- control ----
 reg [11:0] ra_q=0; reg rsel_list=0, rsel_data=0, rbad=0;
 always @(posedge clk) begin
  if (reset) begin
   st<=IDLE; sending<=0; pst<=PS_DONE; // buffer, dirty set and list survive transport reset (a reset mid-command leaves it partial: ZERO)
   s1_pair<=0; s1_list<=0; s1_seq<=0;
   dma_en<=0; // a reset always disarms DMA; the driver re-arms it with a fresh buffer
  end else begin
   if (busy) run<=run+1;
   if (wr && wa==12'h448 && !wd[0]) dma_en<=1'b0; // disarm is accepted in any state (in-flight bursts are then dropped)
   // read pipeline stage 1
   s1_pair <= p_pair_re; s1_bp <= p_src[15:11];
   s1_list <= p_list_re && pst==PS_DATA; s1_lhi <= p_half;
   s1_seq  <= d_seq;
   if (s1_list && !s1_lhi) list_lo <= list_q;
   if (b_push) b_wr <= b_wr + 5'd1;
   // FIFO occupancy
   bcount   <= bcount + {5'd0, b_push} - pop_n;
   reserved <= reserved + {5'd0, alloc} - pop_n;
   if (dq_push) begin dq_off[dq_wr] <= dq_push_off; dq_dn[dq_wr] <= dq_push_dn; dq_wr <= dq_wr + 2'd1; end
   dq_count <= dq_count + {2'd0, dq_push} - {2'd0, c_end};
   if (c_end) dq_rd <= dq_rd + 2'd1;
   b_rd <= b_rd + pop_n[4:0];
   // sender
   if (c_drop) dma_viol <= dma_viol + 1;                          // dropped, never started
   else if (c_take) begin
    if (dma_last) begin sending<=0; dbeat<=0; end else begin sending<=1; dbeat<=dbeat+1; end
   end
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
        else begin // 4: full image; 5: dirty list then dirty lines (with nothing dirty only the sequence word)
         st<=DRUN; pst<=PS_DESC; sending<=0; dbeat<=0;
         dq_wr<=0; dq_rd<=0; dq_count<=0; b_wr<=0; b_rd<=0; bcount<=0; reserved<=0;
         p_blk<=0; p_lpos<=0;
         pmode <= wd==4 ? M_FULL : (count==0 ? M_SEQ : M_LIST);
        end
       end
       default: begin host<=1; hval<=wd; fa<=hwaddr; rbank<=bk(hwaddr); run<=1; st<=P1; end // data window
      endcase
     end
     if (rd && hdata_r) rbank<=bk(hraddr);
    end
    P0: begin fa<=x1[15:0]; rbank<=bk(x1[15:0]); delta<=x2&mask; x<=x2; st<=P1; end
    P1: begin
     seen<=seen+1;
     if (nv!=old) begin changed<=changed+1; if (!dirty_q) count<=count+1; end
     if (host || left==1) begin st<=IDLE; if (!host) begin frames<=frames+1; clocks<=run+1; end end
     else begin left<=left-1; st<=P0; end
    end
    ZERO: begin ci<=ci+1; if (ci==13'd4095) begin count<=0; st<=IDLE; clocks<=run+1; end end
    CL0: begin if (ci==count) begin count<=0; st<=IDLE; clocks<=run+1; end else st<=CL1; end
    CL1: begin ci<=ci+1; st<=CL0; end
    // ---- DMA: producer walks the bursts; the sender (above) drains them ----
    DRUN: begin
     case (pst)
      PS_DESC: case (pmode)
       M_FULL: if (dq_room) begin p_src<={p_blk[10:0], 5'd0}; p_beats<=5'd15; pst<=PS_DATA; end
       M_LIST: if (dq_room) begin p_lidx<=p_lpos[11:0]; p_dn<=list_dn; p_beats<=list_dn[5:1]-5'd1; p_half<=0; pst<=PS_DATA; end
       M_SEQ:  if (d_seq) pst<=PS_DONE;
       default: pst<=PS_DONE;
      endcase
      PS_DATA: begin
       if (p_pair_re) p_src<=p_src+16'd2;
       if (p_list_re) begin p_lidx<=p_lidx+12'd1; p_half<=!p_half; end
       if (p_pair_re || (p_list_re && p_half)) begin      // a beat completed its issue
        if (p_beats!=0) p_beats<=p_beats-5'd1;
        else case (pmode)                                  // last beat of the burst issued: pick the next burst
         M_FULL: begin if (p_blk==12'd2047) pmode<=M_SEQ; else p_blk<=p_blk+12'd1; pst<=PS_DESC; end
         M_LIST: if (p_lpos+{7'd0,p_dn} >= count) begin pmode<=M_LINE; p_li<=0; pst<=PS_LREQ; end
                 else begin p_lpos<=p_lpos+{7'd0,p_dn}; pst<=PS_DESC; end
         default: begin if (p_li+13'd1==count) begin pmode<=M_SEQ; pst<=PS_DESC; end else begin p_li<=p_li+13'd1; pst<=PS_LREQ; end end
        endcase
       end
      end
      PS_LREQ: pst<=PS_LGOT;                                             // list_q <= list[p_li]
      PS_LGOT: if (dq_room) begin p_src<={list_q, 4'd0}; p_beats<=5'd7; pst<=PS_DATA; end
      default: ;                                                         // PS_DONE: wait for the sender
     endcase
     // operation complete once the sequence word has left the queue (sent or dropped)
     if (pst==PS_DONE && dq_count==0 && !s1_seq && !dq_push) begin dma_ops<=dma_ops+1; clocks<=run+1; st<=IDLE; end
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
