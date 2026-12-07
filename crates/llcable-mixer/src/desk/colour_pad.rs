use windows_reactor::*;

type Point = (f64, f64);

const WIDTH: f64 = 228.0;
const HEIGHT: f64 = 114.0;
const INSET: f64 = 8.0;

#[derive(Clone, PartialEq)]
struct Input {
    point: Point,
    enabled: bool,
    commit: Callback<Point>,
}

pub(super) fn view(point: Point, enabled: bool, commit: Callback<Point>) -> View {
    View::component::<Pad>(Input { point, enabled, commit })
}

/// Only the pad redraws while dragging. Publish the two parameters together on release, so a gesture is a single saved rack edit.
struct Pad {
    drag: Option<(u32, Point)>,
    lost: bool,
    fallback: Option<ComponentTimer>,
    commit: Callback<Point>,
}

enum Drag {
    Start(u32, Point),
    Move(u32, Point),
    Finish(u32, Point),
    Lost,
    Cancel,
    CommitLost,
}

fn axes(x: f64, y: f64) -> Point {
    let axis = |pos: f64, range: f64| (2.0 * (pos - INSET) / (range - 2.0 * INSET) - 1.0).clamp(-1.0, 1.0);
    (axis(x, WIDTH), -axis(y, HEIGHT))
}

fn label(text: &str, x: f64, y: f64) -> View {
    TextBlock::new().text(text).font_size(11.0).opacity(0.8).canvas_left(x).canvas_top(y).into()
}

impl Component for Pad {
    type Input = Input;
    type Message = Drag;

    fn create(input: &Input, _: &ComponentContext<Self>) -> Self {
        Self { drag: None, lost: false, fallback: None, commit: input.commit.clone() }
    }

    fn input_changed(&mut self, input: &Input, _: &ComponentContext<Self>) {
        if !input.enabled {
            self.handle(Drag::Cancel);
        }
        self.commit = input.commit.clone();
    }

    fn update(&mut self, message: Drag, cx: &ComponentContext<Self>) {
        self.handle(message);
        if self.lost && self.fallback.is_none() {
            // ReleasePointerCapture queues Lost immediately before the actual release coordinates. A genuinely lost
            // pointer has no subsequent Release, so commit its last point on the next turn of the dispatcher.
            self.fallback = Some(cx.set_timeout(std::time::Duration::ZERO, Drag::CommitLost));
        } else if !self.lost {
            self.fallback = None;
        }
    }

    fn view(&self, input: &Input, cx: &mut ViewContext<Self>) -> View {
        let (x, y) = self.drag.map_or(input.point, |(_, point)| point);
        let px = WIDTH / 2.0 + x * (WIDTH / 2.0 - INSET);
        let py = HEIGHT / 2.0 - y * (HEIGHT / 2.0 - INSET);
        let axis = |x1, y1, x2, y2| Line::new().x1(x1).y1(y1).x2(x2).y2(y2).stroke(ThemeBrush::Accent).opacity(0.5).into();
        let dot = Border::new()
            .width(12.0)
            .height(12.0)
            .corner_radius(6.0)
            .background(ThemeBrush::Accent)
            .canvas_left(px - 6.0)
            .canvas_top(py - 6.0)
            .into();
        let (press, moved) = (cx.sender(), cx.sender());
        let enabled = input.enabled;
        let hit = Border::new()
            .width(WIDTH)
            .height(HEIGHT)
            .background(Color::transparent())
            .capture_pointer_on_press(enabled)
            .automation_name("Voice Colour pad. Use the Pitch and Tone fields for keyboard control.")
            .on_pointer_pressed(move |p: PointerEventInfo| {
                if enabled && p.capture_succeeded == Some(true) && p.is_left_button_pressed {
                    let _ = press.send(Drag::Start(p.pointer_id, axes(p.x, p.y)));
                }
            })
            .on_pointer_moved(move |p: PointerEventInfo| {
                if enabled && p.is_left_button_pressed {
                    let _ = moved.send(Drag::Move(p.pointer_id, axes(p.x, p.y)));
                }
            })
            .on_pointer_released(cx.callback(|p: PointerEventInfo| Drag::Finish(p.pointer_id, axes(p.x, p.y))))
            .on_pointer_capture_lost(cx.callback(|()| Drag::Lost))
            .on_pointer_canceled(cx.callback(|()| Drag::Cancel))
            .into();
        let pad = Canvas::new().width(WIDTH).height(HEIGHT).children([
            axis(INSET, HEIGHT / 2.0, WIDTH - INSET, HEIGHT / 2.0),
            axis(WIDTH / 2.0, INSET, WIDTH / 2.0, HEIGHT - INSET),
            label("Lower · brighter", INSET, 3.0),
            label("Higher · brighter", WIDTH - 92.0, 3.0),
            label("Lower · darker", INSET, HEIGHT - 21.0),
            label("Higher · darker", WIDTH - 92.0, HEIGHT - 21.0),
            dot,
            hit,
        ]);
        Border::new()
            .horizontal_alignment(HorizontalAlignment::Left)
            .corner_radius(5.0)
            .background(ThemeBrush::CardBackground)
            .border_brush(ThemeBrush::CardStroke)
            .border_thickness(1.0)
            .content(pad)
            .into()
    }
}

