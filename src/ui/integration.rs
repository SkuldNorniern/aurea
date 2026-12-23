//! Contracts shared by applications embedding editors and custom controls.

#[cfg(feature = "ui-text-edit")]
use super::TextArea;
use super::rig::Rig;
use super::widget::scroll::wheel_line_pixels;
use super::{Button, Response, ScrollArea, ScrollStyle, Slider, Stepper, TextField, Ui};
use crate::render::{Color, Point, Rect, Renderer};
use crate::window::{KeyCode, Modifiers, ScrollPhase, WindowEvent};

/// The rig these tests share: a 240 by 160 canvas.
fn rig() -> Rig {
    Rig::new(240, 160)
}

fn nested(ui: &mut Ui<'_, u8>, outer: &mut f32, inner: &mut f32) -> (f32, f32) {
    let style = ScrollStyle {
        step: 20.0,
        smooth: false,
        ..ScrollStyle::new(ui.theme)
    };
    ScrollArea::new(outer, 400.0)
        .style(style)
        .show(
            ui,
            1,
            Rect::new(0.0, 0.0, 220.0, 100.0),
            |ui, content, _| {
                ScrollArea::new(inner, 90.0).style(style).show(
                    ui,
                    2,
                    Rect::new(content.x, content.y, 180.0, 60.0),
                    |_, _, _| Ok(()),
                )?;
                Ok(())
            },
        )
        .expect("nested scroll");
    let left = ui.scroll_delta();
    (left.x, left.y)
}

#[test]
fn inner_scroll_consumes_first_and_only_its_distance() {
    let mut rig = rig();
    let (mut outer, mut inner) = (0.0, 0.0);
    rig.frame(|ui| nested(ui, &mut outer, &mut inner));
    rig.wheel(40.0, 30.0, 2.0, -2.0);
    let remaining = rig.frame(|ui| nested(ui, &mut outer, &mut inner));
    assert_eq!((inner, outer), (30.0, 10.0));
    assert_eq!(
        remaining,
        (2.0 * wheel_line_pixels(), 0.0),
        "horizontal input survives vertical scrolling, in pixels"
    );
    assert!(
        rig.state.wants_frame(),
        "post-order movement must request its paint"
    );
    rig.frame(|ui| nested(ui, &mut outer, &mut inner));
    rig.wheel(40.0, 30.0, 0.0, 1.0);
    rig.frame(|ui| nested(ui, &mut outer, &mut inner));
    assert_eq!(
        (inner, outer),
        (10.0, 10.0),
        "child also gets first use going up"
    );
}

fn sideways_nested(ui: &mut Ui<'_, u8>, outer: &mut f32, inner: &mut f32) -> (f32, f32) {
    let style = ScrollStyle {
        step: 20.0,
        smooth: false,
        ..ScrollStyle::new(ui.theme)
    };
    let (mut outer_y, mut inner_y) = (0.0, 0.0);
    ScrollArea::new(&mut outer_y, 0.0)
        .sideways(outer, 400.0)
        .style(style)
        .show(
            ui,
            1,
            Rect::new(0.0, 0.0, 220.0, 100.0),
            |ui, content, _| {
                ScrollArea::new(&mut inner_y, 0.0)
                    .sideways(inner, 210.0)
                    .style(style)
                    .show(
                        ui,
                        2,
                        Rect::new(content.x, content.y, 180.0, 60.0),
                        |_, _, _| Ok(()),
                    )?;
                Ok(())
            },
        )
        .expect("sideways nested scroll");
    let left = ui.scroll_delta();
    (left.x, left.y)
}

#[test]
fn sideways_inner_scroll_takes_its_distance_and_passes_the_rest_right() {
    let mut rig = rig();
    let (mut outer, mut inner) = (0.0, 0.0);
    rig.frame(|ui| sideways_nested(ui, &mut outer, &mut inner));
    rig.wheel(40.0, 30.0, 2.0, 0.0);
    let remaining = rig.frame(|ui| sideways_nested(ui, &mut outer, &mut inner));
    assert_eq!(
        (inner, outer),
        (30.0, 10.0),
        "inner fills its 30, outer takes the rest"
    );
    assert_eq!(remaining, (0.0, 0.0));
    rig.frame(|ui| sideways_nested(ui, &mut outer, &mut inner));
    rig.wheel(40.0, 30.0, -1.0, 0.0);
    rig.frame(|ui| sideways_nested(ui, &mut outer, &mut inner));
    assert_eq!((inner, outer), (10.0, 10.0), "left goes to the inner first");
}

