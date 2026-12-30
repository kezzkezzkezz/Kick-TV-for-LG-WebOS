//! Messages between the pure UI (App) and the I/O shell (kick-daemon client, image fetcher, chat socket).
//! App pushes Req into App::out; the shell answers with Res through App::apply.
use crate::chat::{ChatCtx, ChatLine};
use crate::images::Img;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum Req {
    /// /rpc/getState (followed channels, signed-in user)
    State,
    /// Live status for followed slugs (/rpc/channelBatch, or /rpc/channel per slug on older daemons)
    Channels(Vec<String>),
    /// /rpc/channel for one slug (channel page, player, chat ids)
    Channel(String),
    /// /rpc/browse page 1 for a category slug ("" = all)
    Browse(String),
    Categories,
    Search(String),
    /// /rpc/follow
    Follow { slug: String, name: String, follow: bool },
    /// Start chat for the playing channel (chatConnection, 7TV, subscriber badges, Pusher socket)
    ChatStart { slug: String, channel_id: u64, user_id: u64, chatroom_id: u64 },
    ChatStop,
    /// Past streams of a channel: /rpc/fetch /api/v2/channels/<slug>/videos, plus the web list for thumbnails
    Videos(String),
    /// /rpc/sendChat: a message from the TV's signed-in Kick account to the channel the TV is playing
    SendChat(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChatEvent { Status(String), Ctx(ChatCtx), Line(ChatLine) }

#[derive(Debug)]
pub enum Res {
    /// /events connected (daemon up)
    Online,
    /// Daemon not answering (connect refused / timeout)
    Down(String),
    /// /events said state changed (follows, channel list)
    Changed,
    State(Result<Value, String>),
    /// The channel object (lite_channel) for a slug
    Channel(String, Result<Value, String>),
    Browse(String, Result<Value, String>),
    Categories(Result<Value, String>),
    Search(String, Result<Value, String>),
    Follow { slug: String, follow: bool, result: Result<Value, String> },
    Image(String, Option<Img>),
    /// Answer to SendChat
    ChatSent(Result<Value, String>),
    /// Past streams list JSON for slug (v2 body), and the web list body when it could be fetched
    Videos(String, Result<(String, Option<String>), String>),
    /// Chat for slug
    Chat(String, ChatEvent),
}
