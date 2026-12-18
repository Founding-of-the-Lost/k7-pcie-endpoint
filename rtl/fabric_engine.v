// Original MCPU synchronous programmable graph. All node edges delay one logical tick.
module fabric_engine #(parameter PREFETCH=1)(input clk,input valid,output ready,input[7:0] op,input[7:0] flags,input[127:0] args,output reg done=0,output reg[7:0] status=0,output reg[1263:0] snapshot);
 localparam IDLE=0,DISPATCH=1,CLEAR=2,LOAD=3,CAPTURE=4,EVAL=5,COMMIT_TICK=6,READ_WAIT=7,READ_DONE=8,PIPE=12,FILL=13;
 reg[3:0] state=CLEAR;assign ready=state==IDLE;
 reg[7:0] op_q=0,flags_q=0;reg[127:0] args_q=0;
 reg[10:0] clear_row=0,row_offset=0,step=0;
 reg[15:0] fill_word=0,fill_stride=0;
 reg[15:0] remaining=0;reg[31:0] seed=0;reg[3:0] shift=0;
 reg[31:0] epoch=0,generation=0,published=0,stalls=0,read_value=0;
 reg[63:0] ticks=0,evaluations=0,suppressed=0,cycles=0,bulk_ticks=0;
 reg[31:0] source_skips=0;
 reg context_sources=0;
 reg memory_valid=0,quiescent=0,source_reused=0,temporal=0,shadow_temporal;
 reg[10:0] memory_offset=0,quiet_offset=0;
 reg[4:0] enabled_count=0,shadow_enabled_count;
 reg prefetch_pending=0,prefetch_mode=0,prefetch_valid=0,source_from_q=0,start_q_hit=0,start_reuse=0;reg[10:0] next_offset=0,prefetch_offset=0;
 reg[7:0] code[0:15],sa[0:15],sb[0:15],nf[0:15];
 reg[31:0] mask[0:15],imm[0:15];
 reg[7:0] shadow_code[0:15],shadow_sa[0:15],shadow_sb[0:15],shadow_nf[0:15];
 reg[31:0] shadow_mask[0:15],shadow_imm[0:15];
 reg[10:0] window[0:31],shadow_window[0:31];
 reg[31:0] out[0:15],last_a[0:15],last_b[0:15],a[0:15],b[0:15],candidate[0:15];
 reg[15:0] cache_valid=0,semantic=0,execute=0;
 reg[15:0] held[0:31];wire[15:0] memory_q[0:31];reg[31:0] active=0;reg[31:0] shadow_active;
 reg[594:0] fifo[0:15];reg[3:0] wr=0,rd=0;reg[4:0] count=0;
 wire fast_memory=!flags_q[4]&&!flags_q[2]&&!flags_q[3];
 wire prefetch_hit=fast_memory&&prefetch_valid&&prefetch_offset==args_q[82:72];
 wire reuse_start=fast_memory&&(active==0||(memory_valid&&memory_offset==args_q[82:72])||prefetch_hit);
 wire reuse_next=fast_memory&&(active==0||(memory_valid&&memory_offset==((row_offset+step)&11'h7ff)));
 wire bulk_ok=fast_memory&&!flags_q[0]&&quiescent&&step==0&&quiet_offset==row_offset&&source_reused&&(flags_q[1]||count<16);
 wire prefetch_issue=state==EVAL && prefetch_mode && remaining>1;
 wire next_source_ready=reuse_next||prefetch_pending;
 reg[594:0] popped=0;reg[15:0] emit_mask;reg[511:0] next_values;integer i,j;
 // Four independent histories share one graph and one five-stage datapath.
 reg[31:0] ctx_out[0:63],ctx_last_a[0:63],ctx_last_b[0:63],ctx_epoch[0:3],ctx_next_epoch[0:3];
 reg[15:0] ctx_valid[0:3];
 reg[3:0] p_valid=0;
 reg[1:0] p_c0=0,p_c1=0,p_c2=0,p_c3=0,p_next=0,p_gap=0,last_context=0;
 reg[15:0] p_left=0,p_execute3=0,p_semantic3=0;
 reg[31:0] p_a2[0:15],p_b2[0:15],p_a3[0:15],p_b3[0:15];
 reg[31:0] p_prior1[0:15],p_prior2[0:15],p_prior3[0:15];
 reg[31:0] p_epoch1=0,p_epoch2=0,p_epoch3=0;
 reg[15:0] p_emit;reg[511:0] p_values;reg[5:0] p_evals=0,p_skips=0;reg[5:0] next_evals,next_skips;
 wire[5:0] p_flight={5'd0,p_valid[0]}+{5'd0,p_valid[1]}+{5'd0,p_valid[2]}+{5'd0,p_valid[3]};
 wire p_issue=state==PIPE&&p_left!=0&&(op_q==10||p_gap==0)&&(flags_q[1]||({1'b0,count}+p_flight<6'd16));
 reg[49:0] route_a[0:15],route_b[0:15];
 reg[7:0] route_low_a[0:15],route_low_b[0:15];
 reg[6:0] route_high_a[0:15],route_high_b[0:15];
 wire[31:0] source_pool[0:49],routed_a[0:15],routed_b[0:15];
 reg[15:0] command_node_sel=0;reg[31:0] command_bank_sel=0;reg[63:0] command_context_node_sel=0;reg[3:0] command_context_sel=0;
 reg[31:0] selected_node_value,selected_context_value,selected_context_epoch;reg[15:0] selected_memory_value;
 wire[31:0] alu_result[0:15];
 reg legal;reg legal_q=0;wire write_memory=state==DISPATCH&&op_q==5&&legal_q;
 wire read_memory=state==DISPATCH&&op_q==6&&legal_q;
 wire[4:0] command_bank=args_q[4:0];wire[10:0] command_row=args_q[18:8];
 genvar bank;
 generate for(bank=0;bank<32;bank=bank+1)begin: banks
  (* ram_style="block" *)reg[15:0] memory[0:2047];reg[15:0] q;
  wire read_en=((state==LOAD||prefetch_issue||p_issue)&&active[bank])||(read_memory&&command_bank_sel[bank]);
  wire[10:0] address=read_memory?command_row:(window[bank]+((state==LOAD||state==PIPE)?row_offset:next_offset));
  always@(posedge clk)begin
   if(state==CLEAR)memory[clear_row]<=0;
   else if(state==FILL)memory[clear_row]<=fill_word^(bank*16'd1237);
   else if(write_memory&&command_bank_sel[bank])memory[command_row]<=args_q[39:24];
   if(read_en)q<=memory[address];
  end
  assign memory_q[bank]=q;
 end endgenerate
 function[31:0] source(input[7:0] refid);begin
  if(refid<32)source={16'd0,(source_from_q?memory_q[refid]:held[refid])};
  else if(refid<48)source=out[refid-32];
  else if(refid==49)source=epoch+1;
  else source=0;
 end endfunction
 function[31:0] context_source(input[7:0] refid,input[1:0] context_id);begin
  if(refid<32)context_source={16'd0,memory_q[refid]};
  else if(refid<48)context_source=ctx_out[{context_id,refid[3:0]}];
  else if(refid==49)context_source=ctx_epoch[context_id]+32'd1;
  else context_source=0;
 end endfunction
 function[31:0] operate(input[7:0] c,input[31:0] x,input[31:0] y,input[31:0] k,input[31:0] prior);begin
 case(c)
 1:operate=x;2:operate=x&y;3:operate=x|y;4:operate=x^y;
 5:operate=x+y;6:operate=x-y;7:operate=x>y?x-y:y-x;
 8:operate={31'd0,x==y};9:operate={31'd0,x>y};10:operate=x!=0?y:k;
 11:operate=x&k;12:operate=prior+x;13:operate=x<y?x:y;14:operate=x>y?x:y;
 15:operate=prior>=k?0:prior+1;default:operate=prior;
 endcase end endfunction
 genvar lane;
 generate for(lane=0;lane<16;lane=lane+1)begin: shared_alu
  assign alu_result[lane]=operate(code[lane],p_a2[lane],p_b2[lane],imm[lane],p_prior2[lane]);
 end endgenerate
 genvar pool_bank,pool_node,route_node,route_bit,route_ref;
 generate
 for(pool_bank=0;pool_bank<32;pool_bank=pool_bank+1)begin: route_memory
  assign source_pool[pool_bank]={16'd0,(context_sources||source_from_q)?memory_q[pool_bank]:held[pool_bank]};
 end
 for(pool_node=0;pool_node<16;pool_node=pool_node+1)begin: route_nodes
  localparam[3:0] NODE=pool_node;
  assign source_pool[32+pool_node]=context_sources?ctx_out[{p_c0,NODE}]:out[pool_node];
 end
 assign source_pool[48]=0;
 assign source_pool[49]=context_sources?ctx_next_epoch[p_c0]:epoch+32'd1;
 for(route_node=0;route_node<16;route_node=route_node+1)begin: route_lanes
  wire[31:0] group_a[0:6],group_b[0:6];
  for(route_ref=0;route_ref<7;route_ref=route_ref+1)begin: groups
   wire[31:0] low_a[0:7],low_b[0:7];
   for(genvar slot=0;slot<8;slot=slot+1)begin: slots
    localparam REF=route_ref*8+slot;
    wire[31:0] value;
    if(REF==48)assign value=imm[route_node];
    else if(REF<50)assign value=source_pool[REF];
    else assign value=0;
    assign low_a[slot]={32{route_low_a[route_node][slot]}}&value;
    assign low_b[slot]={32{route_low_b[route_node][slot]}}&value;
   end
   assign group_a[route_ref]={32{route_high_a[route_node][route_ref]}}&(low_a[0]|low_a[1]|low_a[2]|low_a[3]|low_a[4]|low_a[5]|low_a[6]|low_a[7]);
   assign group_b[route_ref]={32{route_high_b[route_node][route_ref]}}&(low_b[0]|low_b[1]|low_b[2]|low_b[3]|low_b[4]|low_b[5]|low_b[6]|low_b[7]);
  end
  assign routed_a[route_node]=(group_a[0]|group_a[1]|group_a[2]|group_a[3]|group_a[4]|group_a[5]|group_a[6])&mask[route_node];
  assign routed_b[route_node]=(group_b[0]|group_b[1]|group_b[2]|group_b[3]|group_b[4]|group_b[5]|group_b[6])&mask[route_node];
 end
 endgenerate
 reg uses_b;reg[31:0] x,y;reg dirty;reg[5:0] eval_count,skip_count;
 always@*begin
 legal=flags_q==0;
 case(op_q)
 0,1,4,8:begin legal=legal&&(args_q==0);end
 2:legal=legal&&args_q[7:0]<16&&args_q[15:8]>=1&&args_q[15:8]<=15&&args_q[23:16]<=49&&args_q[31:24]<=49&&args_q[39:32]<16&&args_q[127:104]==0&&(!(args_q[15:8]==15)||args_q[34]);
 3:legal=legal&&args_q[7:0]<32&&args_q[23:8]<2048&&args_q[127:24]==0;
 5:legal=legal&&args_q[7:0]<32&&args_q[23:8]<2048&&args_q[127:40]==0;
 6:legal=legal&&args_q[7:0]<32&&args_q[23:8]<2048&&args_q[127:24]==0;
 7:legal=flags_q<32&&!(flags_q[2]&&flags_q[3])&&args_q[15:0]!=0&&args_q[31:16]<2048&&args_q[71:64]<16&&args_q[87:72]<2048&&args_q[127:88]==0;
 9:legal=legal&&args_q[7:0]<16&&args_q[127:8]==0;
 10,11:legal=flags_q<4&&args_q[15:0]!=0&&args_q[31:16]<2048&&args_q[47:32]<2048&&args_q[55:48]<4&&args_q[127:56]==0;
 12:legal=legal&&args_q[7:0]<4&&args_q[15:8]<16&&args_q[127:16]==0;
 13:legal=legal&&args_q[7:0]<4&&args_q[127:8]==0;
 14:legal=legal&&args_q==0;
 15:legal=legal&&args_q[127:32]==0;
 default:legal=0;
 endcase
 end
 always@*begin
 shadow_temporal=0;shadow_enabled_count=0;
 for(integer n=0;n<16;n=n+1)if(shadow_nf[n][0])begin
  shadow_enabled_count=shadow_enabled_count+1;
  shadow_temporal=shadow_temporal|shadow_nf[n][2]|(shadow_sa[n]==49)|
    ((shadow_code[n]!=1&&shadow_code[n]!=11&&shadow_code[n]!=12&&shadow_code[n]!=15)&&shadow_sb[n]==49);
 end
 shadow_active=0;
 for(integer bank_id=0;bank_id<32;bank_id=bank_id+1)begin
  for(integer node_id=0;node_id<16;node_id=node_id+1)begin
   shadow_active[bank_id]=shadow_active[bank_id] | (shadow_nf[node_id][0] &&
    (shadow_sa[node_id]==bank_id ||
     ((shadow_code[node_id]!=1&&shadow_code[node_id]!=11&&shadow_code[node_id]!=12&&shadow_code[node_id]!=15)&&shadow_sb[node_id]==bank_id)));
  end
 end
 end
 always@*begin
 emit_mask=0;next_values=0;eval_count=0;skip_count=0;
 for(integer k=0;k<16;k=k+1)begin
  next_values[k*32+:32]=execute[k]?candidate[k]:out[k];
  if(execute[k])eval_count=eval_count+1;
  if(nf[k][0]&&!semantic[k])skip_count=skip_count+1;
  if(nf[k][0]&&((nf[k][1]&&next_values[k*32+:32]!=out[k])||(nf[k][3]&&semantic[k])))emit_mask[k]=1;
 end
 snapshot=0;snapshot[31:0]=32'h384e434d;snapshot[63:56]=10;
 snapshot[95:64]=epoch;snapshot[127:96]=generation;snapshot[191:128]=ticks;snapshot[255:192]=evaluations;snapshot[319:256]=suppressed;
 snapshot[351:320]=published;snapshot[359:352]={3'd0,count};snapshot[375:360]=popped[15:0];snapshot[407:376]=popped[47:16];snapshot[439:408]=popped[79:48];snapshot[951:440]=popped[591:80];
 snapshot[983:952]=read_value;snapshot[1047:984]=cycles;snapshot[1079:1048]=stalls;snapshot[1111:1080]=active;snapshot[1127:1112]=remaining;snapshot[1143:1128]={5'd0,row_offset};snapshot[1207:1144]=bulk_ticks;snapshot[1239:1208]=source_skips;
 snapshot[1247:1240]={5'd0,popped[594:592]};snapshot[1255:1248]={6'd0,p_next};snapshot[1263:1256]={6'd0,last_context};
 end
 always@*begin
  p_emit=0;p_values=0;next_evals=0;next_skips=0;
  for(integer n=0;n<16;n=n+1)begin
   p_values[n*32+:32]=p_execute3[n]?candidate[n]:p_prior3[n];
   if(execute[n])next_evals=next_evals+1;
   if(nf[n][0]&&!semantic[n])next_skips=next_skips+1;
   if(nf[n][0]&&((nf[n][1]&&p_values[n*32+:32]!=p_prior3[n])||(nf[n][3]&&p_semantic3[n])))p_emit[n]=1;
  end
 end
 always@*begin
  selected_node_value=0;selected_context_value=0;selected_context_epoch=0;selected_memory_value=0;
  for(integer r=0;r<16;r=r+1)selected_node_value=selected_node_value|({32{command_node_sel[r]}}&out[r]);
  for(integer r=0;r<64;r=r+1)selected_context_value=selected_context_value|({32{command_context_node_sel[r]}}&ctx_out[r]);
  for(integer r=0;r<4;r=r+1)selected_context_epoch=selected_context_epoch|({32{command_context_sel[r]}}&ctx_epoch[r]);
  for(integer r=0;r<32;r=r+1)selected_memory_value=selected_memory_value|({16{command_bank_sel[r]}}&memory_q[r]);
 end
 task clear_contexts;begin
  for(i=0;i<64;i=i+1)begin ctx_out[i]<=0;ctx_last_a[i]<=0;ctx_last_b[i]<=0;end
  for(i=0;i<4;i=i+1)begin ctx_valid[i]<=0;ctx_epoch[i]<=0;ctx_next_epoch[i]<=1;end
  p_valid<=0;p_left<=0;p_next<=0;p_gap<=0;last_context<=0;
 end endtask
 task complete_tick(input is_no_work);begin
  quiescent<=!flags_q[2]&&!flags_q[3]&&step==0&&!temporal&&(is_no_work||(next_values=={out[15],out[14],out[13],out[12],out[11],out[10],out[9],out[8],out[7],out[6],out[5],out[4],out[3],out[2],out[1],out[0]}));
  quiet_offset<=row_offset;
  for(i=0;i<16;i=i+1)begin
   if(!is_no_work&&execute[i])out[i]<=candidate[i];
   if(nf[i][0])begin last_a[i]<=a[i];last_b[i]<=b[i];cache_valid[i]<=1;end
  end
  ticks<=ticks+1;epoch<=epoch+1;evaluations<=evaluations+(is_no_work?0:eval_count);suppressed<=suppressed+(is_no_work?enabled_count:skip_count);
  if(!is_no_work&&emit_mask!=0)begin
   published<=published+1;
   if(!flags_q[1])begin fifo[wr]<={3'd4,next_values,generation,epoch+32'd1,emit_mask};wr<=wr+1;count<=count+1;end
  end
  remaining<=remaining-1;row_offset<=row_offset+step;next_offset<=next_offset+step;
  if(remaining==1)begin done<=1;state<=IDLE;end
  else if(!flags_q[1]&&(count==16||(count==15&&!is_no_work&&emit_mask!=0)))begin stalls<=stalls+1;status<=5;done<=1;state<=IDLE;end
  else begin
   source_reused<=next_source_ready;source_from_q<=prefetch_pending;state<=next_source_ready?EVAL:LOAD;
  end
  prefetch_pending<=0;
 end endtask
 initial begin
 for(integer k=0;k<16;k=k+1)begin
 route_a[k]=50'b1<<48;route_b[k]=50'b1<<48;route_low_a[k]=8'b1;route_low_b[k]=8'b1;route_high_a[k]=7'b1000000;route_high_b[k]=7'b1000000;
 code[k]=1;sa[k]=48;sb[k]=48;nf[k]=0;mask[k]=32'hffffffff;imm[k]=0;
 shadow_code[k]=1;shadow_sa[k]=48;shadow_sb[k]=48;shadow_nf[k]=0;shadow_mask[k]=32'hffffffff;shadow_imm[k]=0;
 out[k]=0;last_a[k]=0;last_b[k]=0;a[k]=0;b[k]=0;candidate[k]=0;p_a2[k]=0;p_b2[k]=0;p_a3[k]=0;p_b3[k]=0;p_prior1[k]=0;p_prior2[k]=0;p_prior3[k]=0;
 end
 for(integer k=0;k<64;k=k+1)begin ctx_out[k]=0;ctx_last_a[k]=0;ctx_last_b[k]=0;end
 for(integer k=0;k<4;k=k+1)begin ctx_valid[k]=0;ctx_epoch[k]=0;ctx_next_epoch[k]=1;end
 for(integer k=0;k<32;k=k+1)begin window[k]=0;shadow_window[k]=0;held[k]=0;end
 end
 always@(posedge clk)begin
 done<=0;
 if((state>=LOAD&&state<=COMMIT_TICK)||state==9||state==10||state==PIPE)cycles<=cycles+1;
 case(state)
 IDLE:if(valid)begin op_q<=op;flags_q<=flags;args_q<=args;state<=11;end
 11:begin
  legal_q<=legal;start_q_hit<=prefetch_hit;start_reuse<=reuse_start;
  command_node_sel<=16'b1<<args_q[3:0];command_bank_sel<=32'b1<<args_q[4:0];
  command_context_node_sel<=64'b1<<{args_q[1:0],args_q[11:8]};command_context_sel<=4'b1<<args_q[1:0];
  state<=DISPATCH;
 end
 DISPATCH:begin
  if(!legal_q)begin status<=2;done<=1;state<=IDLE;end
  else begin status<=0;
   case(op_q)
   0:begin done<=1;state<=IDLE;end
   1:begin
    clear_contexts;
    prefetch_pending<=0;prefetch_mode<=0;prefetch_valid<=0;source_from_q<=0;prefetch_offset<=0;next_offset<=0;epoch<=0;generation<=0;active<=0;memory_valid<=0;quiescent<=0;source_reused<=0;temporal<=0;enabled_count<=0;bulk_ticks<=0;source_skips<=0;published<=0;stalls<=0;read_value<=0;ticks<=0;evaluations<=0;suppressed<=0;cycles<=0;cache_valid<=0;semantic<=0;execute<=0;
    context_sources<=0;wr<=0;rd<=0;count<=0;popped<=0;remaining<=0;clear_row<=0;row_offset<=0;
    for(i=0;i<16;i=i+1)begin
     route_a[i]<=50'b1<<48;route_b[i]<=50'b1<<48;route_low_a[i]<=8'b1;route_low_b[i]<=8'b1;route_high_a[i]<=7'b1000000;route_high_b[i]<=7'b1000000;
     code[i]<=1;sa[i]<=48;sb[i]<=48;nf[i]<=0;mask[i]<=32'hffffffff;imm[i]<=0;
     shadow_code[i]<=1;shadow_sa[i]<=48;shadow_sb[i]<=48;shadow_nf[i]<=0;shadow_mask[i]<=32'hffffffff;shadow_imm[i]<=0;
     out[i]<=0;last_a[i]<=0;last_b[i]<=0;a[i]<=0;b[i]<=0;candidate[i]<=0;
    end
    for(i=0;i<32;i=i+1)begin window[i]<=0;shadow_window[i]<=0;held[i]<=0;end
    state<=CLEAR;
   end
   2:begin
    for(i=0;i<16;i=i+1)if(command_node_sel[i])begin
     shadow_code[i]<=args_q[15:8];shadow_sa[i]<=args_q[23:16];shadow_sb[i]<=args_q[31:24];shadow_nf[i]<=args_q[39:32];shadow_mask[i]<=args_q[71:40];shadow_imm[i]<=args_q[103:72];
    end
    done<=1;state<=IDLE;
   end
   3:begin for(i=0;i<32;i=i+1)if(command_bank_sel[i])shadow_window[i]<=args_q[18:8];done<=1;state<=IDLE;end
   4:begin
    for(i=0;i<16;i=i+1)begin route_a[i]<=50'b1<<shadow_sa[i];route_b[i]<=50'b1<<shadow_sb[i];route_low_a[i]<=8'b1<<shadow_sa[i][2:0];route_low_b[i]<=8'b1<<shadow_sb[i][2:0];route_high_a[i]<=7'b1<<shadow_sa[i][5:3];route_high_b[i]<=7'b1<<shadow_sb[i][5:3];code[i]<=shadow_code[i];sa[i]<=shadow_sa[i];sb[i]<=shadow_sb[i];nf[i]<=shadow_nf[i];mask[i]<=shadow_mask[i];imm[i]<=shadow_imm[i];end
    for(i=0;i<32;i=i+1)window[i]<=shadow_window[i];
    for(i=0;i<4;i=i+1)ctx_valid[i]<=0;
    generation<=generation+1;active<=shadow_active;temporal<=shadow_temporal;enabled_count<=shadow_enabled_count;prefetch_valid<=0;memory_valid<=0;quiescent<=0;cache_valid<=0;done<=1;state<=IDLE;
   end
   5:begin prefetch_valid<=0;memory_valid<=0;quiescent<=0;done<=1;state<=IDLE;end
   6:begin prefetch_valid<=0;state<=READ_WAIT;end
   7:begin
    context_sources<=0;
    if(count==16&&!flags_q[1])begin stalls<=stalls+1;status<=5;done<=1;state<=IDLE;end
    else begin prefetch_pending<=0;prefetch_mode<=PREFETCH&&!flags_q[4]&&!flags_q[2]&&!flags_q[3]&&args_q[26:16]!=0&&active!=0;next_offset<=args_q[82:72]+args_q[26:16];remaining<=args_q[15:0];step<=args_q[26:16];row_offset<=args_q[82:72];seed<=args_q[63:32];shift<=args_q[67:64];source_reused<=start_reuse;source_from_q<=start_q_hit;state<=start_reuse?EVAL:LOAD;end
   end
   8:begin
    if(count==0)status<=6;
    else begin popped<=fifo[rd];rd<=rd+1;count<=count-1;end
    done<=1;state<=IDLE;
   end
   9:begin read_value<=selected_node_value;done<=1;state<=IDLE;end
   10,11:begin
    context_sources<=1;
    if(count==16&&!flags_q[1])begin stalls<=stalls+1;status<=5;done<=1;state<=IDLE;end
    else begin
     remaining<=args_q[15:0];p_left<=args_q[15:0];step<=args_q[26:16];row_offset<=args_q[42:32];p_next<=args_q[49:48];p_valid<=0;p_gap<=0;
     prefetch_valid<=0;quiescent<=0;state<=PIPE;
    end
   end
   12:begin read_value<=selected_context_value;last_context<=args_q[1:0];done<=1;state<=IDLE;end
   13:begin read_value<=selected_context_epoch;last_context<=args_q[1:0];done<=1;state<=IDLE;end
   15:begin fill_word<=args_q[15:0];fill_stride<=args_q[31:16];clear_row<=0;memory_valid<=0;prefetch_valid<=0;quiescent<=0;state<=FILL;end
   14:begin
    if(count!=0)status<=3;
    else begin clear_contexts;generation<=generation+1;cache_valid<=0;memory_valid<=0;prefetch_valid<=0;quiescent<=0;end
    done<=1;state<=IDLE;
   end
   endcase
  end
 end
 CLEAR:if(clear_row==2047)begin clear_row<=0;done<=1;state<=IDLE;end else clear_row<=clear_row+1;
 FILL:begin
  fill_word<=fill_word+fill_stride;
  if(clear_row==2047)begin clear_row<=0;done<=1;state<=IDLE;end else clear_row<=clear_row+1;
 end
 LOAD:begin
  // BRAM data arrive after this edge. Synthetic modes are explicit diagnostic sources.
  quiescent<=0;source_reused<=0;source_from_q<=0;prefetch_valid<=0;state<=CAPTURE;
 end
 CAPTURE:begin
  if(flags_q[2]||flags_q[3])memory_valid<=0;else begin memory_valid<=1;memory_offset<=row_offset;end
  for(i=0;i<32;i=i+1)begin
   if(flags_q[2])held[i]<=seed+i*257+((epoch+1)>>shift);
   else if(flags_q[3])begin if(((epoch+1)&31)==i)held[i]<=seed+i*257+((epoch+1)>>shift);end
   else if(active[i])held[i]<=memory_q[i];
  end
  state<=EVAL;
 end
 EVAL:begin
  prefetch_pending<=prefetch_issue;prefetch_valid<=prefetch_issue;
  if(prefetch_issue)prefetch_offset<=next_offset;
  if(source_from_q)begin
   for(i=0;i<32;i=i+1)if(active[i])held[i]<=memory_q[i];
   memory_valid<=1;memory_offset<=row_offset;
  end
  if(bulk_ok)begin
   ticks<=ticks+remaining;epoch<=epoch+remaining;suppressed<=suppressed+(enabled_count*remaining);
   bulk_ticks<=bulk_ticks+remaining;source_skips<=source_skips+remaining;
   semantic<=0;execute<=0;remaining<=0;done<=1;state<=IDLE;
  end else begin
   if(source_reused)source_skips<=source_skips+1;
   for(i=0;i<16;i=i+1)begin
    a[i]<=routed_a[i];
    b[i]<=routed_b[i];
   end
   state<=10;
  end
 end
 10:begin
  for(i=0;i<16;i=i+1)begin
   p_a2[i]<=a[i];p_b2[i]<=b[i];p_prior2[i]<=out[i];
   uses_b=code[i]!=1&&code[i]!=11&&code[i]!=12&&code[i]!=15;
   dirty=!cache_valid[i]||nf[i][2]||a[i]!=last_a[i]||(uses_b&&b[i]!=last_b[i]);
   semantic[i]<=nf[i][0]&&dirty;execute[i]<=nf[i][0]&&(dirty||flags_q[0]);
  end
  state<=9;
 end 9:begin
  if(!flags_q[4]&&execute==0)complete_tick(1);
  else begin
  for(i=0;i<16;i=i+1)if(execute[i])candidate[i]<=(code[i]==12&&!semantic[i])?p_prior2[i]:alu_result[i];
  state<=COMMIT_TICK;
  end
 end
 COMMIT_TICK:complete_tick(0);
 PIPE:begin
  p_valid<={p_valid[2:0],p_issue};
  if(p_gap!=0)p_gap<=p_gap-1;
  if(p_issue)begin
   p_c0<=p_next;p_next<=p_next+1;p_left<=p_left-1;row_offset<=row_offset+step;
   if(op_q==11)p_gap<=3;
  end
  if(p_valid[0])begin
   p_c1<=p_c0;p_epoch1<=ctx_next_epoch[p_c0];
   for(i=0;i<16;i=i+1)begin
    a[i]<=routed_a[i];
    b[i]<=routed_b[i];
    p_prior1[i]<=source_pool[32+i];
   end
  end
  if(p_valid[1])begin
   p_c2<=p_c1;p_epoch2<=p_epoch1;
   for(i=0;i<16;i=i+1)begin
    uses_b=code[i]!=1&&code[i]!=11&&code[i]!=12&&code[i]!=15;
    dirty=!ctx_valid[p_c1][i]||nf[i][2]||a[i]!=ctx_last_a[{p_c1,i[3:0]}]||(uses_b&&b[i]!=ctx_last_b[{p_c1,i[3:0]}]);
    semantic[i]<=nf[i][0]&&dirty;execute[i]<=nf[i][0]&&(dirty||flags_q[0]);
    p_a2[i]<=a[i];p_b2[i]<=b[i];p_prior2[i]<=p_prior1[i];
   end
  end
  if(p_valid[2])begin
   p_c3<=p_c2;p_epoch3<=p_epoch2;p_execute3<=execute;p_semantic3<=semantic;p_evals<=next_evals;p_skips<=next_skips;
   for(i=0;i<16;i=i+1)begin
    if(execute[i])candidate[i]<=(code[i]==12&&!semantic[i])?p_prior2[i]:alu_result[i];
    p_a3[i]<=p_a2[i];p_b3[i]<=p_b2[i];p_prior3[i]<=p_prior2[i];
   end
  end
  if(p_valid[3])begin
   for(i=0;i<16;i=i+1)begin
    if(p_execute3[i])ctx_out[{p_c3,i[3:0]}]<=candidate[i];
    if(nf[i][0])begin ctx_last_a[{p_c3,i[3:0]}]<=p_a3[i];ctx_last_b[{p_c3,i[3:0]}]<=p_b3[i];ctx_valid[p_c3][i]<=1;end
   end
   ctx_epoch[p_c3]<=p_epoch3;ctx_next_epoch[p_c3]<=p_epoch3+32'd1;ticks<=ticks+1;epoch<=epoch+1;remaining<=remaining-1;evaluations<=evaluations+p_evals;suppressed<=suppressed+p_skips;
   if(p_emit!=0)begin
    published<=published+1;
    if(!flags_q[1])begin fifo[wr]<={1'b0,p_c3,p_values,generation,p_epoch3,p_emit};wr<=wr+1;count<=count+1;end
   end
   if(remaining==1)begin done<=1;state<=IDLE;end
   else if(!flags_q[1]&&count==15&&p_emit!=0&&p_valid[2:0]==0&&!p_issue)begin stalls<=stalls+1;status<=5;done<=1;state<=IDLE;end
  end
 end
 READ_WAIT:state<=READ_DONE;
 READ_DONE:begin read_value<={16'd0,selected_memory_value};done<=1;state<=IDLE;end
 endcase
 end
endmodule