fn slider_in_scroll(ui: &mut Ui<'_, u8>, offset: &mut f32, value: &mut f32, enabled: bool) {
    let style = ScrollStyle {
        step: 20.0,
        smooth: false,
        ..ScrollStyle::new(ui.theme)
    };
    ScrollArea::new(offset, 300.0)
        .style(style)
        .show(
            ui,
            1,
            Rect::new(0.0, 0.0, 220.0, 100.0),
            |ui, content, _| {
                Slider::new(value, 0.0..=10.0)
                    .step(1.0)
                    .enabled(enabled)
                    .show(ui, 2, Rect::new(content.x, content.y, 180.0, 24.0))?;
                Ok(())
            },
        )
        .expect("slider scroll");
}

#[test]
fn a_slider_handles_wheel_before_its_parent_and_disabled_controls_pass_it_on() {
    let mut rig = rig();
    let (mut offset, mut value) = (0.0, 1.0);
    rig.frame(|ui| slider_in_scroll(ui, &mut offset, &mut value, true));
    rig.wheel(40.0, 12.0, 0.0, -2.0);
    rig.frame(|ui| slider_in_scroll(ui, &mut offset, &mut value, true));
    assert_eq!(
        (value, offset),
        (0.0, 20.0),
        "unused notch bubbles at the range end"
    );
    offset = 0.0;
    value = 5.0;
    rig.frame(|ui| slider_in_scroll(ui, &mut offset, &mut value, false));
    rig.wheel(40.0, 12.0, 0.0, -1.0);
    rig.frame(|ui| slider_in_scroll(ui, &mut offset, &mut value, false));
    assert_eq!((value, offset), (5.0, 20.0));
}

#[test]
fn measured_layout_recomputes_overflow_on_resize() {
    let mut rig = rig();
    let mut offset = 120.0;
    for (width, expected) in [(80.0, 100.0), (160.0, 0.0)] {
        let mut measures = 0;
        let mut draws = 0;
        rig.frame(|ui| {
            ScrollArea::measured(&mut offset)
                .show_measured(
                    ui,
                    1,
                    Rect::new(0.0, 0.0, width, 100.0),
                    |_, available| {
                        measures += 1;
                        Ok((if available < 100.0 { 200.0 } else { 80.0 }, available))
                    },
                    |_, content, _, measured_width| {
                        assert_eq!(measured_width, width);
                        draws += 1;
                        Ok(content.height)
                    },
                )
                .expect("measured");
        });
        assert_eq!(offset, expected);
        assert_eq!((measures, draws), (1, 1));
    }
}

fn editor(ui: &mut Ui<'_, u8>, text: &mut String, multiline: bool, enabled: bool) -> Response {
    let rect = Rect::new(0.0, 0.0, 160.0, 40.0);
    #[cfg(feature = "ui-text-edit")]
    if multiline {
        return TextArea::new(text)
            .enabled(enabled)
            .commit_on_blur(true)
            .show(ui, 1, rect)
            .expect("editor");
    }
    #[cfg(not(feature = "ui-text-edit"))]
    let _ = multiline;
    TextField::new(text)
        .enabled(enabled)
        .commit_on_blur(true)
        .show(ui, 1, rect)
        .expect("editor")
}

#[test]
fn text_commits_before_a_dependent_button_action_in_the_same_batch() {
    for multiline in [false, true] {
        let mut rig = rig();
        let mut text = String::new();
        let mut events = Vec::new();
        let mut draw = |ui: &mut Ui<'_, u8>| {
            let response = editor(ui, &mut text, multiline, true);
            if response.committed {
                events.push("commit");
            }
            if Button::new("Apply")
                .show(ui, 2, Rect::new(0.0, 70.0, 120.0, 30.0))
                .expect("button")
                .clicked
            {
                events.push("apply");
            }
            response
        };
        rig.frame(&mut draw);
        rig.state.focus(1, 0);
        assert!(rig.frame(&mut draw).editing_started);
        assert!(!rig.frame(&mut draw).editing_started);
        rig.state
            .handle(&WindowEvent::TextInput { text: "new".into() });
        rig.click(30.0, 80.0);
        let response = rig.frame(&mut draw);
        assert!(response.changed && response.focus_lost && response.committed);
        assert!(!rig.frame(&mut draw).focus_lost);
        assert_eq!(events, ["commit", "apply"]);
        assert_eq!(text, "new");
    }
}

