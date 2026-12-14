//! Scripted remote keys for on-TV tests: launch param "keys":"wait2000,down,right,ok,wait1500,back".
//! Lets a test walk the UI and time key-to-redraw without anyone holding the remote.
use kick_ui::app::Key;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step { Key(Key), Wait(u64), /** open the player for a channel, as the Watch button does */ Play(String) }

pub fn parse(s: &str) -> Vec<Step> {
    s.split(|c| c == ',' || c == ' ').filter(|t| !t.is_empty()).filter_map(|t| {
        let t = t.to_ascii_lowercase();
        if let Some(ms) = t.strip_prefix("wait") { return ms.parse().ok().map(Step::Wait); }
        if let Some(s) = t.strip_prefix("play:") { return Some(Step::Play(s.to_string())); }
        Some(Step::Key(match t.as_str() {
            "up" => Key::Up, "down" => Key::Down, "left" => Key::Left, "right" => Key::Right,
            "ok" | "enter" => Key::Ok, "back" => Key::Back, "exit" => Key::Exit,
            "red" => Key::Red, "green" => Key::Green, "yellow" => Key::Yellow, "blue" => Key::Blue,
            c if c.chars().count() == 1 => Key::Char(c.chars().next().unwrap()),
            _ => return None,
        }))
    }).collect()
}

pub struct Script { steps: std::collections::VecDeque<Step>, due: Instant, gap: Duration }
impl Script {
    pub fn new(s: &str) -> Script {
        Script { steps: parse(s).into(), due: Instant::now() + Duration::from_millis(1500), gap: Duration::from_millis(400) }
    }
    pub fn is_empty(&self) -> bool { self.steps.is_empty() }
    /// The next key or play step when it is due (waits are consumed here).
    pub fn poll(&mut self, now: Instant) -> Option<Step> {
        while now >= self.due {
            match self.steps.pop_front()? {
                Step::Wait(ms) => self.due = now + Duration::from_millis(ms),
                s => { self.due = now + self.gap; return Some(s); }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses() {
        assert_eq!(parse("down, right,ok,wait250,Back,x,bogus"), vec![Step::Key(Key::Down), Step::Key(Key::Right), Step::Key(Key::Ok), Step::Wait(250), Step::Key(Key::Back), Step::Key(Key::Char('x'))]);
        assert_eq!(parse("play:rayj"), vec![Step::Play("rayj".into())]);
    }
    #[test]
    fn paced() {
        let mut s = Script::new("down,wait1000,ok");
        s.due = Instant::now();
        let t = Instant::now();
        assert_eq!(s.poll(t), Some(Step::Key(Key::Down)));
        assert_eq!(s.poll(t), None);
        assert_eq!(s.poll(t + Duration::from_millis(500)), None); // still inside the wait
        assert_eq!(s.poll(t + Duration::from_millis(1500)), Some(Step::Key(Key::Ok)));
        assert!(s.is_empty());
    }
}
