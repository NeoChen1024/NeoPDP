// The memory of the PS behind the port S_AXI_HP0, for the testbenches.
//
// The memory gives the worst order that AXI permits: a read takes its words when
// the port accepts the address, and a write changes the memory only at its
// answer. The times are those of the board, or random. A read is a burst of N words from
// its address on, which goes on at the start of the line after its end. A write is one word, or
// the bytes `wstrb` of it if the design has this output.
#pragma once

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <deque>
#include <random>
#include <utility>

template <uint32_t N>
class AxiMemory {
public:
    // `words` words of 64 bits at the byte address `base`.
    AxiMemory(uint64_t* mem, uint32_t words, uint32_t base, uint64_t seed) : rng(seed), mem_(mem), words_(words), base_(base) {}

    // The chances of 256 that the port makes a read and a write wait. If both are
    // 0, the times are those of the board. With `errors`, a read has an error sometimes.
    void chances(unsigned read, unsigned write, bool errors = true) {
        pr_ = read;
        pw_ = write;
        errors_ = errors;
    }

    // The inputs of the design for this clock, before the evaluation.
    template <class Top>
    void drive(Top& top) {
        const bool board = pr_ == 0 && pw_ == 0;
        // The first beat of a read comes 19 clocks after its address
        // (docs/pdp10/mem-path-experiment.md, B1), the answer of a write 12 clocks
        // after it (B2), and one write starts in 2 clocks (M2b).
        top.arready = beats_.empty() && (board || !chance(pr_));
        beat_ = !beats_.empty() && wait_ == 0 && (board || !chance(pr_));
        top.rvalid = beat_;
        top.rdata = beat_ ? beats_.front() : rng();
        top.rlast = beat_ && beats_.size() == 1;
        // An error on the port, with any data.
        top.rresp = beat_ && !board && errors_ && rng() % 1024 == 0 ? 2 : 0;
        if (top.rresp) top.rdata = rng() & 0x7FFFFFFFFFF;
        top.awready = board ? now_ % 2 == 0 : !chance(pw_);
        top.wready = board ? now_ % 2 == 0 : !chance(pw_);
        answer_ = !aw_.empty() && !w_.empty() && aw_.front().second <= now_;
        top.bvalid = answer_;
    }

    // What the port takes at the clock edge, after the evaluation.
    template <class Top>
    void take(const Top& top) {
        const bool board = pr_ == 0 && pw_ == 0;
        if (wait_) wait_--;
        if (beat_) beats_.pop_front();
        if (top.arvalid && top.arready) {
            const uint32_t a = word(top.araddr);
            const uint32_t in_line = N - 1;
            for (uint32_t k = 0; k < N; k++) beats_.push_back(mem_[(a & ~in_line) | ((a + k) & in_line)]);
            wait_ = board ? 17 : chance(pr_) ? rng() % 40 : 0;
        }
        if (answer_) {
            uint64_t& old = mem_[aw_.front().first];
            old = (old & ~w_.front().second) | (w_.front().first & w_.front().second);
            aw_.pop_front();
            w_.pop_front();
        }
        if (top.awvalid && top.awready) aw_.emplace_back(word(top.awaddr), now_ + (board ? 11 : chance(pw_) ? rng() % 60 : 1));
        if (top.wvalid && top.wready) w_.emplace_back(top.wdata, mask(top, 0));
        now_++;
    }

    // Each store is in the memory, and no read is in progress.
    template <class Top>
    bool quiet(const Top& top) const {
        return beats_.empty() && aw_.empty() && w_.empty() && !top.arvalid && !top.awvalid && !top.wvalid;
    }

    std::mt19937_64 rng;

private:
    bool chance(unsigned p) { return (rng() & 255) < p; }

    // The bits that a write changes.
    template <class Top, class = decltype(Top::wstrb)>
    static uint64_t mask(const Top& top, int) {
        uint64_t m = 0;
        for (int k = 0; k < 8; k++)
            if (top.wstrb >> k & 1) m |= uint64_t(255) << (8 * k);
        return m;
    }
    template <class Top>
    static uint64_t mask(const Top&, long) {
        return ~uint64_t(0);
    }

    uint32_t word(uint32_t a) const {
        if (a < base_ || (a - base_) >> 3 >= words_ || a & 7) {
            std::printf("a bad address on the port: %x\n", a);
            std::exit(1);
        }
        return (a - base_) >> 3;
    }

    uint64_t* mem_;
    uint32_t words_, base_;
    std::deque<uint64_t> beats_;
    std::deque<std::pair<uint32_t, uint64_t>> aw_;  // the word, and the earliest clock of the answer
    std::deque<std::pair<uint64_t, uint64_t>> w_;  // the word and its mask
    unsigned pr_ = 0, pw_ = 0, wait_ = 0;
    uint64_t now_ = 0;
    bool beat_ = false, answer_ = false, errors_ = true;
};