#[test]
fn submission_does_not_commit_again_on_blur_and_escape_does_not_commit() {
    let mut rig = rig();
    let mut text = String::new();
    rig.frame(|ui| editor(ui, &mut text, false, true));
    rig.state.focus(1, 0);
    rig.state
        .handle(&WindowEvent::TextInput { text: "one".into() });
    rig.frame(|ui| editor(ui, &mut text, false, true));
    rig.key(KeyCode::Enter);
    let submitted = rig.frame(|ui| editor(ui, &mut text, false, true));
    assert!(submitted.submitted && submitted.committed);
    rig.state.clear_focus();
    let blurred = rig.frame(|ui| editor(ui, &mut text, false, true));
    assert!(blurred.focus_lost && !blurred.committed);
    rig.state.focus(1, 0);
    rig.state
        .handle(&WindowEvent::TextInput { text: "two".into() });
    rig.key(KeyCode::Escape);
    let cancelled = rig.frame(|ui| editor(ui, &mut text, false, true));
    assert!(cancelled.cancelled && cancelled.focus_lost && !cancelled.committed);
    assert!(!cancelled.focused);
}

/// A field scrolled out of a list for a few frames, then back.
#[test]
fn a_field_that_leaves_the_frame_keeps_its_undo_and_commits_when_back() {
    let apple = cfg!(any(target_os = "macos", target_os = "ios"));
    let command = Modifiers {
        ctrl: !apple,
        meta: apple,
        ..Modifiers::default()
    };
    let mut rig = rig();
    let mut text = String::new();
    rig.frame(|ui| editor(ui, &mut text, false, true));
    rig.state.focus(1, 0);
    rig.state
        .handle(&WindowEvent::TextInput { text: "ab".into() });
    rig.frame(|ui| editor(ui, &mut text, false, true));
    assert_eq!(text, "ab");
    for _ in 0..3 {
        rig.frame(|_| ());
    }
    let back = rig.frame(|ui| editor(ui, &mut text, false, true));
    assert!(back.focus_lost && back.committed, "the dirty draft commits");
    rig.state.focus(1, 0);
    rig.frame(|ui| editor(ui, &mut text, false, true));
    rig.state.handle(&WindowEvent::KeyInput {
        key: KeyCode::Z,
        pressed: true,
        modifiers: command,
    });
    rig.frame(|ui| editor(ui, &mut text, false, true));
    assert_eq!(text, "", "the typing undoes");
}

/// An app's own editor: it takes text through `Ui::typed`, and the app's shortcuts keep working.
#[test]
fn a_typing_widget_gets_text_and_keeps_shortcuts() {
    use super::{Sense, TypedInput};
    let mut rig = rig();
    let area = Rect::new(0.0, 0.0, 100.0, 40.0);
    rig.frame(|ui| ui.interact(1, 0, area, Sense::Typing, true));
    rig.state.focus(1, 0);
    rig.frame(|ui| ui.interact(1, 0, area, Sense::Typing, true));
    assert!(!rig.state.is_text_focused(), "shortcuts stay with the app");
    rig.key(KeyCode::Left);
    rig.state.handle(&WindowEvent::ImePreedit {
        text: "ㅎ".into(),
        cursor: Some(1),
    });
    rig.state
        .handle(&WindowEvent::TextInput { text: "한".into() });
    let typed: Vec<String> = rig.frame(|ui| {
        ui.interact(1, 0, area, Sense::Typing, true);
        ui.typed()
            .map(|t| match t {
                TypedInput::Key(key, _) => format!("{key:?}"),
                TypedInput::Text(text) => format!("text {text}"),
                TypedInput::Preedit(text, _) => format!("preedit {text}"),
                TypedInput::Select(from, to) => format!("select {from} {to}"),
            })
            .collect()
    });
    assert_eq!(typed, ["Left", "preedit ㅎ", "text 한"]);
}

#[test]
fn an_input_method_replaces_and_deletes_typed_text() {
    for multiline in [false, true] {
        let mut rig = rig();
        let mut text = "나는 한국".to_string();
        rig.frame(|ui| editor(ui, &mut text, multiline, true));
        rig.state.focus(1, 0);
        rig.frame(|ui| editor(ui, &mut text, multiline, true));
        rig.key(KeyCode::End);
        rig.state
            .handle(&WindowEvent::ImeSelect { from: -2, to: 0 });
        rig.state.handle(&WindowEvent::TextInput {
            text: "韓國".into(),
        });
        rig.frame(|ui| editor(ui, &mut text, multiline, true));
        assert_eq!(text, "나는 韓國");
        rig.state
            .handle(&WindowEvent::ImeSelect { from: -1, to: 0 });
        rig.state
            .handle(&WindowEvent::TextInput { text: "".into() });
        rig.frame(|ui| editor(ui, &mut text, multiline, true));
        assert_eq!(text, "나는 韓");
    }
}

