//! Plays a WebM (VP8) or MP4 (H.264, with `--features zengpu`) file.
//! Run with `cargo run --release --example video_player -- clip.webm`.

use std::env;
use std::path::PathBuf;
use std::time::Duration;

use aurea::app::{self, App, WindowOptions};
use aurea::task::Task;
use aurea::ui::{Button, Label, Slider, Ui, Video, VideoState};
use aurea::{AureaResult, Rect, files};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Id {
    Video,
    Open,
    Play,
    Place,
    Volume,
}

#[derive(Default)]
struct Player {
    video: Option<Video>,
    picking: Option<Task<Vec<PathBuf>>>,
}

impl App<Id> for Player {
    fn options(&self) -> WindowOptions {
        WindowOptions::new().title("Video player").size((800, 520))
    }

    fn draw(&mut self, ui: &mut Ui<'_, Id>, area: Rect) -> AureaResult<()> {
        if let Some(task) = &self.picking
            && let Some(paths) = task.try_take()
        {
            if let Some(path) = paths.first() {
                self.video = Some(Video::from_path(path));
            }
            self.picking = None;
        }

        let tall = ui.theme.control_height;
        let row = area.height - tall - 12.0;
        let open = Rect::new(12.0, row, 90.0, tall);
        if Button::new("Open...").show(ui, Id::Open, open)?.clicked {
            self.picking = Some(files::open_many(&[], None)?);
        }
        let Some(video) = &self.video else {
            return Ok(());
        };
        video.show(ui, Id::Video, Rect::new(0.0, 0.0, area.width, row - 12.0))?;
        if let VideoState::Failed(error) = video.state() {
            let at = Rect::new(114.0, row, area.width - 126.0, tall);
            let text = error.to_string();
            return Label::new(&text, ui.theme.palette.danger).paint(ui, at);
        }

        let stopped = video.is_paused() || video.is_ended();
        let label = if stopped { "Play" } else { "Pause" };
        let play = Rect::new(114.0, row, 90.0, tall);
        if Button::new(label).show(ui, Id::Play, play)?.clicked {
            if stopped { video.play() } else { video.pause() }
        }
        if let Some(length) = video.duration() {
            let mut place = video.position().as_secs_f32();
            let at = Rect::new(216.0, row, area.width - 330.0, tall);
            let slider = Slider::new(&mut place, 0.0..=length.as_secs_f32());
            if slider.show(ui, Id::Place, at)?.changed {
                video.seek(Duration::from_secs_f32(place));
            }
        }
        let mut volume = video.volume();
        let at = Rect::new(area.width - 102.0, row, 90.0, tall);
        let slider = Slider::new(&mut volume, 0.0..=1.0);
        if slider.show(ui, Id::Volume, at)?.changed {
            video.set_volume(volume);
        }
        Ok(())
    }
}

fn main() -> AureaResult<()> {
    let video = env::args_os().nth(1).map(Video::from_path);
    app::run(Player {
        video,
        picking: None,
    })
}
