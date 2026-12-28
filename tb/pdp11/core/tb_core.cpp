// The testbench of the PDP-11 core (rtl/pdp11/core/kb11_core.sv) with a memory of 4 MiB.
// emu/pdp11/kb11-cosim runs it as a child process, gives it the programs, and compares its
// records with kb11-core-soft.
//
// The protocol is lines of text; each number is hexadecimal:
//
//   m ADDR WORD   write a word of the memory; the caches lose its line
//   s K WORD      write the state K (the port set_* of the core)
//   g N MAX SLOW  run N instructions, or up to a stop. The times of the memory are those of
//                 the board, or random if SLOW is 1. The answer is one line for each
//                 instruction that ended:
//                   r PC PS REGISTER...   (16 registers)
//                 one for each write of the memory:
//                   w ADDR WORD BYTES
//                 and then "e CAUSE CLOCKS COUNT": CAUSE is 1 for an instruction that the
//                 PS does, 2 for the limit, and 9 if the core did not stop in MAX clocks.
//                 After 9, the core has a reset.
//   t K           the answer is one line with the state K
//   q             end
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <deque>
#include <memory>
#include <random>
#include <vector>

#include "Vkb11_core.h"
#include "verilated.h"

namespace {

constexpr uint32_t WORDS = 1u << 21;

class Bench {
public:
    explicit Bench(uint64_t seed) : mem_(WORDS), rng_(seed) { reset(); }
    ~Bench() { top_->final(); }

    void reset() {
        // The model starts with random inputs.
        top_->run = top_->set_valid = top_->forget = 0;
        top_->reset = 1;
        for (int k = 0; k < 4; k++) clock();
        top_->reset = 0;
        until_stopped();
    }

    void write(uint32_t address, uint16_t word) {
        mem_.at(address / 2 % WORDS) = word;
        if (address >> 5 == forgotten_) return;
        forgotten_ = address >> 5;
        top_->forget = 1;
        top_->forget_at = address >> 5;
        clock();
        top_->forget = 0;
    }

    void set(uint32_t at, uint32_t word) {
        top_->set_valid = 1;
        top_->set_at = at;
        top_->set_data = word;
        clock();
        top_->set_valid = 0;
    }

    uint32_t get(uint32_t at) {
        top_->get_at = at;
        top_->eval();
        return top_->get_data;
    }

    void run(uint32_t limit, uint64_t max, bool slow) {
        slow_ = slow;
        forgotten_ = ~0u;
        records_ = true;
        until_stopped();
        top_->limit = limit;
        top_->run = 1;
        clock();
        top_->run = 0;
        uint64_t clocks = 1;
        while (!top_->stopped && clocks < max) {
            clock();
            clocks++;
        }
        clock();
        records_ = false;
        if (top_->stopped) {
            printf("e %x %llx %x\n", top_->cause, (unsigned long long)clocks, top_->count);
        } else {
            printf("e 9 %llx %x\n", (unsigned long long)clocks, top_->count);
            reset();
        }
        fflush(stdout);
    }

private:
    struct Write {
        uint32_t address;
        uint16_t word;
        uint8_t bytes;
        uint64_t due;
    };

    void until_stopped() {
        for (int k = 0; k < 5000 && !top_->stopped; k++) clock();
    }

    int wait(int board) { return slow_ ? int(rng_() % 40) : board; }

    void clock() {
        // The memory gives a line after some clocks. A write reaches it later, so that the
        // core must wait for `write_idle` before it reads the line again.
        while (!writes_.empty() && writes_.front().due <= now_) {
            const Write w = writes_.front();
            uint16_t &old = mem_.at(w.address % WORDS);
            const uint16_t mask = (w.bytes & 1 ? 0xff : 0) | (w.bytes & 2 ? 0xff00 : 0);
            old = (old & ~mask) | (w.word & mask);
            writes_.pop_front();
        }
        top_->read_ready = beat_ == 4 && (!slow_ || rng_() % 4 != 0);
        top_->data_valid = beat_ < 4 && now_ >= ready_ && (!slow_ || rng_() % 4 != 0);
        if (top_->data_valid) {
            uint64_t d = 0;
            for (int k = 3; k >= 0; k--) d = d << 16 | mem_.at((line_ * 16 + beat_ * 4 + k) % WORDS);
            top_->data = d;
        } else {
            top_->data = 0xdeadbeefdeadbeefull;
        }
        top_->write_ready = writes_.size() < 16 && (!slow_ || rng_() % 3 != 0);
        top_->write_idle = writes_.empty();
        top_->clk = 0;
        top_->eval();
        if (top_->read && top_->read_ready) {
            line_ = top_->read_at;
            beat_ = -1;
            ready_ = now_ + wait(20);
        }
        if (top_->write && top_->write_ready) {
            const Write w{top_->write_at, uint16_t(top_->write_data), uint8_t(top_->write_bytes),
                          std::max(last_ + 1, now_ + wait(10))};
            last_ = w.due;
            writes_.push_back(w);
            if (records_) printf("w %x %x %x\n", w.address * 2, w.word, w.bytes);
        }
        const bool data = top_->data_valid;
        top_->clk = 1;
        top_->eval();
        if (data) beat_++;
        if (beat_ < 0) beat_ = 0;
        now_++;
        if (top_->record && records_) {
            printf("r %x %x", top_->record_pc, top_->record_ps);
            for (int k = 0; k < 16; k++)
                printf(" %x", uint16_t(top_->record_registers[k / 2] >> (16 * (k % 2))));
            printf("\n");
        }
    }

    std::vector<uint16_t> mem_;
    std::mt19937_64 rng_;
    std::unique_ptr<Vkb11_core> top_ = std::make_unique<Vkb11_core>();
    std::deque<Write> writes_;
    uint64_t now_ = 0, ready_ = 0, last_ = 0;
    uint32_t line_ = 0, forgotten_ = ~0u;
    int beat_ = 4;
    bool slow_ = false, records_ = false;
};

}  // namespace

int main(int argc, char **argv) {
    const uint64_t seed = argc > 1 ? strtoull(argv[1], nullptr, 0) : 1;
    Verilated::commandArgs(argc, argv);
    Verilated::randReset(2);
    Verilated::randSeed(int(seed % 0x7fffffff) + 1);
    Bench bench(seed);
    char line[128];
    while (fgets(line, sizeof line, stdin)) {
        unsigned a = 0, b = 0, c = 0;
        sscanf(line + 1, "%x %x %x", &a, &b, &c);
        switch (line[0]) {
            case 'm': bench.write(a, uint16_t(b)); break;
            case 's': bench.set(a, b); break;
            case 'g': bench.run(a, b, c != 0); break;
            case 't':
                printf("%x\n", bench.get(a));
                fflush(stdout);
                break;
            case 'q': return 0;
            default: fprintf(stderr, "tb_core: not a command: %s", line); return 1;
        }
    }
    return 0;
}