#[test]
fn tab_follows_the_order_the_app_set() {
    use super::Sense;
    let mut rig = rig();
    let draw = |ui: &mut Ui<'_, u8>| {
        for (id, place) in [(1, 2), (2, 1), (3, 1), (4, 0)] {
            ui.set_tab_order(place);
            let rect = Rect::new(20.0 * f32::from(id), 0.0, 10.0, 10.0);
            ui.interact(id, 0, rect, Sense::Click, true);
        }
    };
    rig.frame(draw);
    let mut visited = Vec::new();
    for _ in 0..5 {
        rig.key(KeyCode::Tab);
        rig.frame(draw);
        visited.extend(rig.state.focus.map(|key| key.id));
    }
    assert_eq!(visited, [4, 2, 3, 1, 4]);
}

#[test]
fn disabling_an_editor_rejects_queued_text_without_committing() {
    for multiline in [false, true] {
        let mut rig = rig();
        let mut text = "saved".to_string();
        rig.frame(|ui| editor(ui, &mut text, multiline, true));
        rig.state.focus(1, 0);
        rig.frame(|ui| editor(ui, &mut text, multiline, true));
        rig.state.handle(&WindowEvent::TextInput {
            text: "discard".into(),
        });
        let response = rig.frame(|ui| editor(ui, &mut text, multiline, false));
        assert_eq!(text, "saved");
        assert!(response.focus_lost && !response.changed && !response.committed);
    }
}

#[test]
fn custom_tracks_obey_nested_clips_and_restore_drawing_state() {
    let mut rig = rig();
    let mut value = 0.5;
    rig.frame(|ui| {
        ui.clipped(Rect::new(20.0, 0.0, 60.0, 24.0), |ui| {
            Slider::new(&mut value, 0.0..=1.0).show_with_track(
                ui,
                1,
                Rect::new(0.0, 0.0, 220.0, 24.0),
                |ui, track| {
                    assert!(track.enabled);
                    assert_eq!(track.rect.height, 4.0);
                    ui.fill(Rect::new(0.0, 0.0, 240.0, 160.0), Color::rgb(255, 0, 0))?;
                    ui.ctx.set_alpha(0.1)
                },
            )?;
            Ok(())
        })
        .expect("clipped track");
        ui.fill(Rect::new(100.0, 30.0, 10.0, 10.0), Color::rgb(0, 255, 0))
            .expect("sentinel");
    });
    let out = rig.raster.frame_output().expect("pixels");
    let pixel = |x: usize, y: usize| &out.bytes()[(y * 240 + x) * 4..(y * 240 + x) * 4 + 4];
    assert_eq!(pixel(30, 12), [0, 0, 255, 255]);
    assert_eq!(pixel(30, 3), [0, 0, 0, 0], "track clip");
    assert_eq!(pixel(100, 12), [0, 0, 0, 0], "parent clip");
    assert_eq!(pixel(105, 35), [0, 255, 0, 255], "alpha and clip restored");
}

#[test]
fn custom_track_keeps_native_keyboard_input_and_disabled_opacity() {
    let mut rig = rig();
    let mut value = 0.5;
    let mut draw = |ui: &mut Ui<'_, u8>, enabled| {
        Slider::new(&mut value, 0.0..=1.0)
            .step(0.1)
            .enabled(enabled)
            .show_with_track(ui, 1, Rect::new(0.0, 0.0, 220.0, 24.0), |ui, track| {
                if !enabled {
                    assert!(track.opacity < 1.0);
                }
                ui.fill(track.rect, Color::rgb(255, 0, 0))
            })
            .expect("custom slider")
    };
    rig.frame(|ui| draw(ui, true));
    rig.state.focus(1, 0);
    rig.key(KeyCode::Right);
    assert!(rig.frame(|ui| draw(ui, true)).changed);
    rig.key(KeyCode::Right);
    assert!(!rig.frame(|ui| draw(ui, false)).changed);
    assert!((value - 0.6).abs() < 0.0001);
}

#[test]
#[cfg(feature = "ui-text-edit")]
fn a_text_area_passes_wheel_to_its_parent_only_when_it_cannot_scroll() {
    for (text, expected) in [("short".to_string(), 20.0), ("line\n".repeat(40), 0.0)] {
        let mut rig = rig();
        let mut offset = 0.0;
        let mut text = text;
        let mut draw = |ui: &mut Ui<'_, u8>| {
            let style = ScrollStyle {
                step: 20.0,
                smooth: false,
                ..ScrollStyle::new(ui.theme)
            };
            ScrollArea::new(&mut offset, 300.0)
                .style(style)
                .show(
                    ui,
                    1,
                    Rect::new(0.0, 0.0, 220.0, 100.0),
                    |ui, content, _| {
                        TextArea::new(&mut text).show(
                            ui,
                            2,
                            Rect::new(content.x, content.y, 180.0, 60.0),
                        )?;
                        Ok(())
                    },
                )
                .expect("text scroll");
        };
        rig.frame(&mut draw);
        rig.wheel(40.0, 30.0, 0.0, -1.0);
        rig.frame(&mut draw);
        assert_eq!(offset, expected);
    }
}

