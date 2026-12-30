// The banks of the results: one for each unit that gives a word (`B_ALU` to `B_STORE_BASE`), with a
// place for each number of the window. A part that starts gets its operands here, also those of this
// clock and of the clock before it.
module kb11_banks
  import kb11_pkg::*;
#(
    parameter int PORTS = 7
) (
    input  logic             clk,
    input  logic             reset,
    input  logic             flush,
    // The numbers that R gives next.
    input  logic             window_room,
    input  num_t             new_num[2],
    // The results of this clock. `unit_valid`: the unit works, but its word can still be wrong.
    input  wake_t            write[BANKS],
    input  logic [BANKS-1:0] unit_valid,
    input  logic [15:0]      result[BANKS],
    input  flags_t           new_flags[2],
    // The same, one clock later.
    output wake_t            write_q[BANKS],
    output logic [15:0]      result_q[BANKS],
    output flags_t           flags_q[2],
    // The registers of the machine, for a tag that is `done`.
    input  logic [15:0]      registers[16],
    input  flags_t           flags,
    // The operands. The ports 0 and 1 are those of the first ALU, and 2 and 3 those of the second one. Each ALU
    // can have a constant in place of a register.
    input  tag_t             tag[PORTS],
    input  logic [3:0]       imm_of,
    input  logic [15:0]      imm[2],
    output logic             good[PORTS],
    output logic [15:0]      word[PORTS],
    // The flags for the two ALUs, or the word of a load that gives them.
    input  tag_t             c_tag[2],
    output logic             c_good[2],
    output flags_t           c_flags[2],
    output logic [15:0]      c_load[2]
);
  always_ff @(posedge clk) begin
    result_q <= result;
    flags_q <= new_flags;
    for (int b = 0; b < BANKS; b++) write_q[b] <= '{write[b].valid && !flush && !reset, write[b].num};
  end
  // Two bits for each place of a bank say if the word is there: if they are different. A new
  // place makes them equal, and the result makes them different. So each of the two memories
  // has one write port.
  // The even and the odd numbers have a memory each for `fresh`, because two places come at once.
  // If the window is full, the next number can be that of a source 64 places before it, which the
  // oldest place still needs. So a write without `window_room` would take the word of this source away.
  logic [BANKS-1:0] filled_new[2], read_filled[PORTS], read_flags_filled[2];
  logic [BANKS-1:0] fresh_read[PORTS], fresh_flags[2], fresh_write;
  for (genvar h = 0; h < 2; h++) begin : g_fresh
    (* ram_style = "distributed" *) logic [BANKS-1:0] fresh[32];
    logic from;
    assign from = new_num[0][0] ^ 1'(h);
    always_ff @(posedge clk) if (window_room) fresh[new_num[from][5:1]] <= filled_new[from];
  end
  always_comb begin
    for (int p = 0; p < PORTS; p++)
      fresh_read[p] = tag[p].num[0] ? g_fresh[1].fresh[tag[p].num[5:1]] : g_fresh[0].fresh[tag[p].num[5:1]];
    for (int g = 0; g < 2; g++)
      fresh_flags[g] = c_tag[g].num[0] ? g_fresh[1].fresh[c_tag[g].num[5:1]] : g_fresh[0].fresh[c_tag[g].num[5:1]];
  end
  for (genvar b = 0; b < BANKS; b++) begin : g_filled
    (* ram_style = "distributed" *) logic filled[64];
    logic [BANKS-1:0] both;
    assign both = write_q[b].num[0] ? g_fresh[1].fresh[write_q[b].num[5:1]] : g_fresh[0].fresh[write_q[b].num[5:1]];
    assign fresh_write[b] = both[b];
    always_ff @(posedge clk) if (write_q[b].valid) filled[write_q[b].num] <= !fresh_write[b];
    always_comb for (int i = 0; i < 2; i++) filled_new[i][b] = filled[new_num[i]];
    always_comb begin
      for (int p = 0; p < PORTS; p++) read_filled[p][b] = filled[tag[p].num];
      for (int g = 0; g < 2; g++) read_flags_filled[g][b] = filled[c_tag[g].num];
    end
  end
  for (genvar p = 0; p < PORTS; p++) begin : g_read
    logic [15:0] old[BANKS];
    // `now`: the unit has the word in this clock. `here`: it can have it. The word itself does
    // not wait for the check of the unit, because a word without `now` is not used.
    logic [BANKS-1:0] now, here, late, mine;
    for (genvar b = 0; b < BANKS; b++) begin : g_bank
      (* ram_style = "distributed" *) logic [15:0] ram[64];
      always_ff @(posedge clk) if (write_q[b].valid) ram[write_q[b].num] <= result_q[b];
      assign old[b] = ram[tag[p].num];
      assign mine[b] = !tag[p].done && tag[p].bank == 3'(b);
      assign now[b] = mine[b] && write[b] == {1'b1, tag[p].num};
      assign here[b] = mine[b] && unit_valid[b] && write[b].num == tag[p].num;
      assign late[b] = mine[b] && write_q[b] == {1'b1, tag[p].num};
    end
    // The ALUs and the loads have their word at the end of the clock, so all others go through one
    // more step before them.
    (* keep = "true" *) logic [15:0] rest;
    (* keep = "true" *) logic [1:0] from;
    always_comb begin
      rest = p < 4 && imm_of[p%4] ? imm[p/2%2] : registers[tag[p].num[3:0]] & {16{tag[p].done}};
      good[p] = tag[p].done;
      for (int b = 0; b < BANKS; b++) begin
        if (b > B_LOAD) rest |= result[b] & {16{here[b]}};
        rest |= result_q[b] & {16{late[b]}};
        rest |= old[b] & {16{mine[b] && !here[b] && !late[b]}};
        good[p] |= now[b] || late[b] || mine[b] && read_filled[p][b] != fresh_read[p][b];
      end
      from = here[B_LOAD] ? 2'd3 : here[1] ? 2'd2 : here[0] ? 2'd1 : 2'd0;
      unique case (from)
        2'd3: word[p] = result[B_LOAD];
        2'd2: word[p] = result[1];
        2'd1: word[p] = result[0];
        default: word[p] = rest;
      endcase
    end
  end
  for (genvar g = 0; g < 2; g++) begin : g_read_flags
    flags_t old[2];
    (* ram_style = "distributed" *) logic [15:0] loads[64];
    logic [15:0] load;
    logic [BANKS-1:0] there;
    logic s, now, late, now_load, last_load;
    for (genvar b = 0; b < 2; b++) begin : g_bank
      (* ram_style = "distributed" *) logic [$bits(flags_t)-1:0] ram[64];
      always_ff @(posedge clk) if (write_q[b].valid) ram[write_q[b].num] <= flags_q[b];
      assign old[b] = ram[c_tag[g].num];
    end
    always_ff @(posedge clk) if (write_q[B_LOAD].valid) loads[write_q[B_LOAD].num] <= result_q[B_LOAD];
    assign there = read_flags_filled[g] ^ fresh_flags[g];
    assign load = loads[c_tag[g].num];
    assign s = c_tag[g].bank[0];
    assign now = write[{2'd0, s}] == {1'b1, c_tag[g].num};
    assign late = write_q[{2'd0, s}] == {1'b1, c_tag[g].num};
    assign now_load = write[B_LOAD] == {1'b1, c_tag[g].num};
    assign last_load = write_q[B_LOAD] == {1'b1, c_tag[g].num};
    assign c_flags[g] = c_tag[g].done ? flags : now ? new_flags[s] : late ? flags_q[s] : old[s];
    assign c_load[g] = now_load ? result[B_LOAD] : last_load ? result_q[B_LOAD] : load;
    assign c_good[g] = c_tag[g].done || (c_tag[g].bank == 3'(B_LOAD) ?
        now_load || last_load || there[B_LOAD] : now || late || there[{2'd0, s}]);
  end
endmodule
