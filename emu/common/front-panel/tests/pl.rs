//! The layout of the PDP-11/70 in the PL.

mod common;
#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../../../pdp11/kb11-panel/src/table.rs"]
mod table;

#[test]
fn the_picture_of_the_pl_is_the_picture_of_the_host() {
    common::the_picture_of_the_pl_is_the_picture_of_the_host(&table::LAYOUT);
}