#[test]
fn blur_commit_is_opt_in() {
    let mut rig = rig();
    let mut text = String::new();
    let mut draw = |ui: &mut Ui<'_, u8>| {
        TextField::new(&mut text)
            .show(ui, 1, Rect::new(0.0, 0.0, 160.0, 30.0))
            .expect("default field")
    };
    rig.frame(&mut draw);
    rig.state.focus(1, 0);
    rig.state.handle(&WindowEvent::TextInput {
        text: "draft".into(),
    });
    rig.frame(&mut draw);
    rig.state.clear_focus();
    let response = rig.frame(&mut draw);
    assert!(response.focus_lost && !response.committed && !response.submitted);
}

#[test]
fn a_stepper_at_its_limit_leaves_wheel_input_for_the_parent() {
    for (initial, delta, expected) in [
        (0.0, -1.0, (0.0, 20.0)),
        (1.0, -3.0, (0.0, 40.0)),
        (5.0, -2.0, (3.0, 0.0)),
    ] {
        let mut rig = rig();
        let (mut value, mut offset) = (initial, 0.0);
        let mut draw = |ui: &mut Ui<'_, u8>| {
            let style = ScrollStyle {
                step: 20.0,
                smooth: false,
                ..ScrollStyle::new(ui.theme)
            };
            ScrollArea::new(&mut offset, 300.0)
                .style(style)
                .show(
                    ui,
                    1,
                    Rect::new(0.0, 0.0, 220.0, 100.0),
                    |ui, content, _| {
                        Stepper::new(&mut value, 0.0..=10.0).show(
                            ui,
                            2,
                            Rect::new(content.x, content.y, 180.0, 24.0),
                        )?;
                        Ok(())
                    },
                )
                .expect("stepper scroll");
            let left = ui.scroll_delta();
            (left.x, left.y)
        };
        rig.frame(&mut draw);
        rig.wheel(12.0, 12.0, 2.0, delta);
        let remaining = rig.frame(&mut draw);
        assert_eq!(
            remaining,
            (2.0 * wheel_line_pixels(), 0.0),
            "preserve the horizontal axis"
        );
        assert_eq!((value, offset), expected);
    }
}

#[test]
fn typing_after_a_click_or_tab_survives_until_the_next_frame() {
    for by_tab in [false, true] {
        let mut rig = rig();
        let mut text = String::new();
        rig.frame(|ui| editor(ui, &mut text, false, true));
        if by_tab {
            rig.key(KeyCode::Tab);
        } else {
            rig.click(30.0, 20.0);
        }
        let input = rig.state.handle_input(&WindowEvent::TextInput {
            text: "first".into(),
        });
        assert!(input.consumed && input.redraw);
        let response = rig.frame(|ui| editor(ui, &mut text, false, true));
        assert_eq!(text, "first");
        assert!(response.editing_started && response.changed);
    }
}

#[test]
fn a_queued_click_can_focus_a_slider_for_keyboard_input() {
    let mut rig = rig();
    let mut value = 0.0;
    let mut draw = |ui: &mut Ui<'_, u8>| {
        Slider::new(&mut value, 0.0..=1.0)
            .step(0.1)
            .show(ui, 1, Rect::new(0.0, 0.0, 220.0, 24.0))
            .expect("slider")
    };
    rig.frame(&mut draw);
    rig.click(9.0, 12.0);
    let input = rig.state.handle_input(&WindowEvent::KeyInput {
        key: KeyCode::Right,
        pressed: true,
        modifiers: Modifiers::default(),
    });
    assert!(input.consumed && input.redraw);
    assert!(rig.frame(&mut draw).changed);
    assert!((value - 0.1).abs() < 0.0001);
}

#[test]
fn clicking_outside_an_editor_leaves_following_text_for_the_application() {
    let mut rig = rig();
    let mut text = String::new();
    rig.frame(|ui| editor(ui, &mut text, false, true));
    rig.state.focus(1, 0);
    rig.frame(|ui| editor(ui, &mut text, false, true));
    rig.click(230.0, 150.0);
    let input = rig.state.handle_input(&WindowEvent::TextInput {
        text: "outside".into(),
    });
    assert!(!input.consumed);
    rig.frame(|ui| editor(ui, &mut text, false, true));
    assert!(text.is_empty());
}

