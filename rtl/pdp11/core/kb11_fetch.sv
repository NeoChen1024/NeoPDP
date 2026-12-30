// The front end: the next address, the instruction cache, and a buffer of 16 words. It gives
// up to two instructions in each clock.
//
// The addresses of the fetch are physical, so that the cache needs no translation. The table
// of targets has the virtual and the physical address of a target. The next clock compares
// the physical one with the page register, because this register can change.
//
// The guesses. The table of targets has two branches for each 8 bytes. An entry says where the
// next address comes from: the entry, one of the two stacks of return addresses, or the table
// of the indirect jumps. The counters and this last table have the path as a part of their
// address. The path of a block does not have the branch that goes to the block, if this was the
// last one: the read of the tables starts in the clock that finds this branch.
//
// A store must find out if it changes an instruction that is in the core. It looks for its line
// in the cache. A new line can take the place of a line with such an instruction, so `gone` has
// the sets of the last new lines: a store to one of these sets counts as one that changes an
// instruction. If `gone` is full, a new line waits until the core is empty.
//
// A store before the new line in the program can be on its way to the memory. If it had its look
// before the miss, the read of the memory waits for it. If it looks later, it finds the line. If
// it changes the memory after the start of the read, the words are of no use (`fill_spoiled`).
module kb11_fetch
  import kb11_pkg::*;
