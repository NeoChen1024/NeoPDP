// The front end: the next address, the instruction cache, and a buffer of 16 words. It gives
// one instruction in each clock.
//
// The addresses of the fetch are physical, so that the cache needs no translation. The table
// of targets has the virtual and the physical address of a target. The next clock compares
// the physical one with the page register, because this register can change.
//
// A line comes into the cache only while no instruction is in the core (`idle`). So the
// cache has the line of each instruction in the core, and a store finds there if it changes
// one of them.
module kb11_fetch
  import kb11_pkg::*;
#(
    parameter int SET_BITS = 9  // the sets of the cache. Fewer are for tests
) (
    input  logic        clk,
    input  logic        reset,
    // Start at an address. `plain`: without the table of targets.
    input  logic        go,
    input  logic [15:0] go_pc,
    input  logic        go_plain,
    input  logic        hold,       // no new start yet
    input  logic        halt,       // no fetch at all
    output logic        busy,       // the clear of the tags, or a line comes
    input  logic        idle,       // no instruction is after the buffer, and no store waits
    // The pages of the current mode.
    input  logic [2:0]  map,
    input  logic        wide,       // 22 bits, else 18
    output logic [5:0]  page_at[4],
    input  page_t       page[4],
    input  logic [15:0] memory_top,  // in units of 64 bytes
    // The instruction in the buffer.
    output logic        valid,
    output logic [15:0] word[3],
    output logic [1:0]  words,
    output logic [15:0] pc,
    output logic [15:0] follow,     // the address after it
    output logic [15:0] guess,      // the next address of the front end
    output logic [1:0]  counter,
    output logic        error,      // the PS finds out why
    input  logic        take,
    // The branches that ended.
    input  logic        learn,
    input  logic [15:0] learn_pc,   // of the last word
    input  logic        learn_condition,
    input  logic        learn_taken,
    input  logic        learn_new,   // the table of targets did not have it
    input  logic [1:0]  learn_counter,
    input  logic [15:0] learn_target,
    // A store looks for its line, and removes it.
    input  logic [21:5] look_at,
    output logic        look_hit,
    input  logic        remove,
    input  logic [21:5] remove_at,
    // The memory: 4 words of 64 bits.
    output logic        read,
    output logic [21:5] read_at,
    input  logic        read_ready,
    input  logic        data_valid,
    input  logic [63:0] data
);
  localparam int TOP = 4 + SET_BITS;  // the highest bit of an address that selects a set

  // -------------------------------------------------------------- the start of a fetch
  logic wait_go, plain;
  logic [15:0] go_q;
  // The page of the start, and that of the word in the cache stage.
  assign page_at[0] = {map, go_q[15:13]};
  function automatic logic [21:0] physical(input page_t p, input logic [12:0] va, input logic w);
    physical = {p.base, 6'd0} + 22'(va);
    if (!w) physical[21:18] = '0;
  endfunction
  logic [21:0] go_pa;
  assign go_pa = physical(page[0], go_q[12:0], wide);

  // ------------------------------------------------------- the tables, by physical address
  typedef struct packed {
    logic        valid;
    logic        condition;
    logic [1:0]  at;        // the last word of the branch
    logic [8:0]  tag;
    logic [15:0] target;
    logic [21:6] page;      // the upper bits of its physical address
  } target_t;
  // An array of structures does not become a block RAM.
  (* ram_style = "block" *) logic [$bits(target_t)-1:0] targets[1024];
  (* ram_style = "block" *) logic [1:0] counters0[4096], counters1[4096], counters2[4096], counters3[4096];
  target_t f_target;
  logic [1:0] f_counter[4];
  (* ram_style = "block" *) logic [63:0] way0[4<<SET_BITS];
  (* ram_style = "block" *) logic [63:0] way1[4<<SET_BITS];
  typedef struct packed {
    logic       valid;
    logic [21:TOP+1] tag;
  } line_t;
  (* ram_style = "block" *) line_t tags0[1<<SET_BITS];
  (* ram_style = "block" *) line_t tags1[1<<SET_BITS];
  logic [63:0] f_word0, f_word1;
  line_t f_tag0, f_tag1;

  // ------------------------------------------------------------------- the cache stage F
  logic f_valid;
  logic [15:0] f_pc;
  logic [21:0] f_pa;
  logic f_taken, f_hit0, f_hit1, f_error, f_moved, f_cross;
  logic [21:0] f_check;
  logic stall;
  assign page_at[1] = {map, f_pc[15:13]};
  assign f_check = physical(page[1], f_pc[12:0], wide);
  assign f_moved = f_check[21:6] != f_pa[21:6];
  assign f_error = f_pc[0] || page_error(page[1], f_pc[12:6], 1'b1, 1'b0) ||
      f_check[21:6] >= memory_top || !wide && f_check[17:13] == '1;
  assign f_hit0 = f_tag0 == {1'b1, f_pa[21:TOP+1]};
  assign f_hit1 = f_tag1 == {1'b1, f_pa[21:TOP+1]};
  assign f_taken = !plain && f_target.valid && f_target.tag == f_pa[21:13] &&
      f_target.at >= f_pc[2:1] && (!f_target.condition || f_counter[f_target.at][1]);
  assign f_cross = f_pc[12:3] == '1 && !f_taken;

  // The next read.
  logic start, next_valid;
  logic [15:0] next_pc;
  logic [21:0] next_pa;
  assign start = wait_go && !hold && !stall;
  always_comb begin
    next_valid = 1'b0;
    next_pc = {f_pc[15:3] + 13'd1, 3'd0};
    next_pa = {f_pa[21:3] + 19'd1, 3'd0};
    if (f_taken) begin
      next_pc = f_target.target;
      next_pa = {f_target.page, f_target.target[5:0]};
    end
    if (start) begin
      next_pc = go_q;
      next_pa = go_pa;
    end
    next_valid = start || f_valid && !f_cross;
  end

  // -------------------------------------------------------------- the words of the cache B
  logic b_valid, b_hit, b_error, b_moved, b_taken, b_ready, b_good, room;
  logic [63:0] b_word;
  logic [15:0] b_pc, b_target;
  logic [21:0] b_pa;
  logic [1:0] b_at, b_counter[4];
  assign b_ready = b_valid && !b_moved && (b_hit || b_error);
  assign b_good = b_ready && room;
  assign stall = b_ready && !room;

  // The words from the start address on.
  logic [15:0] b_from[4];
  always_comb begin
    for (int k = 0; k < 4; k++) begin
      logic [1:0] n;
      n = b_pc[2:1] + 2'(k);
      b_from[k] = b_word[16*n+:16];
    end
  end

  // A buffer of 16 words, without gaps.
  typedef struct packed {
    logic        error;
    logic        taken;    // the front end goes to a target after this word
    logic [1:0]  counter;
    logic [1:0]  words;    // of an instruction that starts here
    logic [15:0] word;
  } entry_t;
  entry_t buffer[16];
  logic [3:0] head, tail;
  logic [4:0] count;
  logic [2:0] b_count;
  assign b_count = 3'(b_taken ? b_at : 2'd3) - 3'(b_pc[2:1]) + 3'd1;
  // The targets of the taken branches in the buffer.
  logic [15:0] goals[4];
  logic [1:0] goal_head, goal_tail;
  logic [2:0] goal_count;
  assign room = count <= 5'd12 && goal_count < 3'd4;

  function automatic logic more(input logic [5:0] spec);
    more = spec[5:4] == 2'b11 || spec == 6'o27 || spec == 6'o37;
  endfunction
  function automatic logic [1:0] length(input logic [15:0] w);
    logic two;
    two = w[14:12] != 3'd0 && w[14:12] != 3'd7;
    // The second operand of two; EIS and XOR; the instructions 0003 to 0067, JSR, JMP and
    // those of the previous mode.
    length = 2'd1 + 2'(two && more(w[11:6])) + 2'(more(w[5:0]) &&
        (two || w[15:12] == 4'd7 && w[11:9] <= 3'd4 ||
         w[14:9] == 6'o05 || w[14:8] == 7'o14 || w[15:6] == 10'o0003 || w[15:6] == 10'o0001 ||
         w[15:6] == 10'o0067 || w[14:6] == 9'o065 || w[14:6] == 9'o066 || w[15:9] == 7'o004));
  endfunction

  // ------------------------------------------------------------------- a line for the cache
  typedef enum logic [1:0] {FILL_NO, FILL_WAIT, FILL_ASK, FILL_DATA} fill_e;
  fill_e fill;
  logic [21:5] fill_at;
  logic [1:0] fill_word;
  logic fill_way, fill_end;
  (* ram_style = "distributed" *) logic last_way[1<<SET_BITS];
  assign read = fill == FILL_ASK;
  assign busy = clearing || fill == FILL_ASK || fill == FILL_DATA;
  assign read_at = fill_at;
  assign fill_end = fill == FILL_DATA && data_valid && fill_word == 2'd3;

  // The clear of the tags after a reset.
  logic clearing;
  logic [SET_BITS-1:0] clear_at;

  // The tags have a second port: a store looks for its line, and the writes.
  logic [SET_BITS-1:0] tag_at;
  logic tag_write0, tag_write1;
  line_t tag_new, look0, look1;
  logic [21:TOP+1] look_tag;
  always_comb begin
    tag_at = look_at[TOP:5];
    {tag_write0, tag_write1} = '0;
    tag_new = '0;
    if (clearing) begin
      tag_at = clear_at;
      {tag_write0, tag_write1} = '1;
    end else if (remove) begin
      tag_at = remove_at[TOP:5];
      {tag_write0, tag_write1} = '1;
    end else if (fill_end) begin
      tag_at = fill_at[TOP:5];
      tag_write0 = !fill_way;
      tag_write1 = fill_way;
      tag_new = {1'b1, fill_at[21:TOP+1]};
    end
  end
  assign look_hit = look0 == {1'b1, look_tag} || look1 == {1'b1, look_tag};
  always_ff @(posedge clk) begin
    if (tag_write0) tags0[tag_at] <= tag_new;
    look0 <= tags0[tag_at];
  end
  always_ff @(posedge clk) begin
    if (tag_write1) tags1[tag_at] <= tag_new;
    look1 <= tags1[tag_at];
  end
  always_ff @(posedge clk) look_tag <= look_at[21:TOP+1];

  logic flush;  // the stages F and B
  assign flush = go || b_valid && (b_moved || !b_hit && !b_error);

  always_ff @(posedge clk) begin
    if (!stall) begin
      f_word0 <= way0[next_pa[TOP:3]];
      f_word1 <= way1[next_pa[TOP:3]];
      f_tag0 <= tags0[next_pa[TOP:5]];
      f_tag1 <= tags1[next_pa[TOP:5]];
      f_target <= targets[next_pa[12:3]];
      f_counter[0] <= counters0[next_pa[14:3]];
      f_counter[1] <= counters1[next_pa[14:3]];
      f_counter[2] <= counters2[next_pa[14:3]];
      f_counter[3] <= counters3[next_pa[14:3]];
    end
    if (fill == FILL_DATA && data_valid && !fill_way) way0[{fill_at[TOP:5], fill_word}] <= data;
    if (fill == FILL_DATA && data_valid && fill_way) way1[{fill_at[TOP:5], fill_word}] <= data;
  end

  // The tables learn from the branches that end, in two clocks.
  typedef struct packed {
    logic        valid;
    logic        condition;
    logic        taken;
    logic        fresh;
    logic [1:0]  counter;
    logic [15:0] pc;
    logic [15:0] target;
  } learn_t;
  learn_t l1, l2;
  logic [21:0] l2_pa;
  logic [21:6] l2_page;
  logic [1:0] l2_counter;
  logic [21:0] l1_goal;
  assign page_at[2] = {map, l1.pc[15:13]};
  assign page_at[3] = {map, l1.target[15:13]};
  assign l1_goal = physical(page[3], l1.target[12:0], wide);
  always_comb begin
    l2_counter = l2.counter;
    if (l2.taken && l2.counter != 2'd3) l2_counter = l2.counter + 2'd1;
    if (!l2.taken && l2.counter != 2'd0) l2_counter = l2.counter - 2'd1;
  end
  always_ff @(posedge clk) begin
    l1 <= '{learn, learn_condition, learn_taken, learn_new, learn_counter, learn_pc, learn_target};
    l2 <= l1;
    l2_pa <= physical(page[2], l1.pc[12:0], wide);
    l2_page <= l1_goal[21:6];
    if (l2.valid && l2.condition) begin
      if (l2.pc[2:1] == 2'd0) counters0[l2_pa[14:3]] <= l2_counter;
      if (l2.pc[2:1] == 2'd1) counters1[l2_pa[14:3]] <= l2_counter;
      if (l2.pc[2:1] == 2'd2) counters2[l2_pa[14:3]] <= l2_counter;
      if (l2.pc[2:1] == 2'd3) counters3[l2_pa[14:3]] <= l2_counter;
    end
    if (l2.valid && l2.taken && l2.fresh)
      targets[l2_pa[12:3]] <= {1'b1, l2.condition, l2.pc[2:1], l2_pa[21:13], l2.target, l2_page};
    if (reset) {l1.valid, l2.valid} <= '0;
  end

  // ------------------------------------------------------------------------ the state
  entry_t first[3];
  always_comb for (int k = 0; k < 3; k++) first[k] = buffer[head+4'(k)];
  logic [1:0] have;
  assign have = first[0].error ? 2'd1 : first[0].words;
  assign words = have;
  logic there;
  assign there = count >= 5'(have) && count != 5'd0;
  // A target in the middle of an instruction: the table of targets had an old entry.
  logic broken;
  assign broken = count >= 5'd1 && have >= 2'd2 && first[0].taken ||
      count >= 5'd2 && have == 2'd3 && first[1].taken;
  assign valid = there && !broken;
  assign error = first[0].error || have >= 2'd2 && first[1].error || have == 2'd3 && first[2].error;
  assign follow = pc + 16'({have, 1'b0});
  assign guess = first[have-2'd1].taken ? goals[goal_head] : follow;
  assign counter = first[0].counter;
  always_comb for (int k = 0; k < 3; k++) word[k] = first[k].word;

  // Before a new line comes, the buffer can have the first words of an instruction. They come
  // again after it, because the line can take the place of theirs.
  logic taking, restart, drop;
  assign drop = fill == FILL_WAIT && idle && !there && !restart && !halt;
  assign taking = take && valid;
  assign restart = go || broken;

  always_ff @(posedge clk) begin
    if (go || broken) begin
      wait_go <= 1'b1;
      go_q <= go ? go_pc : pc;
      plain <= go ? go_plain : 1'b1;
    end else if (b_valid && b_moved) begin
      wait_go <= 1'b1;
      go_q <= b_pc;
    end else if (b_valid && !b_hit && !b_error) begin
      // The line comes first.
      wait_go <= 1'b0;
      go_q <= b_pc;
    end else if (fill_end) begin
      wait_go <= 1'b1;  // go_q has the address of the miss
    end else if (start) begin
      wait_go <= 1'b0;
    end else if (f_valid && f_cross && !stall) begin
      wait_go <= 1'b1;
      go_q <= next_pc;
    end

    if (!stall) begin
      f_valid <= next_valid;
      f_pc <= next_pc;
      f_pa <= next_pa;
      b_valid <= f_valid;
      b_word <= f_hit1 ? f_word1 : f_word0;
      b_hit <= f_hit0 || f_hit1;
      b_error <= f_error;
      b_moved <= f_moved && !f_error;
      b_taken <= f_taken;
      b_at <= f_target.at;
      b_target <= f_target.target;
      b_pc <= f_pc;
      b_pa <= f_pa;
      b_counter <= f_counter;
    end
    if (flush || broken || halt) {f_valid, b_valid} <= '0;
    if (halt && !go) wait_go <= 1'b0;

    // The line of a miss. A new start ends the wait for it.
    unique case (fill)
      FILL_NO:
      if (b_valid && !b_moved && !b_hit && !b_error && !restart && !halt) begin
        fill <= FILL_WAIT;
        fill_at <= b_pa[21:5];
      end
      FILL_WAIT:
      if (restart || halt) fill <= FILL_NO;
      else if (drop) begin
        fill <= FILL_ASK;
        go_q <= pc;
        fill_word <= '0;
        fill_way <= !last_way[fill_at[TOP:5]];
      end
      FILL_ASK: if (read_ready) fill <= FILL_DATA;
      default:
      if (data_valid) begin
        fill_word <= fill_word + 2'd1;
        if (fill_end) begin
          fill <= FILL_NO;
          last_way[fill_at[TOP:5]] <= fill_way;
        end
      end
    endcase

    // The buffer.
    if (b_good) begin
      for (int k = 0; k < 4; k++) begin
        if (3'(k) < b_count) begin
          buffer[tail+4'(k)] <= '{
              error: b_error,
              taken: b_taken && 3'(k) == b_count - 3'd1,
              counter: b_counter[b_pc[2:1]+2'(k)],
              words: length(b_from[k]),
              word: b_from[k]
          };
        end
      end
      tail <= tail + 4'(b_count);
      if (b_taken) begin
        goals[goal_tail] <= b_target;
        goal_tail <= goal_tail + 2'd1;
      end
    end
    if (taking) begin
      head <= head + 4'(have);
      pc <= guess;
      if (first[have-2'd1].taken) goal_head <= goal_head + 2'd1;
    end
    count <= count + (b_good ? 5'(b_count) : 5'd0) - (taking ? 5'(have) : 5'd0);
    goal_count <= goal_count + 3'(b_good && b_taken) -
        3'(taking && first[have-2'd1].taken);
    if (restart || halt || drop) begin
      {head, tail, count, goal_head, goal_tail, goal_count} <= '0;
      if (go) pc <= go_pc;
    end

    clear_at <= clear_at + 1'b1;
    if (clear_at == '1) clearing <= 1'b0;
    if (reset) begin
      {wait_go, f_valid, b_valid, plain} <= '0;
      {head, tail, count, goal_head, goal_tail, goal_count} <= '0;
      fill <= FILL_NO;
      clearing <= 1'b1;
      clear_at <= '0;
    end
  end
endmodule
