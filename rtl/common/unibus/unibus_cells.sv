// The registers of the devices on a Unibus, for the accesses that have no effect
// (docs/pdp11/core.md, "The registers of the devices"). The logic knows no device: the PS
// writes the word of each register, with two marks. An access that the marks do not permit
// waits for the PS.
module unibus_cells #(
    parameter int PLACES = 4096,  // the words of the I/O page
    parameter int POSTS  = 16     // the writes that can wait for the PS
) (
    input  logic                      clk,
    input  logic                      reset,
    // An access of the processor. `valid` stays until `done`, or until the PS did the access.
    input  logic                      valid,
    input  logic                      write,
    input  logic [$clog2(PLACES)-1:0] at,
    input  logic [15:0]               data,
    input  logic [1:0]                bytes,
    input  logic                      ask,           // the PS must do this write, with any mark
    output logic                      done,          // for one clock
    output logic [15:0]               word,
    output logic                      asks,          // the PS must do the access
    // The PS writes a word. Bit 0 of the marks: a read takes this word. Bit 1: a write goes to
    // the queue. With both, a write also changes the word.
    input  logic                      set,
    input  logic [$clog2(PLACES)-1:0] set_at,
    input  logic [1:0]                set_marks,
    input  logic [15:0]               set_word,
    // The oldest write in the queue.
    output logic                      posted,
    output logic                      posted_more,  // another one is after it
    output logic [$clog2(PLACES)-1:0] posted_at,
    output logic [15:0]               posted_word,
    output logic [1:0]                posted_bytes,
    input  logic                      posted_next
);
  localparam int AT = $clog2(PLACES);
  localparam int POST = $clog2(POSTS);
  typedef enum logic [1:0] {
    IDLE,
    LOOK,  // the word is there
    DONE,
    ASKS
  } state_e;
  state_e state;

  // Each half of a word has one of the marks.
  (* ram_style = "block" *) logic [8:0] low[PLACES], high[PLACES];
  logic [8:0] low_q, high_q;
  logic [1:0] marks, put;
  logic [AT-1:0] put_at;
  logic [15:0] put_word;
  assign marks = {high_q[8], low_q[8]};
  logic changes;  // a write of the processor to a word with both marks
  assign put = set ? 2'b11 : changes ? bytes : 2'b00;
  assign put_at = set ? set_at : at;
  assign put_word = set ? set_word : data;
  always_ff @(posedge clk) begin
    if (put[0]) low[put_at] <= {!set || set_marks[0], put_word[7:0]};
    if (put[1]) high[put_at] <= {!set || set_marks[1], put_word[15:8]};
    low_q <= low[at];
    high_q <= high[at];
  end

  typedef struct packed {
    logic [AT-1:0] at;
    logic [15:0]   word;
    logic [1:0]    bytes;
  } post_t;
  (* ram_style = "distributed" *) logic [$bits(post_t)-1:0] posts[POSTS];
  logic [POST-1:0] first, next;
  logic [POST:0] count;
  logic full, posts_it;
  assign full = count[POST];
  assign posts_it = state == LOOK && write && marks[1] && !full && !ask;
  assign changes = posts_it && marks[0];
  assign posted = count != '0;
  assign posted_more = count > (POST + 1)'(1);
  assign {posted_at, posted_word, posted_bytes} = posts[first];

  assign done = state == DONE;
  assign asks = state == ASKS && valid;
  always_ff @(posedge clk) begin
    unique case (state)
      IDLE: if (valid) state <= LOOK;
      LOOK: state <= posts_it || !write && marks[0] ? DONE : ASKS;
      DONE: state <= IDLE;
      default: if (!valid) state <= IDLE;
    endcase
    if (state == LOOK) word <= {high_q[7:0], low_q[7:0]};
    if (posts_it) begin
      posts[next] <= {at, data, bytes};
      next <= next + 1'b1;
    end
    if (posted_next) first <= first + 1'b1;
    count <= count + (POST + 1)'(posts_it) - (POST + 1)'(posted_next);
    if (reset) begin
      state <= IDLE;
      {first, next, count} <= '0;
    end
  end
endmodule
