//! Work that is done on several threads, where there are any.

#[cfg(not(feature = "threads"))]
mod alone;
#[cfg(feature = "threads")]
mod shared;

#[cfg(not(feature = "threads"))]
pub(crate) use alone::{Giver, Taker, each, pipe, threads};
#[cfg(feature = "threads")]
pub(crate) use shared::{Giver, Taker, each, pipe, threads};

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;
    use crate::Error;

    #[test]
    fn jobs_are_all_done_and_hand_on_to_later_ones() {
        const COUNT: usize = 40;
        for _ in 0..50 {
            let pipes = (0..COUNT).map(|_| pipe());
            let (givers, takers): (Vec<_>, Vec<_>) = pipes.unzip();
            let before = [None].into_iter().chain(takers.into_iter().map(Some));
            let jobs = givers.into_iter().zip(before).enumerate().collect();
            let sums = each(jobs, 4, |(at, (giver, before))| {
                let before: Option<usize> = before.map_or(Some(0), |taker| taker.take());
                let sum = before.ok_or(Error::Damaged)? + at;
                giver.give(sum);
                Ok(sum)
            });
            let mut sums = sums.unwrap();
            sums.sort_unstable();
            let want = (0..COUNT).map(|at| at * (at + 1) / 2);
            assert!(sums.into_iter().eq(want));
        }
    }

    #[test]
    fn one_job_that_fails_fails_all() {
        let jobs = (0..100).collect();
        let done = each(jobs, 4, |at| {
            if at == 50 {
                Err(Error::Damaged)
            } else {
                Ok(at)
            }
        });
        assert!(matches!(done, Err(Error::Damaged)));
    }
}
