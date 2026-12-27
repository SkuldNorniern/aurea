//! Plays a WebM or MP4 file, or a stream. H.264 and VP9 need `--features zengpu`.
//! Run with `cargo run --release --example video_player -- clip.webm`, or the address of an
//! HLS or DASH stream, which is loaded with `curl`.
//!
//! S shows the next subtitles, and L plays the sound in the next language.

use std::env;
use std::mem::take;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use aurea::app::{self, App, WindowOptions};
use aurea::media::{Error, Loader, Request, Response, Stream, Tracks};
use aurea::task::Task;
use aurea::ui::{Button, Label, Slider, Ui, Video, VideoState};
use aurea::{AureaResult, KeyCode, Rect, files};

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
    /// What the video plays, when that is a stream.
    stream: Option<Stream>,
    picking: Option<Task<Vec<PathBuf>>>,
    /// Plays on when the slider is let go.
    resume: bool,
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
                self.stream = None;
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
            let at = Rect::new(216.0, row, area.width - 330.0, tall);
            seek_bar(ui, at, video, length, &mut self.resume)?;
        }
        for (key, _) in ui.keys() {
            match key {
                KeyCode::S => self.next_subtitles(video),
                KeyCode::L => self.next_language(video),
                _ => {}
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

impl Player {
    /// The next track of subtitles, and none after the last.
    fn next_subtitles(&self, video: &Video) {
        let next = |now: Option<usize>, tracks: &Tracks| {
            let next = now.map_or(0, |index| index + 1);
            (next < tracks.subtitles.len()).then_some(next)
        };
        match &self.stream {
            Some(it) => it.set_subtitle_track(next(it.subtitle_track(), &it.tracks())),
            None => video.set_subtitle_track(next(video.subtitle_track(), &video.tracks())),
        }
    }

    /// The sound in the next language.
    fn next_language(&self, video: &Video) {
        let next = |now: usize, tracks: &Tracks| (now + 1) % tracks.sounds.len().max(1);
        match &self.stream {
            Some(it) => it.set_sound_track(next(it.sound_track(), &it.tracks())),
            None => video.set_sound_track(next(video.sound_track(), &video.tracks())),
        }
    }
}

/// `resume` keeps whether the video plays on when the knob is let go.
fn seek_bar(
    ui: &mut Ui<'_, Id>,
    at: Rect,
    video: &Video,
    length: Duration,
    resume: &mut bool,
) -> AureaResult<()> {
    let mut place = video.position().as_secs_f32();
    let slider = Slider::new(&mut place, 0.0..=length.as_secs_f32()).show(ui, Id::Place, at)?;
    // a playing video moves on from under the knob
    if slider.held && !video.is_paused() && !video.is_ended() {
        video.pause();
        *resume = true;
    }
    if slider.changed {
        video.seek(Duration::from_secs_f32(place));
    }
    // let go at the end, it stays there
    if !slider.held && take(resume) && !video.is_ended() && place < length.as_secs_f32() - 0.05 {
        video.play();
    }
    Ok(())
}

struct Curl;

impl Loader for Curl {
    fn load(&mut self, request: &Request) -> Result<Response, Error> {
        let mut curl = Command::new("curl");
        curl.args(["--silent", "--fail", "--max-time", "20"]);
        if let Some(range) = &request.range {
            curl.arg("--range")
                .arg(format!("{}-{}", range.start, range.end - 1));
        }
        let output = curl.arg("--url").arg(&request.url).output();
        match output {
            Ok(output) if output.status.success() => Ok(Response::new(output.stdout)),
            _ => Err(Error::NotLoaded),
        }
    }
}

fn main() -> AureaResult<()> {
    let name = env::args_os().nth(1);
    let url = name.as_ref().and_then(|name| name.to_str());
    let url = url.filter(|url| url.contains("://"));
    let stream = url.map(|url| Stream::open(url, Curl));
    let video = match &stream {
        Some(stream) => Some(Video::from_media(stream.source())),
        None => name.map(Video::from_path),
    };
    app::run(Player {
        video,
        stream,
        picking: None,
        resume: false,
    })
}
