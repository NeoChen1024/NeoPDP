// Properties of the registers of the devices (rtl/common/unibus/unibus_cells.sv), for
// unibus_cells.sby. The processor and the PS are free inputs, with the rules below. The module has
// 8 words and a queue of 4 accesses here: no part of it depends on these numbers.
module unibus_cells_formal (
    input logic clk,
    input logic reset
);
  localparam int AT = 3, POSTS = 4, WIDTH = 18;
  (* anyseq *) logic halted, valid, write, set, posted_next;
  (* anyseq *) logic [AT-1:0] at, set_at;
  (* anyseq *) logic [WIDTH-1:0] data;
  (* anyseq *) logic [15:0] set_word;
  (* anyseq *) logic [1:0] bytes;
  (* anyseq *) logic [3:0] set_marks;
  logic done, error, stop, posted, posted_more;
  logic [15:0] word;
  logic [WIDTH-1:0] posted_word;
  logic [AT-1:0] posted_at;
  logic [1:0] posted_bytes;
  logic [1:0] f_state, f_first, f_next, f_place;
  logic f_had_read, f_puts;
  logic [2:0] f_count;
  logic [19:0] f_read, f_cell;
  logic [AT-1:0] f_k;
  logic [AT+WIDTH+1:0] f_post;
  unibus_cells #(.PLACES(1 << AT), .WIDTH(WIDTH), .POSTS(POSTS)) dut (.*);

  logic init = 1'b1;
  always_ff @(posedge clk) init <= 1'b0;
  always_comb if (init) assume (reset);

  // ------------------------------------------------- the rules of the others
  logic [1:0] age;  // the clocks since the start of the access
  always_ff @(posedge clk) age <= reset || !valid || done ? 2'd0 : age + 2'd1;
  always_comb
    if (!reset) begin
      // The processor has no access between two runs, and the PS writes only then.
      assume (!(halted && valid));
      if (set) assume (halted);
      if (posted_next) assume (posted);
      if (valid && write) assume (bytes != 2'b00);
    end
  always_ff @(posedge clk)
    if (!init && !reset && !$past(reset) && $past(valid && !done))
      assume (valid && $stable(write) && $stable(at) && $stable(data) && $stable(bytes));

  // ------------------------------------------------- one word, as it must be
  (* anyconst *) logic [AT-1:0] k;
  assign f_k = k;
  logic known;
  logic [3:0] marks;
  logic [15:0] content;
  logic reads, posts, read_stops, post_stops;
  assign {post_stops, read_stops, posts, reads} = marks;
  always_ff @(posedge clk)
    if (reset) known <= 1'b0;
    else if (set && set_at == k) {known, marks, content} <= {1'b1, set_marks, set_word};
    else if (done && !error && write && at == k && reads && !post_stops)
      for (int b = 0; b < 2; b++) if (bytes[b]) content[8*b+:8] <= data[8*b+:8];
  // The number of the accesses in the queue, and a read with an effect in this run.
  logic [2:0] count;
  logic had_read;
  logic full, good;  // `good`: the access of this clock has its marks
  assign full = count == 3'(POSTS);
  assign good = write ? posts && !full : reads && !had_read && !(read_stops && full);
  logic ours;
  assign ours = known && valid && at == k;
  always_ff @(posedge clk)
    if (!init && !reset && !$past(reset)) begin
      // Each access has its answer two clocks after its start, one time.
      assert (done == (age == 2'd2));
      if (stop) assert (age == 2'd1);
      if ($past(ours && age == 2'd1)) begin
        assert (error == !$past(good));
        if (!error && !write) assert (word == content);
        // The stop comes before the answer, so the processor has it in time.
        assert ($past(stop) == $past(good && (write ? post_stops : read_stops)));
      end
    end
  always_ff @(posedge clk)
    if (reset || halted) had_read <= 1'b0;
    else if (stop && !write) had_read <= 1'b1;
  always_ff @(posedge clk)
    if (!init && !reset && !$past(reset)) begin
      // After a read with an effect, no read of the run gets a word.
      if (done && !write && $past(had_read)) assert (error);
      if (done && !write && $past(had_read)) assert (!$past(stop));
      // An error leaves nothing behind.
      if (done && error) assert (!$past(stop) && !$past(f_puts));
    end

  // ------------------------------------------------- the queue
  // One access of the processor, any one, must leave the queue complete and in its place.
  (* anyseq *) logic pick;
  logic [2:0] ahead;  // the accesses before the picked one
  logic picked;
  logic [AT-1:0] p_at;
  logic [WIDTH-1:0] p_data;
  logic [1:0] p_bytes;
  logic [2:0] count_next;
  assign count_next = count - 3'(posted_next) + 3'(f_puts);
  assign f_place = f_first + ahead[1:0];
  always_ff @(posedge clk)
    if (reset) {count, picked} <= '0;
    else begin
      count <= count_next;
      if (pick && !picked && f_puts) begin
        picked <= 1'b1;
        ahead <= count - 3'(posted_next);
        {p_at, p_data, p_bytes} <= {at, data, write ? bytes : 2'b00};
      end else if (picked && posted_next) begin
        if (ahead == 3'd0) picked <= 1'b0;
        else ahead <= ahead - 3'd1;
      end
    end
  always_comb
    if (!init && !reset) begin
      assert (count <= 3'(POSTS));
      assert (posted == (count != 3'd0));
      assert (posted_more == (count > 3'd1));
      assert (f_count == count);
      if (picked) begin
        assert (ahead < count);
        assert (f_post == {p_at, p_data, p_bytes});
      end
      if (picked && ahead == 3'd0) assert (posted_at == p_at && posted_bytes == p_bytes && (p_bytes == 2'b00 || posted_word == p_data));
      // An access with a stop is in the queue, and so is each good write. Nothing else is there: only
      // one read in a run, and never one without an effect.
      if (stop) assert (f_puts);
      if (f_puts) assert (age == 2'd1 && (write || stop && !had_read));
      if (ours && age == 2'd1) assert (f_puts == (good && (write || read_stops)));
      assert (f_next == f_first + count[1:0]);
      assert (f_had_read == had_read);
      assert (f_state == age);
    end
  // What the memory of the module has for the word.
  always_comb
    if (!init && !reset && known && !(ours && age == 2'd2 && !error && write && reads && !post_stops)) begin
      assert (f_cell == {marks, content});
    end
  always_ff @(posedge clk)
    if (!init && !reset && !$past(reset) && ours && age == 2'd1)
      assert (f_read == {marks, content});

  always_ff @(posedge clk)
    if (!reset) begin
      cover (picked && ahead == 3'd0 && posted_next && p_bytes == 2'b00 && $past(posted_next, 2));
      cover ($past(full) && done && error && ours && write && posts);
      cover ($past(full && !had_read) && done && error && ours && !write && reads && read_stops);
      cover (f_puts && posted_next);
      cover (ours && age == 2'd2 && !error && write && reads && post_stops);
      cover (had_read && done && !error && write);
      cover (had_read && done && error && !write && ours && reads);
    end
endmodule
