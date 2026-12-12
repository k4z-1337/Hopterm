//! Drive real egui interactions through a persistent context without a display.
use egui::{
    CentralPanel, Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Response,
    ViewportId, vec2,
};
use hopterm_ui::{Button, Face, Icon, face};

fn frame(ctx: &Context, scale: f32, enabled: bool, events: Vec<Event>) -> [Response; 3] {
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(512., 200.))),
        events,
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(scale);
    let mut row = None;
    let _ = ctx.run(input, |ctx| {
        CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                row = Some([
                    ui.add(Button::primary("Save").with_icon(Icon::Save)),
                    ui.add_enabled(enabled, Button::danger("Remove")),
                    ui.add(Button::icon(Icon::Close, "Close")),
                ]);
            });
        });
    });
    row.unwrap()
}

fn pointer(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn key(key: Key) -> Vec<Event> {
    [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            modifiers: Modifiers::NONE,
            repeat: false,
        })
        .collect()
}

#[test]
fn pointer_activates_on_release_only_and_preserves_hit_boxes_at_each_scale() {
    for scale in [1., 1.25, 1.5, 2.] {
        let ctx = Context::default();
        let paint = |events| frame(&ctx, scale, true, events);
        let initial = paint(vec![]);
        assert_eq!(ctx.pixels_per_point(), scale);
        assert!(initial[0].rect.width() >= 84. && initial[0].rect.height() >= 29.);
        assert_eq!(initial[2].rect.size(), vec2(26., 26.));
        for (index, button) in initial.iter().enumerate() {
            let pos = button.rect.center();
            let down = paint(pointer(pos, true));
            assert!(down[index].is_pointer_button_down_on());
            assert_eq!(down[index].rect, button.rect);
            assert!(!down.iter().any(Response::clicked));
            let up = paint(pointer(pos, false));
            assert!(up[index].clicked_by(PointerButton::Primary));
            assert_eq!(up.iter().filter(|r| r.clicked()).count(), 1);
            assert_eq!(up[index].rect, button.rect);
            assert!(!paint(vec![]).iter().any(Response::clicked));
        }
    }
}

#[test]
fn pressed_face_moves_content_without_moving_the_hit_target() {
    let ctx = Context::default();
    let render = |events| {
        let mut geometry = None;
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let (hit, response) =
                        ui.allocate_exact_size(vec2(90., 30.), egui::Sense::click());
                    geometry = Some((hit, face(ui, hit, &response, Face::Toolbar, true)));
                });
            },
        );
        geometry.unwrap()
    };
    let (hit, idle) = render(vec![]);
    assert_eq!(idle, hit);
    let (pressed, content) = render(pointer(hit.center(), true));
    assert_eq!(pressed, hit);
    assert_eq!(content, hit.translate(vec2(0., 1.)));
    assert_eq!(render(pointer(hit.center(), false)), (hit, idle));
}

#[test]
fn dragging_away_or_clicking_a_disabled_button_never_activates_it() {
    let ctx = Context::default();
    let paint = |events| frame(&ctx, 1., false, events);
    let [first, disabled, last] = paint(vec![]);
    assert!(!disabled.enabled());
    let start = first.rect.center();
    let finish = last.rect.center();
    assert!(paint(pointer(start, true))[0].is_pointer_button_down_on());
    paint(vec![Event::PointerMoved(finish)]);
    assert!(!paint(pointer(finish, false)).iter().any(Response::clicked));
    for pressed in [true, false] {
        let row = paint(pointer(disabled.rect.center(), pressed));
        assert!(!row[1].has_focus());
        assert!(!row[1].is_pointer_button_down_on());
        assert!(!row.iter().any(Response::clicked));
    }
}

#[test]
fn tab_skips_disabled_actions_and_enter_only_activates_the_focused_button() {
    let ctx = Context::default();
    let paint = |events| frame(&ctx, 1., false, events);
    paint(vec![]);
    assert!(!paint(key(Key::Enter)).iter().any(Response::clicked));
    for index in [0, 2] {
        let tab = paint(key(Key::Tab));
        assert!(tab[index].has_focus());
        assert!(!tab[1].has_focus());
        assert!(!tab.iter().any(Response::clicked));
        let enter = paint(key(Key::Enter));
        assert!(enter[index].clicked());
        assert_eq!(enter.iter().filter(|r| r.clicked()).count(), 1);
        assert!(!paint(vec![]).iter().any(Response::clicked));
    }
}

#[test]
fn disabling_a_focused_button_blocks_keyboard_activation_immediately() {
    let ctx = Context::default();
    frame(&ctx, 1., true, vec![]);
    frame(&ctx, 1., true, key(Key::Tab));
    assert!(frame(&ctx, 1., true, key(Key::Tab))[1].has_focus());
    let row = frame(&ctx, 1., false, key(Key::Enter));
    assert!(!row[1].enabled());
    assert!(!row.iter().any(Response::clicked));
}
