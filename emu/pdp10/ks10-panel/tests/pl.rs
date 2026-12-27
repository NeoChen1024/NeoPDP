//! The panel of the KS10 in the PL.

#[path = "../../../common/front-panel/tests/common/mod.rs"]
mod common;

#[test]
fn the_picture_of_the_pl_is_the_picture_of_the_host() {
    common::the_picture_of_the_pl_is_the_picture_of_the_host(&ks10_panel::table::LAYOUT);
}
