// The registers of the devices on a Unibus, as the processor sees them during a run
// (docs/pdp11/core.md, "The registers of the devices"). The logic knows no device: the PS
// writes the word of each register, with marks. An access always has its answer after two
// clocks. Without a mark for it, this is an error: the processor stops before the instruction.
module unibus_cells #(
    parameter int PLACES = 4096,  // the registers
    parameter int WIDTH  = 16,    // the bits of a write: a cell has the 16 bits on the right
    parameter int POSTS  = 16     // the accesses that can wait for the PS
) (
    input  logic                      clk,
    input  logic                      reset,
    input  logic                      halted,        // between two runs
    // An access of the processor. `valid` stays until `done`.
    input  logic                      valid,
    input  logic                      write,
    input  logic [$clog2(PLACES)-1:0] at,
    input  logic [WIDTH-1:0]          data,
    input  logic [1:0]                bytes,
    output logic                      done,          // for one clock
    output logic                      error,
    output logic [15:0]               word,
    output logic                      stop,          // for one clock, before `done`: the instruction is the last one
    // The PS writes a word, while `halted`. The marks: a read takes this word; a write goes to
    // the queue, and with the first mark also changes the word; the read, or the write, is the
    // last access before the PS does the work of the device.
    input  logic                      set,
    input  logic [$clog2(PLACES)-1:0] set_at,
    input  logic [3:0]                set_marks,
    input  logic [15:0]               set_word,
    // The oldest access in the queue. It is a read if `posted_bytes` is 0.
    output logic                      posted,
    output logic                      posted_more,   // another one is after it
    output logic [$clog2(PLACES)-1:0] posted_at,
    output logic [WIDTH-1:0]          posted_word,
    output logic [1:0]                posted_bytes,
    input  logic                      posted_next
`ifdef FORMAL
    ,
    // For the invariants of tb/common/unibus/unibus_cells_formal.sv: the state, a word, and a place in the queue.
    output logic [1:0]                f_state,
    output logic                      f_had_read,
    output logic                      f_puts,
    output logic [$clog2(POSTS)-1:0]  f_first,
    output logic [$clog2(POSTS)-1:0]  f_next,
    output logic [$clog2(POSTS):0]    f_count,
    output logic [19:0]               f_read,
    input  logic [$clog2(PLACES)-1:0] f_k,
    output logic [19:0]               f_cell,
    input  logic [$clog2(POSTS)-1:0]  f_place,
    output logic [$clog2(PLACES)+WIDTH+1:0] f_post
`endif
);
  localparam int AT = $clog2(PLACES);
  localparam int POST = $clog2(POSTS);
  localparam logic [POST:0] ONE = 1;
  typedef enum logic [1:0] {
    IDLE,
    LOOK,  // the word is there
    DONE
  } state_e;
  state_e state;

  // Each half of a word has one of the first two marks.
  (* ram_style = "block" *) logic [8:0] low[PLACES], high[PLACES];
  (* ram_style = "block" *) logic [1:0] stops[PLACES];
  logic [8:0] low_q, high_q;
  logic [1:0] stops_q, put;
  logic [AT-1:0] put_at;
  logic [15:0] put_word;
  logic reads, posts, read_stops, post_stops;
  assign {posts, reads} = {high_q[8], low_q[8]};
  assign {post_stops, read_stops} = stops_q;
  logic changes;  // a write of the processor that also changes the word
  assign put = set ? 2'b11 : changes ? bytes : 2'b00;
  assign put_at = set ? set_at : at;
  assign put_word = set ? set_word : data[15:0];
  always_ff @(posedge clk) begin
    if (put[0]) low[put_at] <= {!set || set_marks[0], put_word[7:0]};
    if (put[1]) high[put_at] <= {!set || set_marks[1], put_word[15:8]};
    if (set) stops[set_at] <= set_marks[3:2];
    low_q <= low[at];
    high_q <= high[at];
    stops_q <= stops[at];
  end

  // The place, the word and the bytes of each access.
  (* ram_style = "distributed" *) logic [AT+WIDTH+1:0] posts_q[POSTS];
  logic [POST-1:0] first, next;
  logic [POST:0] count;
  logic full, good, puts;
  // A read with an effect was before in this run. Its device works only after the instruction, so the
  // words here can be old for another read of the same instruction. That one is an error, and then the
  // PS drops the first read: it is in the queue, but its instruction did not end.
  logic had_read;
  assign full = count[POST];
  assign good = write ? posts && !full : reads && !had_read && !(read_stops && full);
  assign puts = state == LOOK && good && (write || read_stops);
  assign stop = state == LOOK && good && (write ? post_stops : read_stops);
  assign changes = puts && write && reads && !post_stops;
  assign posted = count != '0;
  assign posted_more = count > ONE;
  assign {posted_at, posted_word, posted_bytes} = posts_q[first];

  assign done = state == DONE;
  always_ff @(posedge clk) begin
    unique case (state)
      IDLE: if (valid) state <= LOOK;
      LOOK: state <= DONE;
      default: state <= IDLE;
    endcase
    if (state == LOOK) begin
      word <= {high_q[7:0], low_q[7:0]};
      error <= !good;
    end
    if (puts) begin
      posts_q[next] <= {at, data, write ? bytes : 2'b00};
      next <= next + 1'b1;
    end
    if (posted_next) first <= first + 1'b1;
    count <= count + (puts ? ONE : '0) - (posted_next ? ONE : '0);
    if (stop && !write) had_read <= 1'b1;
    if (reset || halted) had_read <= 1'b0;
    if (reset) begin
      state <= IDLE;
      {first, next, count} <= '0;
    end
  end
`ifdef FORMAL
  assign f_state = state;
  assign f_had_read = had_read;
  assign f_puts = puts;
  assign f_first = first;
  assign f_next = next;
  assign f_count = count;
  assign f_read = {stops_q, high_q[8], low_q[8], high_q[7:0], low_q[7:0]};
  assign f_cell = {stops[f_k], high[f_k][8], low[f_k][8], high[f_k][7:0], low[f_k][7:0]};
  assign f_post = posts_q[f_place];
`endif
endmodule
