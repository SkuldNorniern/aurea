//! The frames of a decoded image, and which of them shows when.

use std::time::Duration;

use crate::render::Image;

/// What a frame that gives 10 ms or less stays for: such files count on viewers being slow, and
/// browsers do the same.
const HURRIED: Duration = Duration::from_millis(100);

/// A decoded image. A still one is a single frame.
#[derive(Debug)]
pub(super) struct Reel {
    frames: Vec<Image>,
    /// When each frame ends, from the start of a play.
    ends: Vec<Duration>,
    /// How many times it plays, `None` for ever.
    plays: Option<u32>,
}

impl Reel {
    pub(super) fn still(image: Image) -> Self {
        Self {
            frames: vec![image],
            ends: vec![HURRIED],
            plays: Some(1),
        }
    }

    /// `frames` with their delays in ms, at least one, repeated after the first play as
    /// [`aurea_image::Animation::loop_count`] counts.
    pub(super) fn animated(frames: Vec<(Image, u32)>, repeats: Option<u16>) -> Self {
        let mut end = Duration::ZERO;
        let (frames, ends) = frames
            .into_iter()
            .map(|(image, delay_ms)| {
                end += stay(delay_ms);
                (image, end)
            })
            .unzip();
        let plays = match repeats {
            Some(0) => None,
            Some(more) => Some(u32::from(more) + 1),
            None => Some(1),
        };
        Self {
            frames,
            ends,
            plays,
        }
    }

    pub(super) fn first(&self) -> &Image {
        &self.frames[0]
    }

    pub(super) fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }

    /// The frame that shows after `played`, and how long until the next one. `None` once the last
    /// play ended, which leaves the last frame.
    pub(super) fn at(&self, played: Duration) -> (&Image, Option<Duration>) {
        let last = self.frames.len() - 1;
        let total = self.ends[last];
        let done = played.as_nanos() / total.as_nanos();
        if last == 0 || self.plays.is_some_and(|plays| done >= u128::from(plays)) {
            return (&self.frames[last], None);
        }
        let nanos = u64::try_from(played.as_nanos() % total.as_nanos()).unwrap_or(0);
        let within = Duration::from_nanos(nanos);
        let index = self.ends.partition_point(|end| *end <= within);
        (&self.frames[index], Some(self.ends[index] - within))
    }

    /// Pixel bytes held.
    pub(super) fn bytes(&self) -> usize {
        self.frames.iter().map(|frame| frame.data.len()).sum()
    }
}

fn stay(delay_ms: u32) -> Duration {
    if delay_ms <= 10 {
        HURRIED
    } else {
        Duration::from_millis(u64::from(delay_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reel(repeats: Option<u16>) -> Reel {
        let frames =
            [1, 2, 3].map(|side| (Image::new((side, 1), vec![255; 4 * side as usize]), 50));
        Reel::animated(frames.to_vec(), repeats)
    }

    fn shown(reel: &Reel, ms: u64) -> (u32, Option<u64>) {
        let (image, next) = reel.at(Duration::from_millis(ms));
        let next = next.map(|next| u64::try_from(next.as_millis()).expect("short"));
        (image.width, next)
    }

    #[test]
    fn a_loop_starts_over_and_asks_for_the_next_frame() {
        let reel = reel(Some(0));
        assert_eq!(shown(&reel, 0), (1, Some(50)));
        assert_eq!(shown(&reel, 60), (2, Some(40)));
        assert_eq!(shown(&reel, 150 * 1000), (1, Some(50)));
    }

    #[test]
    fn after_its_last_play_the_last_frame_stays() {
        let reel = reel(Some(1));
        assert_eq!(shown(&reel, 150), (1, Some(50)), "one repeat");
        assert_eq!(shown(&reel, 300), (3, None));
    }
}
