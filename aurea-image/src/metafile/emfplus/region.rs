//! EMF+ regions: a tree of rectangles and paths, reduced to clip paths.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use super::super::player::Player;
use super::super::read::{f32le, u32le};
use super::super::target::{FillRule, Path};
use super::path::{self, Wp};
use alloc::boxed::Box;
use alloc::vec::Vec;

/// Deepest and largest tree read.
const MAX_DEPTH: u32 = 32;
const MAX_NODES: usize = 4096;
/// An edge far outside any output.
const FAR: f64 = 1.0e6;

pub(super) enum Node {
    Rect([f64; 4]),
    Path(Wp),
    Empty,
    Infinite,
    /// And, or, xor, exclude (left without right) or complement (right without left).
    Op(u32, Box<Node>, Box<Node>),
}

pub(super) fn parse(d: &[u8]) -> Option<Node> {
    let mut at = 8;
    let mut budget = MAX_NODES;
    node(d, &mut at, 0, &mut budget)
}

fn node(d: &[u8], at: &mut usize, depth: u32, budget: &mut usize) -> Option<Node> {
    *budget = budget.checked_sub(1)?;
    if depth > MAX_DEPTH {
        return None;
    }
    let ty = u32le(d, *at)?;
    *at += 4;
    Some(match ty {
        1..=5 => {
            let left = node(d, at, depth + 1, budget)?;
            let right = node(d, at, depth + 1, budget)?;
            Node::Op(ty, Box::new(left), Box::new(right))
        }
        0x1000_0000 => {
            let r = [0, 4, 8, 12].map(|o| f32le(d, *at + o).map(f64::from));
            *at += 16;
            Node::Rect([r[0]?, r[1]?, r[2]?, r[3]?])
        }
        0x1000_0001 => {
            let size = u32le(d, *at)? as usize;
            let data = d.get(*at + 4..(*at + 4).checked_add(size)?)?;
            *at += 4 + size;
            Node::Path(path::parse(data)?)
        }
        0x1000_0002 => Node::Empty,
        0x1000_0003 => Node::Infinite,
        _ => return None,
    })
}

/// The region as clip paths in output pixels, every one of which a point must be inside.
pub(super) fn to_paths(n: &Node, p: &Player<'_>) -> Vec<Path> {
    match n {
        Node::Rect(r) => alloc::vec![Wp::rect(r[0], r[1], r[2], r[3]).to_output(p)],
        Node::Path(wp) => {
            let mut out = wp.to_output(p);
            out.fill_rule = FillRule::EvenOdd;
            alloc::vec![out]
        }
        Node::Empty => alloc::vec![Wp::rect(0.0, 0.0, 0.0, 0.0).to_output(p)],
        Node::Infinite => alloc::vec![Wp::rect(-FAR, -FAR, 2.0 * FAR, 2.0 * FAR).to_output(p)],
        Node::Op(op, l, r) => {
            let (a, b) = (to_paths(l, p), to_paths(r, p));
            match op {
                1 => a.into_iter().chain(b).collect(),
                2 => join(a, b, FillRule::NonZero),
                3 => join(a, b, FillRule::EvenOdd),
                4 => match outside(&b) {
                    Some(c) => a.into_iter().chain([c]).collect(),
                    None => a,
                },
                _ => match outside(&a) {
                    Some(c) => b.into_iter().chain([c]).collect(),
                    None => b,
                },
            }
        }
    }
}

/// One path covering both, when each is a single path.
fn join(a: Vec<Path>, b: Vec<Path>, rule: FillRule) -> Vec<Path> {
    match (a.as_slice(), b.as_slice()) {
        ([x], [y]) => {
            let mut both = x.clone();
            both.segments.extend_from_slice(&y.segments);
            both.fill_rule = rule;
            alloc::vec![both]
        }
        _ => a,
    }
}

/// What a single path leaves out, as a path.
fn outside(list: &[Path]) -> Option<Path> {
    match list {
        [one] => Some(Player::complement(one)),
        _ => None,
    }
}