#[test]
fn losing_window_focus_cancels_queued_keyboard_activation() {
    let mut rig = rig();
    let draw = |ui: &mut Ui<'_, u8>| {
        Button::new("Delete")
            .show(ui, 1, Rect::new(0.0, 0.0, 120.0, 30.0))
            .expect("button")
    };
    rig.frame(draw);
    rig.state.focus(1, 0);
    rig.key(KeyCode::Enter);
    rig.state.handle(&WindowEvent::Unfocused);
    assert!(
        !rig.frame(draw).clicked,
        "no delayed action after focus loss"
    );
    let input = rig.state.handle_input(&WindowEvent::KeyInput {
        key: KeyCode::Enter,
        pressed: true,
        modifiers: Modifiers::default(),
    });
    assert!(!input.consumed && !input.redraw);
    assert!(!rig.frame(draw).clicked);
    rig.state.handle(&WindowEvent::Focused);
    rig.key(KeyCode::Enter);
    assert!(
        rig.frame(draw).clicked,
        "focus is restored without losing its target"
    );
}

#[test]
fn losing_window_focus_ends_editing_and_rejects_background_typing() {
    let mut rig = rig();
    let mut text = String::new();
    rig.frame(|ui| editor(ui, &mut text, false, true));
    rig.state.focus(1, 0);
    rig.state.handle(&WindowEvent::TextInput {
        text: "saved".into(),
    });
    rig.frame(|ui| editor(ui, &mut text, false, true));
    rig.state.handle(&WindowEvent::Unfocused);
    let response = rig.frame(|ui| editor(ui, &mut text, false, true));
    assert!(response.focus_lost && response.committed && !response.focused);
    assert!(!rig.state.is_text_focused());
    assert!(
        !rig.state
            .handle_input(&WindowEvent::TextInput {
                text: "background".into()
            })
            .consumed
    );
    rig.frame(|ui| editor(ui, &mut text, false, true));
    assert_eq!(text, "saved");
    rig.state.handle(&WindowEvent::Focused);
    assert!(
        rig.frame(|ui| editor(ui, &mut text, false, true))
            .editing_started
    );
}

#[test]
fn focus_loss_commits_the_composition_also_when_the_window_lost_focus() {
    // a click away, or the window losing focus with the input method's own commit before it (GTK)
    // or after it (Windows); macOS's input method sends none
    for case in ["click", "commit first", "commit after", "no commit"] {
        let mut rig = rig();
        let mut text = "saved".to_string();
        rig.frame(|ui| editor(ui, &mut text, false, true));
        rig.state.focus(1, 0);
        rig.frame(|ui| editor(ui, &mut text, false, true));
        rig.state.handle(&WindowEvent::ImePreedit {
            text: "draft".into(),
            cursor: Some(5),
        });
        rig.frame(|ui| editor(ui, &mut text, false, true));
        assert_eq!(rig.state.edit.preedit(), "draft");
        let commit = WindowEvent::TextInput {
            text: "draft".into(),
        };
        match case {
            "click" => rig.click(230.0, 150.0),
            "commit first" => {
                rig.state.handle(&commit);
                rig.state.handle(&WindowEvent::Unfocused);
            }
            "commit after" => {
                rig.state.handle(&WindowEvent::Unfocused);
                rig.state.handle(&commit);
            }
            _ => {
                rig.state.handle(&WindowEvent::Unfocused);
            }
        }
        rig.frame(|ui| editor(ui, &mut text, false, true));
        rig.state.handle(&WindowEvent::Focused);
        rig.state.focus(1, 0);
        rig.frame(|ui| editor(ui, &mut text, false, true));
        assert!(rig.state.edit.preedit().is_empty(), "{case}");
        // typed once, as the platform's own fields do
        assert_eq!(text, "draft", "{case}");
    }
}

#[test]
#[cfg(target_os = "linux")]
fn the_input_methods_copy_of_a_taken_composition_does_not_reach_the_next_field() {
    // GTK's reset commits the composition on fcitx5-hangul; the field being left took it already
    let fields = |ui: &mut Ui<'_, u8>, a: &mut String, b: &mut String| {
        TextField::new(a)
            .show(ui, 1, Rect::new(0.0, 0.0, 160.0, 30.0))
            .expect("a");
        TextField::new(b)
            .show(ui, 2, Rect::new(0.0, 40.0, 160.0, 30.0))
            .expect("b");
    };
    // aurea's own field, and an app's own editor that tells the ui itself
    for own_editor in [false, true] {
        let mut rig = rig();
        let (mut a, mut b) = (String::new(), String::new());
        rig.frame(|ui| fields(ui, &mut a, &mut b));
        rig.state.focus(1, 0);
        rig.frame(|ui| fields(ui, &mut a, &mut b));
        if own_editor {
            rig.frame(|ui| ui.finish_composition("나"));
        } else {
            rig.state.handle(&WindowEvent::ImePreedit {
                text: "나".into(),
                cursor: Some(1),
            });
            rig.frame(|ui| fields(ui, &mut a, &mut b));
        }
        rig.state.focus(2, 0);
        rig.frame(|ui| fields(ui, &mut a, &mut b));
        for event in [
            WindowEvent::ImePreedit {
                text: String::new(),
                cursor: None,
            },
            WindowEvent::TextInput { text: "나".into() },
            WindowEvent::TextInput { text: "다".into() },
        ] {
            rig.state.handle(&event);
        }
        rig.frame(|ui| fields(ui, &mut a, &mut b));
        assert_eq!(b, "다", "own editor: {own_editor}");
        if !own_editor {
            assert_eq!(a, "나");
        }
    }
}

