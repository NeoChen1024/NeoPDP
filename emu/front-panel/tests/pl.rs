//! The layout of tests/panel/pdp1170/ in the PL.

mod common;
#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../../../tests/panel/pdp1170/table.rs"]
mod table;

#[test]
fn the_picture_of_the_pl_is_the_picture_of_the_host() {
    common::the_picture_of_the_pl_is_the_picture_of_the_host(&table::LAYOUT);
}