impl Pad {
    fn handle(&mut self, message: Drag) {
        match message {
            Drag::Start(id, point) => {
                if self.lost {
                    self.handle(Drag::CommitLost);
                }
                if self.drag.is_none() {
                    self.drag = Some((id, point));
                }
            }
            Drag::Move(id, point) if !self.lost && self.drag.is_some_and(|(owner, _)| owner == id) => self.drag = Some((id, point)),
            Drag::Finish(id, point) if self.drag.is_some_and(|(owner, _)| owner == id) => {
                self.handle(Drag::Cancel);
                self.commit.call(point);
            }
            Drag::Lost => self.lost = self.drag.is_some(),
            Drag::CommitLost if self.lost => {
                if let Some((id, point)) = self.drag {
                    self.handle(Drag::Finish(id, point));
                }
            }
            Drag::Cancel => {
                self.drag = None;
                self.lost = false;
                self.fallback = None;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn voice_colour_pad_commits_both_axes_once_per_gesture_and_clamps_at_the_edges() {
        let edits = Rc::new(RefCell::new(Vec::new()));
        let saved = edits.clone();
        let mut pad = Pad { drag: None, lost: false, fallback: None, commit: Callback::new(move |point| saved.borrow_mut().push(point)) };
        pad.handle(Drag::Start(1, axes(114., 57.)));
        pad.handle(Drag::Move(1, axes(-5., 200.)));
        assert!(edits.borrow().is_empty());
        pad.handle(Drag::Finish(1, axes(-5., 200.)));
        pad.handle(Drag::Lost);
        assert_eq!(*edits.borrow(), [(-1., -1.)]);
        pad.handle(Drag::Start(1, axes(114., 57.)));
        pad.handle(Drag::Move(1, axes(114., 57.)));
        pad.handle(Drag::Lost);
        pad.handle(Drag::Finish(1, axes(250., -15.)));
        assert_eq!(*edits.borrow(), [(-1., -1.), (1., 1.)]);
        pad.handle(Drag::Start(1, axes(114., 57.)));
        pad.handle(Drag::Cancel);
        pad.handle(Drag::Finish(1, axes(114., 57.)));
        assert_eq!(edits.borrow().len(), 2);
        pad.handle(Drag::Start(1, axes(114., 57.)));
        pad.handle(Drag::Finish(2, (-1., 0.)));
        pad.handle(Drag::Lost);
        pad.handle(Drag::CommitLost);
        pad.handle(Drag::Finish(1, (1., 1.)));
        assert_eq!(*edits.borrow(), [(-1., -1.), (1., 1.), (0., 0.)]);
    }
}