#[test]
fn a_trackpad_scrolls_its_own_pixels_with_no_easing() {
    let mut rig = rig();
    let mut offset = 0.0;
    let draw = |ui: &mut Ui<'_, u8>, offset: &mut f32| -> f32 {
        // eases wheels, and a click would be 20 px
        let style = ScrollStyle {
            step: 20.0,
            smooth: true,
            ..ScrollStyle::new(ui.theme)
        };
        let mut top = 0.0;
        ScrollArea::new(offset, 400.0)
            .style(style)
            .show(ui, 1, Rect::new(0.0, 0.0, 220.0, 100.0), |_, content, _| {
                top = content.y;
                Ok(())
            })
            .expect("area");
        top
    };
    rig.frame(|ui| draw(ui, &mut offset));
    rig.trackpad(40.0, 30.0, 0.0, 0.0, ScrollPhase::Began);
    rig.trackpad(40.0, 30.0, 0.0, -7.0, ScrollPhase::Moved);
    rig.frame(|ui| draw(ui, &mut offset));
    assert_eq!(offset, 7.0, "seven pixels down, not a step");
    let top = rig.frame(|ui| draw(ui, &mut offset));
    assert_eq!(top, -7.0, "drawn there at once, no easing toward it");
}

fn slider_alone(ui: &mut Ui<'_, u8>, value: &mut f32) {
    Slider::new(value, 0.0..=100.0)
        .step(1.0)
        .show(ui, 1, Rect::new(0.0, 0.0, 180.0, 24.0))
        .expect("slider");
}

#[test]
fn a_trackpad_steps_a_slider_a_line_at_a_time_and_momentum_moves_nothing() {
    let line = wheel_line_pixels();
    let mut rig = rig();
    let mut value = 50.0;
    rig.frame(|ui| slider_alone(ui, &mut value));
    rig.trackpad(40.0, 12.0, 0.0, 0.0, ScrollPhase::Began);
    rig.trackpad(40.0, 12.0, 0.0, line * 0.75, ScrollPhase::Moved);
    rig.frame(|ui| slider_alone(ui, &mut value));
    assert_eq!(value, 50.0, "under a line: nothing yet");
    rig.trackpad(40.0, 12.0, 0.0, line * 0.5, ScrollPhase::Moved);
    rig.frame(|ui| slider_alone(ui, &mut value));
    assert_eq!(value, 51.0, "the kept quarter and this half make a step");
    rig.trackpad(40.0, 12.0, 0.0, 0.0, ScrollPhase::Ended);
    rig.trackpad(40.0, 12.0, 0.0, line * 5.0, ScrollPhase::Momentum);
    rig.frame(|ui| slider_alone(ui, &mut value));
    assert_eq!(value, 51.0, "a flick carrying on does not spin it");
    rig.wheel(40.0, 12.0, 0.0, -1.0);
    rig.frame(|ui| slider_alone(ui, &mut value));
    assert_eq!(value, 50.0, "a wheel click is one step");
}

#[test]
fn the_input_method_composes_only_in_a_focused_field_that_is_no_password() {
    let mut rig = rig();
    let (mut name, mut secret) = (String::new(), String::new());
    let mut draw = |rig: &mut Rig| {
        rig.frame(|ui| {
            TextField::new(&mut name)
                .show(ui, 1, Rect::new(0.0, 0.0, 200.0, 30.0))
                .expect("name");
            TextField::new(&mut secret)
                .password(true)
                .show(ui, 2, Rect::new(0.0, 40.0, 200.0, 30.0))
                .expect("secret");
        });
    };
    draw(&mut rig);
    assert!(
        !rig.state.is_ime_allowed(),
        "nothing focused: keys stay keys"
    );
    rig.state.focus(1, 0);
    draw(&mut rig);
    assert!(rig.state.is_ime_allowed(), "a plain field composes");
    rig.state.focus(2, 0);
    draw(&mut rig);
    assert!(!rig.state.is_ime_allowed(), "a password does not");
}

