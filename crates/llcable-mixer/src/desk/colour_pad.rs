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
    drag: Option<Point>,
    commit: Callback<Point>,
}

enum Drag {
    Start(Point),
    Move(Point),
    Finish(Point),
    Lost,
    Cancel,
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
        Self { drag: None, commit: input.commit.clone() }
    }

    fn input_changed(&mut self, input: &Input, _: &ComponentContext<Self>) {
        if !input.enabled {
            self.drag = None;
        }
        self.commit = input.commit.clone();
    }

    fn update(&mut self, message: Drag, _: &ComponentContext<Self>) {
        match message {
            Drag::Start(point) => self.drag = Some(point),
            Drag::Move(point) if self.drag.is_some() => self.drag = Some(point),
            Drag::Finish(point) if self.drag.take().is_some() => {
                let _ = self.commit.call(point);
            }
            Drag::Lost => {
                // WinUI can report capture lost while Reactor releases capture, ahead of the corresponding Released event.
                if let Some(point) = self.drag.take() {
                    let _ = self.commit.call(point);
                }
            }
            Drag::Cancel => self.drag = None,
            _ => {}
        }
    }

    fn view(&self, input: &Input, cx: &mut ViewContext<Self>) -> View {
        let (x, y) = self.drag.unwrap_or(input.point);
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
                if enabled && p.capture_succeeded && p.is_left_button_pressed {
                    press.send(Drag::Start(axes(p.x, p.y)));
                }
            })
            .on_pointer_moved(move |p: PointerEventInfo| {
                if enabled && p.is_left_button_pressed {
                    moved.send(Drag::Move(axes(p.x, p.y)));
                }
            })
            .on_pointer_released(cx.callback(|p: PointerEventInfo| Drag::Finish(axes(p.x, p.y))))
            .on_pointer_capture_lost(cx.callback(|()| Drag::Lost))
            .on_pointer_canceled(cx.callback(|()| Drag::Cancel))
            .into();
        let pad = Canvas::new().width(WIDTH).height(HEIGHT).keyed_children([
            ("pitch-axis", axis(INSET, HEIGHT / 2.0, WIDTH - INSET, HEIGHT / 2.0)),
            ("tone-axis", axis(WIDTH / 2.0, INSET, WIDTH / 2.0, HEIGHT - INSET)),
            ("low-bright", label("Lower · brighter", INSET, 3.0)),
            ("high-bright", label("Higher · brighter", WIDTH - 92.0, 3.0)),
            ("low-dark", label("Lower · darker", INSET, HEIGHT - 21.0)),
            ("high-dark", label("Higher · darker", WIDTH - 92.0, HEIGHT - 21.0)),
            ("position", dot),
            ("hit", hit),
        ]);
        Border::new()
            .horizontal_alignment(HorizontalAlignment::Left)
            .corner_radius(5.0)
            .background(ThemeBrush::CardBackground)
            .border_brush(ThemeBrush::CardStroke)
            .border_thickness(1.0)
            .content(pad)
    }
}
