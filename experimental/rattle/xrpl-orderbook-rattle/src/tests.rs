//! Run-time tests (Rust dialect: arithmetic is checked at run time, so no proofs here).
//! Each property that `proofs/` states for all inputs is also checked here over small grids.

use crate::crossing::offers_cross;
use crate::fill::{ceil_div, compute_fill, cross_fill, settle};
use crate::quality::{quality_eq, quality_le, quality_lt, wide_mul};

const MAX: u64 = 18_446_744_073_709_551_615;

#[test]
fn wide_mul_never_overflows() {
    assert!(wide_mul(0, MAX) == 0);
    assert!(wide_mul(3, 7) == 21);
    assert!(wide_mul(MAX, MAX) == 340_282_366_920_938_463_426_481_119_284_349_108_225u128);
}

#[test]
fn quality_compares_rates_exactly() {
    // 1/2 vs 2/3
    assert!(quality_le(1, 2, 2, 3));
    assert!(quality_lt(1, 2, 2, 3));
    assert!(!quality_le(2, 3, 1, 2));
    assert!(!quality_eq(1, 2, 2, 3));
    // 2/4 and 1/2 are the same rate
    assert!(quality_le(2, 4, 1, 2));
    assert!(quality_le(1, 2, 2, 4));
    assert!(quality_eq(2, 4, 1, 2));
    assert!(!quality_lt(2, 4, 1, 2));
    // Rates that differ only in the last of 128 bits.
    assert!(quality_lt(MAX - 1, MAX, MAX, MAX));
    assert!(quality_lt(MAX - 1, MAX - 1, MAX, MAX - 1));
    assert!(quality_eq(MAX, MAX, 1, 1));
    assert!(quality_le(MAX, 1, MAX, 1));
    assert!(!quality_lt(MAX, 1, MAX, 1));
}

#[test]
fn quality_is_a_total_preorder_on_a_grid() {
    let n = 7;
    let mut ap = 0;
    while ap < n {
        let mut ag = 0;
        while ag < n {
            assert!(quality_le(ap, ag, ap, ag));
            let mut bp = 0;
            while bp < n {
                let mut bg = 0;
                while bg < n {
                    let ab = quality_le(ap, ag, bp, bg);
                    let ba = quality_le(bp, bg, ap, ag);
                    assert!(ab || ba);
                    assert!(quality_eq(ap, ag, bp, bg) == (ab && ba));
                    assert!(quality_lt(ap, ag, bp, bg) == !ba);
                    let mut cp = 0;
                    while cp < n {
                        let mut cg = 0;
                        while cg < n {
                            if bg > 0 && ab && quality_le(bp, bg, cp, cg) {
                                assert!(quality_le(ap, ag, cp, cg));
                            }
                            cg += 1;
                        }
                        cp += 1;
                    }
                    bg += 1;
                }
                bp += 1;
            }
            ag += 1;
        }
        ap += 1;
    }
    // Without a non-zero middle `gets`, transitivity fails: (1,1) <= (0,0) <= (0,1) but not (1,1) <= (0,1).
    assert!(quality_le(1, 1, 0, 0));
    assert!(quality_le(0, 0, 0, 1));
    assert!(!quality_le(1, 1, 0, 1));
}

#[test]
fn passive_needs_a_strictly_better_rate() {
    // Taker gives up to 100 for 50 (limit rate 2). Maker asks 100 for 50: exactly the limit.
    assert!(offers_cross(100, 50, 50, 100, false));
    assert!(!offers_cross(100, 50, 50, 100, true));
    // Maker asks 99 for 50: strictly better.
    assert!(offers_cross(100, 50, 50, 99, false));
    assert!(offers_cross(100, 50, 50, 99, true));
    // Maker asks 101 for 50: worse.
    assert!(!offers_cross(100, 50, 50, 101, false));
    assert!(!offers_cross(100, 50, 50, 101, true));
    // The same rate at another size.
    assert!(offers_cross(100, 50, 7, 14, false));
    assert!(!offers_cross(100, 50, 7, 14, true));
    // Extremes.
    assert!(offers_cross(MAX, MAX, MAX, MAX, false));
    assert!(!offers_cross(MAX, MAX, MAX, MAX, true));
    assert!(offers_cross(MAX, MAX, MAX, MAX - 1, true));
}

#[test]
fn zero_amounts_never_cross() {
    let mut passive = false;
    let mut round = 0;
    while round < 2 {
        assert!(!offers_cross(0, 5, 5, 5, passive));
        assert!(!offers_cross(5, 0, 5, 5, passive));
        assert!(!offers_cross(5, 5, 0, 5, passive));
        assert!(!offers_cross(5, 5, 5, 0, passive));
        assert!(!offers_cross(0, 0, 0, 0, passive));
        assert!(!offers_cross(MAX, MAX, MAX, 0, passive));
        passive = true;
        round += 1;
    }
}

#[test]
fn crossing_on_a_grid() {
    let n = 8;
    let mut tg = 0;
    while tg < n {
        let mut tp = 0;
        while tp < n {
            let mut mg = 0;
            while mg < n {
                let mut mp = 0;
                while mp < n {
                    let normal = offers_cross(tg, tp, mg, mp, false);
                    let passive = offers_cross(tg, tp, mg, mp, true);
                    let live = tg > 0 && tp > 0 && mg > 0 && mp > 0;
                    assert!(normal == (live && mp * tp <= tg * mg));
                    assert!(passive == (live && mp * tp < tg * mg));
                    assert!(!passive || normal);
                    assert!(normal == (live && quality_le(mp, mg, tg, tp)));
                    assert!(passive == (live && quality_lt(mp, mg, tg, tp)));
                    mp += 1;
                }
                mg += 1;
            }
            tp += 1;
        }
        tg += 1;
    }
}

