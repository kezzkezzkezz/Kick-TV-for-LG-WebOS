//! The on-TV navigation script (scripts/ontv) must end in a clean Exit and never start playback.
use kick_ui::app::{Action, App, Key};
use kick_ui::data::fake;

fn key(t: &str) -> Option<Key> {
    Some(match t { "up" => Key::Up, "down" => Key::Down, "left" => Key::Left, "right" => Key::Right, "ok" => Key::Ok, "back" => Key::Back, "red" => Key::Red,
        c if c.len() == 1 => Key::Char(c.chars().next().unwrap()), _ => return None })
}

#[test]
fn nav_script_walks_every_screen_and_exits() {
    let script = "wait1000,right,right,down,left,up,ok,right,ok,ok,back,back,down,right,right,down,down,back,down,right,down,right,right,back,down,right,n,i,red,down,back,back,back,right,left,ok,back,right,ok";
    let mut app = App::new(fake());
    let (mut exited, mut plays) = (false, 0);
    for t in script.split(',') {
        let Some(k) = key(t) else { continue };
        match app.handle(k) { Action::Exit => exited = true, Action::Play(_) => plays += 1, _ => {} }
    }
    assert_eq!(plays, 0, "the walk must not press Watch");
    assert!(exited, "the walk ends with Exit");
}

/// Browse is one scrolling page: with the focus on a lower row the title and the green "All" chip have scrolled
/// out with the first tiles, and nothing of them shows between the tile rows (0.5.0 left them fixed behind the tiles).
#[test]
fn browse_chips_scroll_away_with_the_tiles() {
    use kick_ui::canvas::Canvas;
    use kick_ui::text::Fonts;
    use kick_ui::theme::{BG, CONTENT_X, GREEN, H, W};
    let Ok(mut fonts) = Fonts::load_default() else { eprintln!("no fonts (set KICK_FONTS): skipped"); return };
    let mut app = App::new(fake());
    let mut cv = Canvas::new(W, H);
    for k in [Key::Back, Key::Down, Key::Right] { app.handle(k); }
    kick_ui::render::render(&app, &mut cv, &mut fonts);
    let green_in = |cv: &Canvas, y0: i32, y1: i32| (y0..y1).any(|y| (CONTENT_X..W - 64).any(|x| cv.px[(y * W + x) as usize] == GREEN));
    // the vertical gutters between tile columns show whatever is behind the tiles (0.5.0: chip fragments)
    let card_w = (W - CONTENT_X - 64 - 32 * 3) / 4;
    let gutter_clean = |cv: &Canvas, y0: i32, y1: i32| (0..3).all(|c| { let x0 = CONTENT_X + card_w + c * (card_w + 32); (y0..y1).all(|y| (x0 + 4..x0 + 28).all(|x| cv.px[(y * W + x) as usize] == BG)) });
    assert!(!app.br_in_chips);
    assert!(green_in(&cv, 160, 220), "chips visible at the top while the first row is focused");
    for k in [Key::Down, Key::Down] { app.handle(k); }
    kick_ui::render::render(&app, &mut cv, &mut fonts);
    assert!(!green_in(&cv, 0, 260), "chips and title scrolled out with the tiles");
    assert!(gutter_clean(&cv, 0, 300), "nothing of the chip row shows between the tile columns");
}
