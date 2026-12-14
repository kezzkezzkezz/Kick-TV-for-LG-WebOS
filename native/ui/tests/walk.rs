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