#[cfg(feature = "ui-text-edit")]
#[test]
fn a_focused_read_only_field_neither_composes_nor_asks_for_the_keyboard() {
    let mut rig = rig();
    let (mut a, mut b) = (String::from("text"), String::from("text"));
    let mut draw = |rig: &mut Rig, read_only: bool| {
        rig.frame(|ui| {
            TextField::new(&mut a)
                .read_only(read_only)
                .show(ui, 1, Rect::new(0.0, 0.0, 200.0, 30.0))
                .expect("field");
            TextArea::new(&mut b)
                .read_only(read_only)
                .show(ui, 2, Rect::new(0.0, 40.0, 200.0, 60.0))
                .expect("area");
        });
    };
    for id in [1, 2] {
        rig.state.focus(id, 0);
        draw(&mut rig, false);
        assert!(rig.state.is_ime_allowed() && rig.state.wants_keyboard());
        draw(&mut rig, true);
        assert!(!rig.state.is_ime_allowed(), "read-only does not compose");
        assert!(!rig.state.wants_keyboard(), "read-only raises no keyboard");
    }
}

#[test]
fn modifiers_follow_the_keys_with_no_pointer_moving() {
    let mut rig = rig();
    for shift in [true, false] {
        rig.send(WindowEvent::KeyInput {
            key: KeyCode::Down,
            pressed: true,
            modifiers: Modifiers {
                shift,
                ..Modifiers::default()
            },
        });
        assert_eq!(rig.frame(|ui| ui.modifiers().shift), shift);
    }
}

#[test]
fn reduced_motion_holds_decor_still_but_not_what_the_app_animates() {
    use super::{Component, FrameAsk, Spinner};
    let mut rig = rig();
    rig.state.set_reduced_motion(true);
    rig.frame(|ui| {
        ui.ask(FrameAsk {
            animate: true,
            busy: false,
        })
    });
    assert!(rig.state.wants_frame(), "the app's own animation goes on");
    rig.frame(|ui| {
        let theme = ui.theme;
        Spinner::new(theme)
            .paint(ui, Rect::new(10.0, 10.0, 24.0, 24.0))
            .expect("spinner");
    });
    assert!(!rig.state.wants_frame(), "a spinner holds still");
}

#[test]
fn bad_numbers_neither_panic_nor_stick_in_the_apps_values() {
    use super::{Dial, ListView, PanZoom, ProgressBar, Splitter, Toast, Toasts, TooltipOptions};
    use std::time::Duration;

    let mut rig = rig();
    let mut toasts = Toasts::new();
    toasts.add(Toast::new("stays").stay(Duration::MAX));
    let at = Rect::new(10.0, 10.0, 100.0, 24.0);
    for bad in [f32::NAN, f32::INFINITY] {
        let (mut slider, mut dial, mut stepper) = (bad, bad, bad);
        let (mut split, mut scroll, mut list) = (bad, bad, bad);
        for _ in 0..2 {
            rig.at(20.0, 20.0);
            rig.frame(|ui| {
                ui.set_tooltip_options(TooltipOptions::new().delay(Duration::MAX));
                Slider::new(&mut slider, bad..=bad)
                    .step(bad)
                    .origin(bad)
                    .show(ui, 1, at)
                    .expect("slider");
                Dial::new(&mut dial, 0.0..=bad)
                    .step(bad)
                    .fine(bad)
                    .show(ui, 2, at)
                    .expect("dial");
                let response = Stepper::new(&mut stepper, bad..=1.0)
                    .step(bad)
                    .show(ui, 3, at)
                    .expect("stepper");
                ui.tooltip(&response, "tip");
                Splitter::new(&mut split)
                    .min(bad, bad)
                    .step(bad)
                    .show(ui, 4, at)
                    .expect("splitter");
                ScrollArea::new(&mut scroll, bad)
                    .show(ui, 5, at, |_, _, _| Ok(()))
                    .expect("scroll");
                ListView::new(&mut list, 3, bad)
                    .show(ui, 6, at, |_, row| {
                        assert!(row.rect.y.is_finite() && row.rect.height.is_finite());
                        Ok(())
                    })
                    .expect("list");
                ProgressBar::new(Some(bad)).show(ui, 7, at).expect("bar");
                toasts.show(ui, 8).expect("toasts");
            });
        }
        for value in [slider, dial, stepper, split, scroll, list] {
            assert!(value.is_finite(), "{bad}: {value}");
        }
        assert!(!toasts.is_empty());

        let mut view = PanZoom::new().limits(bad, f32::NAN);
        view.set_zoom_at(Point::new(0.0, 0.0), 2.0);
        assert_eq!(view.zoom(), 2.0, "{bad} limits are ignored");
    }
}