#(
    parameter int SET_BITS = 10,  // the sets of the cache. Fewer are for tests
    parameter int WIDTH = 2      // the instructions in each clock
) (
    input  logic        clk,
    input  logic        reset,
    // Start at an address. `plain`: without the table of targets.
    input  logic        go,
    input  logic [15:0] go_pc,
    // The address of a start in the next clock: the read is then in the clock of `go`.
    input  logic        early,
    input  logic [15:0] early_pc,
    input  path_t       go_path,
    input  logic        go_push,    // the branch before it is a call that has `go_return`
    input  logic        go_push_r5,
    input  logic [15:0] go_return,
    input  logic        hold,       // no new start yet
    input  logic        halt,       // no fetch at all
    output logic        busy,       // the clear of the tags, or a line comes
    input  logic        idle,       // no instruction is after the buffer
    input  logic        flushed,    // the instructions in the window go away
    output logic        waits,      // a line waits for `quiet` and then for its read
    input  logic        quiet,      // all writes are in the memory, and no other read waits
    input  logic        in_line,    // a store that waits is to the line `read_at`
    input  logic        stored,     // a write of a store to `stored_at`
    input  logic [21:5] stored_at,
    // The pages of the current mode.
    input  logic [2:0]  map,
    input  logic        wide,       // 22 bits, else 18
    output logic [5:0]  page_at[4],
    input  page_t       page[4],
    input  logic [15:0] memory_top,  // in units of 64 bytes
    // The first two instructions in the buffer. `take`: all that are valid.
    output logic [1:0]  valid,
    output logic [15:0] word[2][3],
    output need_t       need[2],
    output logic [1:0]  one,        // `need` has one place
    output logic [15:0] pc[2],
    output logic [15:0] follow[2],  // the address after it
    output logic [15:0] guess[2],   // the next address of the front end
    output logic [1:0]  counter[2],
    output logic [1:0]  likely,       // the guess for a branch with a condition
    output path_t       path[2],    // before the instruction
    output logic [1:0]  error,      // the PS finds out why
    output logic [1:0]  marked,     // `breaks` has the address of its first word
    input  break_t      breaks[BREAKS],
    input  logic        take,
    // The branches that ended.
    input  logic        learn,
    input  logic [15:0] learn_pc,   // of the last word
    input  logic        learn_condition,
    input  logic        learn_taken,
    input  logic        learn_new,   // the table of targets did not have it
    input  logic        learn_gone,  // the table has a branch here, and there is none
    input  logic [1:0]  learn_counter,
    input  logic [15:0] learn_target,
    input  logic        learn_wrong,
    input  logic [TRAIL-1:0] learn_trail,
    input  logic [11:0] learn_path,  // `older` of the block
    input  logic        learn_indirect,
    input  link_e       learn_link,
    // For the front panel: the first word of the block in stage B.
    output logic        view_valid,
    output logic [21:0] view_pa,
    output logic [15:0] view_pc,
    output logic [15:0] view_word,
    output path_t       ended_path,  // after the last branch that ended
    // A store looks for its line, and removes it.
    input  logic [21:5] look_at,
    output logic        look_hit,
    output logic        look_busy,  // no look in this clock
    input  logic        remove,
    input  logic [21:5] remove_at,
    // The memory: 4 words of 64 bits.
    output logic        read,
    output logic [21:5] read_at,
    input  logic        read_ready,
    input  logic        data_valid,
    input  logic [63:0] data
);
  logic copies, copy_now;
  logic clearing;
  localparam int TOP = 4 + SET_BITS;  // the highest bit of an address that selects a set

  // -------------------------------------------------------------- the start of a fetch
  logic wait_go, plain;
  logic go_now;  // `go_q` has the address of this `go`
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
    logic [21:6] page;  // the upper bits of its physical address
    logic [15:0] va;
  } goal_t;
  typedef enum logic [2:0] {
    KIND_ALWAYS,
    KIND_CONDITION,
    KIND_BACK_PC,
    KIND_BACK_R5,
    KIND_INDIRECT
  } kind_e;
  typedef struct packed {
    logic       valid;
    kind_e      kind;
    logic       push_pc, push_r5;
    logic [1:0] at;        // the last word of the branch
    logic [8:0] tag;
    goal_t      goal;
  } target_t;
  (* ram_style = "block" *) logic [$bits(target_t)-1:0] targets0[1024], targets1[1024];
  (* ram_style = "block" *) logic [$bits(goal_t)-1:0] indirect[1024];
  (* ram_style = "distributed" *) logic [$bits(goal_t)-1:0] stack_pc[RETURNS], stack_r5[RETURNS];
  (* ram_style = "block" *) logic [1:0] counters0[4096], counters1[4096], counters2[4096], counters3[4096];
  target_t f_target[2];
  goal_t f_indirect;
  logic [1:0] f_counter[4];
  (* ram_style = "block" *) logic [63:0] way0[4<<SET_BITS];
  (* ram_style = "block" *) logic [63:0] way1[4<<SET_BITS];
  typedef struct packed {
    logic       valid;
    logic [21:TOP+1] tag;
  } line_t;
  (* ram_style = "block" *) logic [$bits(line_t)-1:0] tags0[1<<SET_BITS];
  (* ram_style = "block" *) logic [$bits(line_t)-1:0] tags1[1<<SET_BITS];
  logic [63:0] f_word0, f_word1;
  line_t f_tag0, f_tag1;

  // ------------------------------------------------------------------- the cache stage F
  logic f_valid;
  logic [15:0] f_pc;
  logic [21:0] f_pa;
  logic f_taken, f_hit0, f_hit1, f_error, f_moved, f_cross;
  logic [21:0] f_check;
  logic stall;
  // In the clock of a new start, the block here goes away. The page of the return address is then
  // necessary, for the push of a call.
  logic [15:0] check_pc;
  assign check_pc = go ? go_return : f_pc;
  assign page_at[1] = {map, check_pc[15:13]};
  assign f_check = physical(page[1], check_pc[12:0], wide);
  assign f_moved = f_check[21:6] != f_pa[21:6];
  assign f_error = f_pc[0] || page_error(page[1], f_pc[12:6], 1'b1, 1'b0) ||
      f_check[21:6] >= memory_top || !wide && f_check[17:13] == '1;
  assign f_hit0 = f_tag0 == {1'b1, f_pa[21:TOP+1]};
  assign f_hit1 = f_tag1 == {1'b1, f_pa[21:TOP+1]};
  // The first taken branch of the two.
  logic f_take[2], f_use[2];
  goal_t f_goal[2], f_go;
  logic [1:0] f_at;
  path_t f_path;
  // From the table of targets to the address of the next read is one clock. So the comparison of the tag has
  // small groups, without a carry chain.
  logic [2:0] f_same[2];
  always_comb begin
    for (int w = 0; w < 2; w++) begin
      for (int g = 0; g < 3; g++) f_same[w][g] = f_target[w].tag[3*g+:3] == f_pa[13+3*g+:3];
      f_take[w] = !plain && f_target[w].valid && f_same[w] == '1 &&
          f_target[w].at >= f_pc[2:1] &&
          (f_target[w].kind != KIND_CONDITION || f_counter[f_target[w].at][1]);
      unique case (f_target[w].kind)
        KIND_BACK_PC:  f_goal[w] = stack_pc[f_path.top_pc];
        KIND_BACK_R5:  f_goal[w] = stack_r5[f_path.top_r5];
        KIND_INDIRECT: f_goal[w] = f_indirect;
        default:       f_goal[w] = f_target[w].goal;
      endcase
    end
    f_use[1] = f_take[1] && (!f_take[0] || f_target[1].at < f_target[0].at);
    f_use[0] = f_take[0] && !(f_take[1] && f_target[1].at < f_target[0].at);
  end
  assign f_taken = f_take[0] || f_take[1];
  assign f_at = f_use[1] ? f_target[1].at : f_target[0].at;
  assign f_go = f_use[1] ? f_goal[1] : f_goal[0];
  assign f_cross = f_pc[12:3] == '1 && !f_taken;
  // The path after the block, and the return address of a call in it.
  logic f_push_pc, f_push_r5;
  link_e f_link;
  goal_t f_return;
  always_comb begin
    target_t t;
    t = f_use[1] ? f_target[1] : f_target[0];
    f_push_pc = f_taken && t.push_pc;
    f_push_r5 = f_taken && t.push_r5;
    f_link = t.push_pc ? LINK_PUSH_PC : t.push_r5 ? LINK_PUSH_R5 : t.kind == KIND_BACK_PC ? LINK_POP_PC :
        t.kind == KIND_BACK_R5 ? LINK_POP_R5 : LINK_NONE;
    f_return = '{f_pa[21:6], {f_pc[15:3], t.at + 2'd1, 1'b0}};
    if (t.at == 2'd3) f_return = '{page: 16'((f_pa[21:3] + 19'd1) >> 3), va: {f_pc[15:3] + 13'd1, 3'd0}};
  end

  // The next read.
  logic start, next_valid;
  logic [15:0] next_pc;
  logic [21:0] next_pa;
  logic [14:3] next_index;  // of the tables with the path
  assign start = (go ? go_now : wait_go && !stall) && !hold && !copies;
  // A new start and the next block in order are known early. After a new start, no block is in stage F, so the
  // branches there do not count.
  logic [15:0] other_pc;
  logic [21:0] other_pa;
  logic [14:3] other_index;
  logic [1:0] next_use;
  always_comb begin
    other_pc = start ? go_q : {f_pc[15:3] + 13'd1, 3'd0};
    other_pa = start ? go_pa : {f_pa[21:3] + 19'd1, 3'd0};
    other_index = other_pa[14:3] ^ (go_now ? go_path.older : f_path.older);
    for (int w = 0; w < 2; w++) next_use[w] = f_use[w] && !start;
    next_pc = next_use[0] ? f_goal[0].va : next_use[1] ? f_goal[1].va : other_pc;
    next_pa = next_use[0] ? {f_goal[0].page, f_goal[0].va[5:0]} : next_use[1] ? {f_goal[1].page, f_goal[1].va[5:0]} : other_pa;
    next_index = next_use[0] ? {f_goal[0].page[14:6], f_goal[0].va[5:3]} ^ f_path.path :
        next_use[1] ? {f_goal[1].page[14:6], f_goal[1].va[5:3]} ^ f_path.path : other_index;
    next_valid = start || f_valid && !f_cross;
  end

  // -------------------------------------------------------------- the words of the cache B
  // The tables of counters with a tag: `g_tagged`.
  localparam int TABLES = 2, TAGGED_BITS = 11, TAG = 7;
  localparam int LENGTH[TABLES] = '{16, 64};
  typedef struct packed {
    logic [TAG-1:0] tag;
    logic [1:0] at;
    logic [2:0] counter;
    logic [1:0] use_it;  // how often it was better than the shorter ones
  } tagged_t;
  tagged_t b_tagged[TABLES];
  logic [TAG-1:0] b_tag[TABLES];
  logic [TABLES-1:0] b_tag_hit;
  always_comb for (int g = 0; g < TABLES; g++) b_tag_hit[g] = b_tagged[g].tag == b_tag[g];
  logic b_valid, b_hit, b_error, b_moved, b_taken, b_ready, b_good, room;
  logic [63:0] b_word;
  logic [15:0] b_pc, b_target;
  logic [21:0] b_pa;
  logic [1:0] b_at, b_counter[4];
  logic [3:0] b_likely;
  path_t b_path;
  assign b_ready = b_valid && !b_moved && (b_hit || b_error);
  assign b_good = b_ready && room;
  assign stall = b_ready && !room;
  // The tables with a tag know the guess one clock after the next fetch started. If they say something else
  // about a branch, the block ends there, and the front end starts again behind the branch or at its
  // target.
  logic [1:0] b_other;  // the guess that is not that of the counters
  logic [1:0] b_branch, b_differs;  // the entries of the table of targets that are such a branch
  logic [1:0] b_place[2];
  logic [15:0] b_goal[2];
  logic b_first, b_fix, b_goes;
  logic [1:0] b_end;
  logic [15:0] b_next;
  always_comb begin
    // This comes late in the clock, so it looks at the two branches and not at all places of the block.
    for (int w = 0; w < 2; w++) begin
      logic plain_guess, reached;
      plain_guess = b_counter[b_place[w]][1];
      reached = b_branch[w] && (!b_taken || b_place[w] <= b_at);
      b_differs[w] = 1'b0;
      for (int g = 0; g < TABLES; g++)
        if (b_tag_hit[g] && b_tagged[g].at == b_place[w]) b_differs[w] = reached && b_tagged[g].counter[2] != plain_guess;
      b_other[w] = !plain_guess;
    end
    b_first = b_differs[1] && (!b_differs[0] || b_place[1] < b_place[0]);
    b_fix = b_good && b_differs != '0;
    b_goes = b_differs != '0 ? b_other[b_first] : b_taken;
    b_end = b_differs != '0 ? b_place[b_first] : b_taken ? b_at : 2'd3;
    b_next = b_differs != '0 ? b_goal[b_first] : b_target;
  end

  // The words from the start address on.
  logic [15:0] b_from[4];
  need_t b_need[4];
  always_comb begin
    for (int k = 0; k < 4; k++) begin
      logic [1:0] n;
      n = b_pc[2:1] + 2'(k);
      b_from[k] = b_word[16*n+:16];
      b_need[k] = b_error ? ONE_PLACE : need_of(b_from[k]);
    end
  end

  assign view_valid = b_valid && b_hit;
  assign view_pa = {b_pa[21:3], b_pc[2:0]};
  assign view_pc = b_pc;
  assign view_word = b_from[0];

  // A buffer of 16 words, without gaps.
  typedef struct packed {
    logic        error;
    logic        marked;
    logic [3:0]  block;    // the place of its path
    logic        taken;    // the front end goes to a target after this word
    logic [1:0]  counter;
    logic        likely;
    logic [1:0]  words;    // of an instruction that starts here
    need_t       need;     // and its places
    logic        one;
    logic [15:0] word;
  } entry_t;
  entry_t buffer[16];
  logic [3:0] head, tail;
  logic [4:0] count;
  logic [2:0] b_count;
  assign b_count = 3'(b_end) - 3'(b_pc[2:1]) + 3'd1;
  // The words of the block at which a debugger wants a stop. The comparison is here, because the address of the second
  // instruction in the buffer comes late.
  logic [3:0] b_marked;
  always_comb begin
    b_marked = '0;
    for (int b = 0; b < BREAKS; b++)
      if (breaks[b].on && breaks[b].pc[15:3] == b_pc[15:3]) b_marked[breaks[b].pc[2:1]] = 1'b1;
  end
  // The targets of the taken branches in the buffer.
  logic [15:0] goals[4];
  logic [1:0] goal_head, goal_tail;
  logic [2:0] goal_count;
  assign room = count <= 5'd12 && goal_count < 3'd4;
  // The path before each block that has words in the buffer.
  (* ram_style = "distributed" *) logic [$bits(path_t)-1:0] paths[16];
  logic [3:0] block;
  path_t head_path;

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
         w[15:6] == 10'o0067 || w[14:6] == 9'o065 || w[14:6] == 9'o066 || w[15:9] == 7'o004 ||
         w[15:12] == 4'hf && w[11:6] != '0));
  endfunction

  // ------------------------------------------------------------------- a line for the cache
  typedef enum logic [1:0] {FILL_NO, FILL_WAIT, FILL_ASK, FILL_DATA} fill_e;
  fill_e fill;
  logic [21:5] fill_at;
  (* ram_style = "distributed" *) logic [63:0] line[4];
  logic [2:0] fill_count;  // the words that came
  logic fill_way, fill_end;
  logic fill_wanted;  // the front end waits for this line, and did not start again
  logic fill_spoiled;  // a store changed the line
  // The words go from `line` to the cache.
  logic [1:0] copy_word;
  logic fill_started;  // `in_line` is for this line
  assign waits = fill == FILL_WAIT && fill_started && !in_line;
  // The last word comes together with the tag, which needs the port of the tags.
  assign copy_now = copies && fill_count > {1'b0, copy_word} && !(remove && copy_word == 2'd3);
  (* ram_style = "distributed" *) logic last_way[1<<SET_BITS];
  assign read = fill == FILL_ASK;
  assign busy = clearing || fill != FILL_NO;
  assign read_at = fill_at;
  assign fill_end = copy_now && copy_word == 2'd3;

  // The clear of the tags after a reset.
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
      // The words of the old line are not there any more, so its tag goes away in each case.
      tag_at = fill_at[TOP:5];
      tag_write0 = !fill_way;
      tag_write1 = fill_way;
      tag_new = {!fill_spoiled, fill_at[21:TOP+1]};
    end
  end
  // The sets of the last new lines. The instructions that were in the core at that time are away
  // after a new start and a flush, in any order, or if the core is empty.
  // The small caches of the tests have only one, so that there is often no room.
  localparam int GONE = SET_BITS < 4 ? 1 : 4;
  typedef struct packed {
    logic          valid;
    logic          started;
    logic          flushed;
    logic [TOP:5]  set;
  } gone_t;
  gone_t gone[GONE];
  logic [GONE-1:0] gone_free;
  logic look_more;
  assign look_busy = clearing || remove || fill_end;
  assign look_hit = look0 == {1'b1, look_tag} || look1 == {1'b1, look_tag} || look_more;
  always_comb for (int k = 0; k < GONE; k++) gone_free[k] = !gone[k].valid;
  always_ff @(posedge clk) begin
    look_more <= fill != FILL_NO && look_at == fill_at;
    for (int k = 0; k < GONE; k++) begin
      if (gone[k].valid && look_at[TOP:5] == gone[k].set) look_more <= 1'b1;
      gone[k].started <= gone[k].started || go;
      gone[k].flushed <= gone[k].flushed || flushed;
      if (gone[k].started && gone[k].flushed || idle && count == '0) gone[k].valid <= 1'b0;
      if (fill_end && gone_free[k] && (gone_free & ((GONE'(1) << k) - 1'b1)) == '0)
        gone[k] <= '{1'b1, 1'b0, 1'b0, fill_at[TOP:5]};
      if (reset) gone[k].valid <= 1'b0;
    end
  end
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
  assign flush = go || b_fix || b_valid && (b_moved || !b_hit && !b_error);

  always_ff @(posedge clk) begin
    if (!stall || go) begin
      f_word0 <= way0[next_pa[TOP:3]];
      f_word1 <= way1[next_pa[TOP:3]];
      f_tag0 <= tags0[next_pa[TOP:5]];
      f_tag1 <= tags1[next_pa[TOP:5]];
      f_target[0] <= targets0[next_pa[12:3]];
      f_target[1] <= targets1[next_pa[12:3]];
      f_indirect <= indirect[next_index[12:3]];
      f_counter[0] <= counters0[next_index];
      f_counter[1] <= counters1[next_index];
      f_counter[2] <= counters2[next_index];
      f_counter[3] <= counters3[next_index];
    end
    if (copy_now && !fill_way) way0[{fill_at[TOP:5], copy_word}] <= line[copy_word];
    if (copy_now && fill_way) way1[{fill_at[TOP:5], copy_word}] <= line[copy_word];
    if (fill == FILL_DATA && data_valid) line[fill_count[1:0]] <= data;
  end

  // The tables learn from the branches that end: the kind and the physical addresses (1), the
  // counters and the indirect jumps (2), and then the table of targets, which must first know
  // if it has the branch already (3). If other code came to the memory, an entry can be for a word that is
  // not a branch. It goes away, or each pass over this word starts the front end again.
  typedef struct packed {
    logic        valid;
    logic        condition;
    logic        taken;
    logic        fresh;
    logic        gone;
    logic [1:0]  counter;
    logic [15:0] pc;
    logic [15:0] target;
    logic [11:0] path;
    logic        wrong;
    logic [TRAIL-1:0] trail;
    logic        indirect;
    link_e       link;
  } learn_t;
  learn_t l1, l2;
  // Such an entry in the middle of an instruction. The buffer finds it.
  logic torn, torn_waits;
  logic [15:0] torn_at, torn_pc;
  logic [21:0] l2_pa;
  logic [21:6] l2_page;
  // The C compilers call `csv` with JSR R5 at the start of a function, and `csv` goes back with
  // JMP (Rn) or JSR PC,(Rn). So an indirect jump to the last link of R5 is a return, and the
  // link of this JSR is only a place on the stack.
  (* ram_style = "distributed" *) logic [15:0] ended_r5[RETURNS];
  logic l1_back;
  link_e l1_link;
  target_t l1_new, l2_new, l3_new, l3_old[2];
  logic l3_valid, l3_has[2], l3_way;
  logic [9:0] l3_at;
  (* ram_style = "distributed" *) logic turn[1024];
  always_comb begin
    l1_back = l1.indirect && !(l1.link inside {LINK_POP_PC, LINK_POP_R5}) &&
        l1.target == ended_r5[ended_path.top_r5];
    l1_link = l1_back ? LINK_POP_R5 : l1.link;
    l1_new = '0;
    l1_new.valid = 1'b1;
    l1_new.push_pc = l1_link == LINK_PUSH_PC;
    l1_new.push_r5 = l1_link == LINK_PUSH_R5;
    if (l1.condition) l1_new.kind = KIND_CONDITION;
    else if (l1_link == LINK_POP_PC) l1_new.kind = KIND_BACK_PC;
    else if (l1_link == LINK_POP_R5) l1_new.kind = KIND_BACK_R5;
    else if (l1.indirect) l1_new.kind = KIND_INDIRECT;
    l1_new.at = l1.pc[2:1];
    for (int w = 0; w < 2; w++)
      l3_has[w] = l3_old[w].valid && l3_old[w].tag == l3_new.tag && l3_old[w].at == l3_new.at;
    l3_way = l3_has[1] || !l3_has[0] && turn[l3_at];
  end
  always_ff @(posedge clk) begin
    if (l1.valid) begin
      ended_path <= path_after(ended_path, l1.taken, l1.target, l1_link);
      if (l1_link == LINK_PUSH_R5) ended_r5[top_t'(ended_path.top_r5+1'b1)] <= l1.pc + 16'd2;
    end
    if (reset) ended_path <= '0;
    l2_new <= l1_new;
    l3_valid <= l2.valid && (l2.taken && l2.fresh || l2.gone) && !l3_valid && !reset;
    l3_new <= l2_new;
    l3_new.valid <= !l2.gone;
    l3_new.tag <= l2_pa[21:13];
    l3_new.goal <= '{l2_page, l2.target};
    l3_at <= l2_pa[12:3];
    if (l3_valid) turn[l3_at] <= l3_way ^ l3_new.valid;
  end
  always_ff @(posedge clk)
    if (l3_valid) begin
      if (!l3_way && (l3_new.valid || l3_has[0])) targets0[l3_at] <= l3_new;
    end else l3_old[0] <= targets0[l2_pa[12:3]];
  always_ff @(posedge clk)
    if (l3_valid) begin
      if (l3_way && (l3_new.valid || l3_has[1])) targets1[l3_at] <= l3_new;
    end else l3_old[1] <= targets1[l2_pa[12:3]];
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
    l1 <= '{learn, learn_condition, learn_taken, learn_new, learn_gone, learn_counter, learn_pc, learn_target,
            learn_path, learn_wrong, learn_trail, learn_indirect, learn_link};
    if (torn) {torn_waits, torn_pc} <= {1'b1, torn_at};
    else if (!learn) torn_waits <= 1'b0;
    if (torn_waits && !learn) begin
      {l1.valid, l1.gone, l1.pc} <= {2'b11, torn_pc};
      {l1.condition, l1.taken, l1.indirect} <= '0;
      l1.link <= LINK_NONE;
    end
    l2 <= l1;
    l2_pa <= physical(page[2], l1.pc[12:0], wide);
    l2_page <= l1_goal[21:6];
    if (l2.valid && l2.condition) begin
      if (l2.pc[2:1] == 2'd0) counters0[l2_pa[14:3]^l2.path] <= l2_counter;
      if (l2.pc[2:1] == 2'd1) counters1[l2_pa[14:3]^l2.path] <= l2_counter;
      if (l2.pc[2:1] == 2'd2) counters2[l2_pa[14:3]^l2.path] <= l2_counter;
      if (l2.pc[2:1] == 2'd3) counters3[l2_pa[14:3]^l2.path] <= l2_counter;
    end
    if (l2.valid && l2_new.kind == KIND_INDIRECT)
      indirect[l2_pa[12:3]^l2.path[9:0]] <= {l2_page, l2.target};
    if (reset) {l1.valid, l2.valid, torn_waits} <= '0;
  end

  // Counters for longer paths, with a tag. The one with the longest path wins, and the counters without
  // a tag are for the rest. An entry is for one place in a block. Stage F reads them, and the guess goes
  // with the instruction: if the front end went another way, the stage R starts it again.
  function automatic logic [TAGGED_BITS-1:0] tagged_at(input logic [21:3] pa, input logic [TRAIL-1:0] trail, input int bits);
    tagged_at = pa[TAGGED_BITS+2:3];
    for (int k = 0; k < bits; k++) tagged_at[k%TAGGED_BITS] ^= trail[k];
  endfunction
  function automatic logic [TAG-1:0] tag_of(input logic [21:3] pa, input logic [TRAIL-1:0] trail, input int bits);
    tag_of = pa[6+:TAG] ^ TAG'(pa[21:6+TAG]);
    for (int k = 0; k < bits; k++) tag_of[k%TAG] ^= trail[k];
    for (int k = 0; k < bits; k++) tag_of[k%(TAG-1)+1] ^= trail[k];
  endfunction
  tagged_t l3_tagged[TABLES], l3_next[TABLES];
  logic [TAG-1:0] l3_tag[TABLES];
  logic [TABLES-1:0] l3_hit, l3_write;
  logic l3_learn, l3_wrong, l3_taken, l3_base;
  logic [1:0] l3_place;
  logic [TAGGED_BITS-1:0] l3_index[TABLES];
  for (genvar g = 0; g < TABLES; g++) begin : g_tagged
    (* ram_style = "block" *) logic [$bits(tagged_t)-1:0] ram[1<<TAGGED_BITS];
    logic [TAGGED_BITS-1:0] index;
    assign index = l3_write[g] ? l3_index[g] : tagged_at(l2_pa[21:3], l2.trail, LENGTH[g]);
    always_ff @(posedge clk) if (!stall) b_tagged[g] <= ram[tagged_at(f_pa[21:3], f_path.trail, LENGTH[g])];
    always_ff @(posedge clk)
      if (l3_write[g]) ram[index] <= l3_next[g];
      else l3_tagged[g] <= ram[index];
    always_ff @(posedge clk) begin
      if (!stall) b_tag[g] <= tag_of(f_pa[21:3], f_path.trail, LENGTH[g]);
      l3_tag[g] <= tag_of(l2_pa[21:3], l2.trail, LENGTH[g]);
      l3_index[g] <= tagged_at(l2_pa[21:3], l2.trail, LENGTH[g]);
    end
  end
  always_comb begin
    for (int k = 0; k < 4; k++) b_likely[k] = b_counter[k][1];
    for (int g = 0; g < TABLES; g++) if (b_tag_hit[g]) b_likely[b_tagged[g].at] = b_tagged[g].counter[2];
  end
  // A branch that ends: the counter with the longest path learns. After a wrong guess, the branch also gets
  // an entry with a longer path, in place of one that is of no use. A branch that comes during a write
  // does not learn.
  always_comb begin
    logic other, own, found;
    other = l3_base;
    own = l3_base;
    l3_write = '0;
    l3_next = l3_tagged;
    for (int g = 0; g < TABLES; g++) begin
      l3_hit[g] = l3_tagged[g].tag == l3_tag[g] && l3_tagged[g].at == l3_place;
      if (l3_hit[g]) begin
        other = own;
        own = l3_tagged[g].counter[2];
      end
    end
    found = 1'b0;
    for (int g = 0; g < TABLES; g++) begin
      logic last;
      last = l3_hit[g] && (l3_hit >> (g + 1)) == '0;
      if (last) begin
        if (l3_taken && l3_tagged[g].counter != 3'd7) l3_next[g].counter = l3_tagged[g].counter + 3'd1;
        if (!l3_taken && l3_tagged[g].counter != 3'd0) l3_next[g].counter = l3_tagged[g].counter - 3'd1;
        if (own != other) begin
          if (own == l3_taken && l3_tagged[g].use_it != 2'd3) l3_next[g].use_it = l3_tagged[g].use_it + 2'd1;
          if (own != l3_taken && l3_tagged[g].use_it != 2'd0) l3_next[g].use_it = l3_tagged[g].use_it - 2'd1;
        end
        l3_write[g] = l3_learn && l3_next[g] != l3_tagged[g];
      end
    end
    for (int g = 0; g < TABLES; g++)
      if (l3_wrong && (l3_hit >> g) == '0 && !found && l3_tagged[g].use_it == '0) begin
        found = 1'b1;
        l3_next[g] = '{l3_tag[g], l3_place, l3_taken ? 3'd4 : 3'd3, 2'd0};
        l3_write[g] = l3_learn;
      end
    for (int g = 0; g < TABLES; g++)
      if (l3_wrong && (l3_hit >> g) == '0 && !found) begin
        l3_next[g].use_it = l3_tagged[g].use_it - 2'd1;
        l3_write[g] = l3_learn;
      end
  end
  always_ff @(posedge clk) begin
    l3_learn <= l2.valid && l2.condition && l3_write == '0 && !reset;
    l3_wrong <= l2.wrong;
    l3_taken <= l2.taken;
    l3_base <= l2.counter[1];
    l3_place <= l2.pc[2:1];
  end

  // --------------------------------------------------------- the instructions in the buffer
  // The second one starts after the words of the first one. After a taken branch, the words of
  // its target follow in the buffer.
  entry_t first[6];
  always_comb for (int k = 0; k < 6; k++) first[k] = buffer[head+4'(k)];
  logic [15:0] head_pc;
  logic [1:0] have[2], there, broken, ends;
  logic [2:0] from[3];  // the first word of each instruction, and of the next one
  logic [1:0] goal_at;
  always_comb begin
    from[0] = 3'd0;
    goal_at = goal_head;
    pc[0] = head_pc;
    for (int i = 0; i < 2; i++) begin
      have[i] = first[from[i]].error ? 2'd1 : first[from[i]].words;
      from[i+1] = from[i] + 3'(have[i]);
      there[i] = count >= 5'(from[i+1]) && count > 5'(from[i]);
      // A target in the middle of an instruction: the table of targets had an old entry.
      broken[i] = count > 5'(from[i]) && have[i] >= 2'd2 && first[from[i]].taken ||
          count > 5'(from[i]) + 5'd1 && have[i] == 2'd3 && first[from[i]+3'd1].taken;
      error[i] = first[from[i]].error || have[i] >= 2'd2 && first[from[i]+3'd1].error ||
          have[i] == 2'd3 && first[from[i]+3'd2].error;
      // The words after the first one can have a mark too, but no instruction starts there.
      marked[i] = first[from[i]].marked;
      follow[i] = pc[i] + 16'({have[i], 1'b0});
      ends[i] = first[from[i+1]-3'd1].taken;
      guess[i] = ends[i] ? goals[goal_at] : follow[i];
      goal_at += 2'(ends[i]);
      if (i == 0) pc[1] = guess[0];
      counter[i] = first[from[i]].counter;
      likely[i] = first[from[i]].likely;
      need[i] = first[from[i]].need;
      one[i] = first[from[i]].one;
      path[i] = paths[first[from[i+1]-3'd1].block];
      for (int k = 0; k < 3; k++) word[i][k] = first[from[i]+3'(k)].word;
    end
    valid[0] = there[0] && !broken[0];
    valid[1] = valid[0] && there[1] && !broken[1] && !error[0] && WIDTH == 2;
  end
  assign head_path = paths[first[0].block];
  assign torn = broken[0] && !go;
  assign torn_at = first[0].taken ? head_pc : head_pc + 16'd2;

  // If a new line waits for the empty core, the buffer can have the first words of an
  // instruction. They go away too, and come again after the line.
  logic taking, restart, drop;
  logic [2:0] taken_words;
  logic [1:0] taken_goals;
  assign taken_words = valid[1] ? from[2] : from[1];
  assign taken_goals = 2'(ends[0]) + 2'(valid[1] && ends[1]);
  logic can_copy;
  assign can_copy = fill == FILL_DATA && !copies && fill_wanted && !fill_spoiled && !restart && !halt;
  assign drop = can_copy && gone_free == '0 && idle && !there[0] && count != '0;
  assign taking = take && valid[0];
  assign restart = go || broken[0];
  // The end of a line: it is in the cache, or nobody needs it.
  logic fill_done;
  assign fill_done = fill_end || fill == FILL_DATA && fill_count == 3'd4 && !copies && (!fill_wanted || fill_spoiled);

  // The return addresses. A new start also makes the push of its call again.
  logic push_pc, push_r5;
  goal_t pushed;
  assign push_pc = go ? go_push && !go_push_r5 : f_valid && !stall && f_push_pc;
  assign push_r5 = go ? go_push && go_push_r5 : f_valid && !stall && f_push_r5;
  assign pushed = go ? '{f_check[21:6], go_return} : f_return;
  always_ff @(posedge clk) if (push_pc) stack_pc[go ? go_path.top_pc : top_t'(f_path.top_pc+1'b1)] <= pushed;
  always_ff @(posedge clk) if (push_r5) stack_r5[go ? go_path.top_r5 : top_t'(f_path.top_r5+1'b1)] <= pushed;

  always_ff @(posedge clk) begin
    go_now <= early;
    if (restart) begin
      wait_go <= !(go && start);
      go_q <= go ? go_pc : head_pc;
      plain <= !go;
    end else if (b_valid && b_moved) begin
      wait_go <= 1'b1;
      go_q <= b_pc;
    end else if (b_valid && !b_hit && !b_error) begin
      // The line comes first. If one for an old start still comes, look again.
      wait_go <= fill != FILL_NO;
      go_q <= b_pc;
    end else if (b_fix) begin
      wait_go <= 1'b1;
      go_q <= b_goes ? b_next : {b_pc[15:3], b_end, 1'b0} + 16'd2;
    end else if (fill_done && fill_wanted) begin
      wait_go <= 1'b1;  // go_q has the address of the miss
    end else if (start) begin
      wait_go <= 1'b0;
    end else if (f_valid && f_cross && !stall) begin
      wait_go <= 1'b1;
      go_q <= next_pc;
    end

    if (!stall || go) begin
      f_valid <= next_valid;
      f_pc <= next_pc;
      f_pa <= next_pa;
      b_valid <= f_valid;
      b_word <= f_hit1 ? f_word1 : f_word0;
      b_hit <= f_hit0 || f_hit1;
      b_error <= f_error;
      b_moved <= f_moved && !f_error;
      b_taken <= f_taken;
      b_at <= f_at;
      b_target <= f_go.va;
      for (int w = 0; w < 2; w++) begin
        b_branch[w] <= !plain && !f_error && f_target[w].valid && f_same[w] == '1 && f_target[w].at >= f_pc[2:1] && f_target[w].kind == KIND_CONDITION;
        b_place[w] <= f_target[w].at;
        b_goal[w] <= f_target[w].goal.va;
      end
      b_path <= f_path;
      b_pc <= f_pc;
      b_pa <= f_pa;
      b_counter <= f_counter;
    end
    if (go) {f_valid, b_valid} <= {start, 1'b0};
    else if (flush || broken[0] || halt) {f_valid, b_valid} <= '0;
    if (halt && !go) wait_go <= 1'b0;

    // The path goes back with the fetch.
    if (go) f_path <= go_path;
    else if (broken[0] || drop) f_path <= head_path;
    else if (b_valid && (b_moved || !b_hit && !b_error)) f_path <= b_path;
    else if (b_fix) f_path <= path_after(b_path, b_goes, b_next, LINK_NONE);
    else if (f_valid && !stall) f_path <= path_after(f_path, f_taken, f_go.va, f_link);

    // The line of a miss. A new start ends the wait for it.
    unique case (fill)
      FILL_NO:
      if (b_valid && !b_moved && !b_hit && !b_error && !restart && !halt) begin
        fill <= FILL_WAIT;
        fill_wanted <= 1'b1;
        fill_spoiled <= 1'b0;
        fill_at <= b_pa[21:5];
        fill_count <= '0;
        copy_word <= '0;
      end
      FILL_WAIT:
      if (restart || halt) fill <= FILL_NO;
      else if (waits && quiet) begin
        fill <= FILL_ASK;
        fill_way <= !last_way[fill_at[TOP:5]];
      end
      FILL_ASK: if (read_ready) fill <= FILL_DATA;
      default: begin
        if (data_valid) fill_count <= fill_count + 3'd1;
        if (can_copy && gone_free != '0) copies <= 1'b1;
        if (drop) go_q <= head_pc;
        if (copy_now) copy_word <= copy_word + 2'd1;
        if (fill_done) begin
          fill <= FILL_NO;
          copies <= 1'b0;
          if (fill_end) last_way[fill_at[TOP:5]] <= fill_way;
        end
      end
    endcase
    if (fill != FILL_NO && fill != FILL_WAIT && (stored && stored_at == fill_at || remove && remove_at == fill_at))
      fill_spoiled <= 1'b1;
    if (halt) fill_wanted <= 1'b0;
    fill_started <= fill == FILL_WAIT;
    if (restart) fill_wanted <= 1'b0;
    if (early) go_q <= early_pc;

    // The buffer.
    if (b_good) begin
      paths[block] <= b_path;
      block <= block + 4'd1;
      for (int k = 0; k < 4; k++) begin
        // Also the words after the end: the next block takes their places.
        buffer[tail+4'(k)] <= '{
            error: b_error,
            marked: b_marked[b_pc[2:1]+2'(k)],
            block: block,
            taken: b_goes && b_pc[2:1] + 2'(k) == b_end,
            counter: b_counter[b_pc[2:1]+2'(k)],
            likely: b_likely[b_pc[2:1]+2'(k)],
            words: length(b_from[k]),
            need: b_need[k],
            one: (b_need[k] & (b_need[k] - 7'd1)) == '0,
            word: b_from[k]
        };
      end
      tail <= tail + 4'(b_count);
      if (b_goes) begin
        goals[goal_tail] <= b_next;
        goal_tail <= goal_tail + 2'd1;
      end
    end
    if (taking) begin
      head <= head + 4'(taken_words);
      head_pc <= valid[1] ? guess[1] : guess[0];
      goal_head <= goal_head + 2'(taken_goals);
    end
    count <= count + (b_good ? 5'(b_count) : 5'd0) - (taking ? 5'(taken_words) : 5'd0);
    goal_count <= goal_count + 3'(b_good && b_goes) -
        (taking ? 3'(taken_goals) : 3'd0);
    if (restart || halt || drop) begin
      {head, tail, count, goal_head, goal_tail, goal_count} <= '0;
      if (go) head_pc <= go_pc;
    end

    clear_at <= clear_at + 1'b1;
    if (clear_at == '1) clearing <= 1'b0;
    if (reset) begin
      {wait_go, go_now, f_valid, b_valid, plain} <= '0;
      f_path <= '0;
      block <= '0;
      {head, tail, count, goal_head, goal_tail, goal_count} <= '0;
      fill <= FILL_NO;
      copies <= 1'b0;
      clearing <= 1'b1;
      clear_at <= '0;
    end
  end
endmodule
