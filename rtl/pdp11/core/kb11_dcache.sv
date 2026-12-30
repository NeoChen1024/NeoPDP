// The data cache: two ways with lines of 16 words, and the line that comes from the memory. Each store
// goes to the memory, and here if its line is here.
//
// A read gives its word one clock later. In that clock, the core knows if it needs a line (`miss`).
// Only one line comes at a time.
module kb11_dcache
  import kb11_pkg::*;
#(
    parameter int SET_BITS = 10
) (
    input  logic                clk,
    input  logic                reset,
    // A line goes away: all of them after a reset, or one that the PS changed.
    input  logic                clearing,
    input  logic [SET_BITS-1:0] clear_at,
    input  logic                forget,
    input  logic [21:5]         forget_at,
    // The read: the address, and one clock later the same address again with the word.
    input  logic [21:1]         next_at,
    input  logic [21:1]         at,
    output logic                hit,
    output logic [15:0]         word,
    // The store that goes to the memory. `put_idle`: none does. `put_next_at` is the store after it.
    input  logic                put_idle,
    input  logic                put,
    input  logic [21:1]         put_at,
    input  logic [15:0]         put_word,
    input  logic [1:0]          put_bytes,
    input  logic [21:5]         put_next_at,
    // The read of this clock needs a line. `may_ask`: the stores before it are in the memory, and nothing
    // else has the port or the register for the answer.
    input  logic                miss,
    input  logic                may_ask,
    input  logic                flush,
    output logic                idle,
    output logic                waits,       // it did not ask yet
    output logic                begins,      // no word is here yet, but the line is on its way
    output logic                has_line,    // no word is on its way
    output logic [21:5]         line_at,
    output logic                line_ready,  // the reads that need a line can look again
    output logic                answer,      // the word for the read of the miss is here
    output logic [15:0]         answer_word,
    // The memory.
    output logic                ask,
    input  logic                ask_ready,
    output logic                receives,
    input  logic                data_valid,
    input  logic [63:0]         data
);
  localparam int TOP = 4 + SET_BITS;  // the highest bit of an address that selects a set
  (* ram_style = "block" *) logic [15:0] way0[16<<SET_BITS];
  (* ram_style = "block" *) logic [15:0] way1[16<<SET_BITS];
  typedef struct packed {
    logic            valid;
    logic [21:TOP+1] tag;
  } line_t;
  (* ram_style = "block" *) logic [$bits(line_t)-1:0] tags0[1<<SET_BITS];
  (* ram_style = "block" *) logic [$bits(line_t)-1:0] tags1[1<<SET_BITS];

  typedef enum logic [2:0] {M_NO, M_WAIT, M_ASK, M_DATA, M_WRITE, M_END} state_e;
  state_e state;
  logic way;                 // the line goes into this way
  logic [1:0] come;          // the words of 64 bits that came
  logic [3:0] step;          // the word that goes into the cache
  logic [4:1] want;          // the word for the read of the miss
  logic alive;               // that read still needs it
  logic [63:0] line[4];
  (* ram_style = "distributed" *) logic last_way[1<<SET_BITS];
  assign idle = state == M_NO;
  assign waits = state == M_WAIT;
  assign begins = state == M_DATA && come == '0;
  assign has_line = state inside {M_NO, M_WRITE, M_END};
  assign ask = state == M_ASK;
  assign receives = state == M_DATA;

  // The first port of the arrays: the reads.
  logic [15:0] word0, word1;
  line_t tag0, tag1;
  logic hit0, hit1, in_line;
  always_ff @(posedge clk) begin
    word0 <= way0[next_at[TOP:1]];
    word1 <= way1[next_at[TOP:1]];
    tag0 <= tags0[next_at[TOP:5]];
    tag1 <= tags1[next_at[TOP:5]];
  end
  assign hit0 = tag0 == {1'b1, at[21:TOP+1]};
  assign hit1 = tag1 == {1'b1, at[21:TOP+1]};
  // The reads can take the words of a complete line before these are in the cache. Those of another line
  // look again at the end, when the next miss can start.
  assign line_ready = state == M_WRITE && step == '0 || state == M_END;
  assign in_line = state inside {M_WRITE, M_END} && line_at == at[21:5];
  assign hit = hit0 || hit1 || in_line;
  assign word = in_line ? line[at[4:3]][16*at[2:1]+:16] : hit1 ? word1 : word0;

  // The second port: the stores, and the line that comes.
  line_t put_tag0, put_tag1;
  logic [TOP:1] port_at;
  logic [15:0] port_word;
  logic [1:0] port_write0, port_write1;
  logic [SET_BITS-1:0] port_tag_at;
  logic port_tag0, port_tag1;
  line_t port_tag;
  always_comb begin
    port_at = put_at[TOP:1];
    port_word = put_word;
    port_write0 = put && put_tag0 == {1'b1, put_at[21:TOP+1]} ? put_bytes : 2'b00;
    port_write1 = put && put_tag1 == {1'b1, put_at[21:TOP+1]} ? put_bytes : 2'b00;
    port_tag_at = put ? put_next_at[TOP:5] : put_at[TOP:5];
    {port_tag0, port_tag1} = '0;
    port_tag = '0;
    if (state == M_WRITE && put_idle) begin
      port_at = {line_at[TOP:5], step};
      port_word = line[step[3:2]][16*step[1:0]+:16];
      port_write0 = {2{!way}};
      port_write1 = {2{way}};
    end
    // The old line goes away before the new words come.
    if (state == M_ASK || state == M_WRITE && put_idle && step == '1) begin
      port_tag_at = line_at[TOP:5];
      port_tag0 = !way;
      port_tag1 = way;
      if (state == M_WRITE) port_tag = {1'b1, line_at[21:TOP+1]};
    end
    if (forget || clearing) begin
      port_tag_at = clearing ? clear_at : forget_at[TOP:5];
      {port_tag0, port_tag1} = '1;
      port_tag = '0;
    end
  end
  // A block RAM with a write of single bytes: one process for each.
  always_ff @(posedge clk)
    for (int h = 0; h < 2; h++) if (port_write0[h]) way0[port_at][8*h+:8] <= port_word[8*h+:8];
  always_ff @(posedge clk)
    for (int h = 0; h < 2; h++) if (port_write1[h]) way1[port_at][8*h+:8] <= port_word[8*h+:8];
  always_ff @(posedge clk) begin
    if (port_tag0) tags0[port_tag_at] <= port_tag;
    else put_tag0 <= tags0[port_tag_at];
    if (port_tag1) tags1[port_tag_at] <= port_tag;
    else put_tag1 <= tags1[port_tag_at];
  end

  // The line.
  assign answer = state == M_DATA && data_valid && come == want[4:3] && alive && !flush;
  assign answer_word = data[16*want[2:1]+:16];
  always_ff @(posedge clk) begin
    unique case (state)
      M_NO:
      if (miss) begin
        state <= M_WAIT;
        line_at <= at[21:5];
        want <= at[4:1];
        alive <= 1'b1;
      end
      M_WAIT:
      if (put_idle && may_ask) begin
        state <= M_ASK;
        way <= !last_way[line_at[TOP:5]];
        come <= '0;
      end
      M_ASK: if (ask_ready) state <= M_DATA;
      M_DATA:
      if (data_valid) begin
        line[come] <= data;
        come <= come + 2'd1;
        step <= '0;
        if (come == 2'd3) state <= M_WRITE;
      end
      M_WRITE:
      if (put_idle) begin
        step <= step + 4'd1;
        if (step == '1) state <= M_END;
      end
      default: begin
        last_way[line_at[TOP:5]] <= way;
        state <= M_NO;
      end
    endcase
    if (flush) alive <= 1'b0;
    if (reset) begin
      state <= M_NO;
      alive <= 1'b0;
    end
  end
endmodule
