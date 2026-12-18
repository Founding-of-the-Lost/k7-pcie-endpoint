// Transport reset: asynchronous assertion, three-edge synchronous release.
// Retained engine state is intentionally outside this reset domain.
module mcpu_reset_sync(input clk,input reset_n,output reset);
 (* ASYNC_REG="TRUE", SHREG_EXTRACT="NO" *) reg [2:0] release_pipe=3'b111;
 always @(posedge clk or negedge reset_n)
  if(!reset_n)release_pipe<=3'b111;
  else release_pipe<={release_pipe[1:0],1'b0};
 assign reset=release_pipe[2];
endmodule