#[test]
fn ceil_div_rounds_up() {
    assert!(ceil_div(0, 5) == 0);
    assert!(ceil_div(1, 5) == 1);
    assert!(ceil_div(5, 5) == 1);
    assert!(ceil_div(6, 5) == 2);
    assert!(ceil_div(10, 1) == 10);
    let top = 340_282_366_920_938_463_463_374_607_431_768_211_455u128;
    assert!(ceil_div(top, 1) == top);
    assert!(ceil_div(top, top) == 1);
    assert!(ceil_div(top - 1, top) == 1);
    assert!(ceil_div(top, 2) == 170_141_183_460_469_231_731_687_303_715_884_105_728u128);
}

#[test]
fn fill_examples() {
    // Maker sells 50 for 100 (rate 2). Taker wants 20 and can pay 100: gets 20 for 40.
    assert!(compute_fill(100, 20, 50, 100) == (20, 40));
    // Taker wants 80: only 50 are funded, for exactly 100.
    assert!(compute_fill(1000, 80, 50, 100) == (50, 100));
    // Taker wants 20 but has only 30: gets 15 for 30.
    assert!(compute_fill(30, 20, 50, 100) == (15, 30));
    // Maker sells 3 for 10. Taker wants 1: pays ceil(10/3) = 4, never 3.
    assert!(compute_fill(100, 1, 3, 10) == (1, 4));
    // Taker has 3, which buys floor(9/10) = 0, and then pays nothing.
    assert!(compute_fill(3, 1, 3, 10) == (0, 0));
    // Taker has 7: buys floor(21/10) = 2 for ceil(20/3) = 7.
    assert!(compute_fill(7, 3, 3, 10) == (2, 7));
    // Taker has 6: buys floor(18/10) = 1 for ceil(10/3) = 4, keeping 2.
    assert!(compute_fill(6, 3, 3, 10) == (1, 4));
    // Empty sides.
    assert!(compute_fill(10, 10, 0, 10) == (0, 0));
    assert!(compute_fill(10, 10, 10, 0) == (0, 0));
    assert!(compute_fill(0, 10, 10, 10) == (0, 0));
    assert!(compute_fill(10, 0, 10, 10) == (0, 0));
    // Extremes: no overflow.
    assert!(compute_fill(MAX, MAX, MAX, MAX) == (MAX, MAX));
    assert!(compute_fill(MAX, MAX, MAX, 1) == (MAX, 1));
    assert!(compute_fill(MAX, MAX, 1, MAX) == (1, MAX));
    assert!(compute_fill(MAX - 1, MAX, 1, MAX) == (0, 0));
    assert!(compute_fill(1, MAX, MAX, 1) == (MAX, 1));
    assert!(compute_fill(MAX, 1, MAX, MAX - 1) == (1, 1));
}

#[test]
fn fill_properties_on_a_grid() {
    let n = 9;
    let mut tg = 0;
    while tg < n {
        let mut tp = 0;
        while tp < n {
            let mut mg = 0;
            while mg < n {
                let mut mp = 0;
                while mp < n {
                    let (out, inp) = compute_fill(tg, tp, mg, mp);
                    // Funded clamping, and the other three caps.
                    assert!(out <= mg);
                    assert!(out <= tp);
                    assert!(inp <= tg);
                    assert!(inp <= mp);
                    // No value creation, with tight rounding.
                    assert!(out * mp <= inp * mg);
                    if mg > 0 {
                        assert!(inp * mg < out * mp + mg);
                    }
                    assert!((out == 0) == (inp == 0));
                    // Maximal.
                    if mg > 0 && mp > 0 {
                        let want = if tp < mg { tp } else { mg };
                        assert!(out == want || tg * mg < (out + 1) * mp);
                    }
                    // The remainder is no worse an offer.
                    assert!(quality_le(mp - inp, mg - out, mp, mg));
                    // Under crossing the taker's limit holds and one side is used up.
                    let mut passive = false;
                    let mut round = 0;
                    while round < 2 {
                        let crossed = cross_fill(tg, tp, mg, mp, passive);
                        if offers_cross(tg, tp, mg, mp, passive) {
                            assert!(crossed == (out, inp));
                            assert!(out > 0 && inp > 0);
                            assert!(inp * tp <= tg * out);
                            assert!(out == tp || (out == mg && inp == mp));
                        } else {
                            assert!(crossed == (0, 0));
                        }
                        passive = true;
                        round += 1;
                    }
                    mp += 1;
                }
                mg += 1;
            }
            tp += 1;
        }
        tg += 1;
    }
}

#[test]
fn settle_conserves_both_assets() {
    let (out, inp) = compute_fill(100, 20, 50, 100);
    let (tx, ty, mx, my) = settle(100, 5, 7, 50, out, inp);
    assert!((tx, ty, mx, my) == (60, 25, 47, 30));
    assert!(tx + mx == 100 + 7);
    assert!(ty + my == 5 + 50);
    // Extremes: the whole supply changes hands.
    assert!(settle(MAX, 0, 0, MAX, MAX, MAX) == (0, MAX, MAX, 0));
    assert!(settle(3, 4, 5, 6, 0, 0) == (3, 4, 5, 6));
}
